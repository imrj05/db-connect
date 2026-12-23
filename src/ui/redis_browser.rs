//! Redis SCAN browser. Keys stay binary; only the presentation converts them to text.
mod edit;

use crate::profiles::Environment;
use std::{collections::HashSet, ops::Range};

use futures_util::future::{abortable, AbortHandle};
use gpui::{
    actions, div, prelude::*, px, size, uniform_list, App, Bounds, Context, Entity, FocusHandle,
    Focusable, KeyBinding, ScrollStrategy, Subscription, Task, TitlebarOptions,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions,
};

use super::components::{Button, FocusNext, FocusPrevious, Submitted, TextField};
use crate::db::{
    self,
    redis::{display, Key, Preview, Redis, Scan},
};
use crate::theme::Theme;

const CONTEXT: &str = "RedisBrowser";
actions!(
    redis_browser,
    [Close, Cancel, Find, ScanKeys, PreviousKey, NextKey, Save]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-enter", Save, Some("RedisEdit")),
        KeyBinding::new("enter", Save, Some("RedisEdit > TextField")),
        KeyBinding::new("escape", Cancel, Some("RedisEdit")),
        KeyBinding::new("escape", Cancel, Some("RedisEdit > TextField")),
        KeyBinding::new("escape", Cancel, Some("RedisEdit > CodeEditor")),
        KeyBinding::new("secondary-w", Close, Some(CONTEXT)),
        KeyBinding::new("secondary-.", Cancel, Some(CONTEXT)),
        KeyBinding::new("secondary-f", Find, Some(CONTEXT)),
        KeyBinding::new("secondary-enter", ScanKeys, Some(CONTEXT)),
        KeyBinding::new("up", PreviousKey, Some("RedisKeys")),
        KeyBinding::new("down", NextKey, Some("RedisKeys")),
    ]);
}

pub fn open(cx: &mut App) {
    if let Some(handle) = cx
        .windows()
        .into_iter()
        .find_map(|w| w.downcast::<RedisBrowser>())
    {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let bounds = Bounds::centered(None, size(px(1000.), px(640.)), cx);
    if let Err(error) = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(760.), px(440.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Redis".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |window, cx| {
            crate::theme::follow_system(window);
            let view = cx.new(RedisBrowser::new);
            let weak = view.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                weak.update(cx, |this, cx| {
                    if this.draft.is_some() {
                        this.error =
                            Some(("Save or cancel the edit before closing.".into(), Read::Scan));
                        cx.notify();
                    }
                    !this.writing && this.draft.is_none() && this.asking.is_none()
                })
                .unwrap_or(true)
            });
            window.focus(&view.read(cx).uri.focus_handle(cx));
            view
        },
    ) {
        eprintln!("Couldn't open Redis: {error:#}");
    }
}

fn ttl(seconds: i64) -> String {
    match seconds {
        -1 => "No expiry".into(),
        0 => "<1s".into(),
        1..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}

#[derive(Default)]
struct Keys {
    pattern: String,
    rows: Vec<Key>,
    seen: HashSet<Vec<u8>>,
    cursor: u64,
}

impl Keys {
    fn append(&mut self, page: Scan) {
        self.cursor = page.cursor;
        self.rows.extend(
            page.keys
                .into_iter()
                .filter(|key| self.seen.insert(key.name.clone())),
        );
    }

    fn status(&self) -> String {
        match (self.rows.len(), self.cursor) {
            (0, 0) => "No matching keys".into(),
            (0, _) => "No matches yet".into(),
            (1, _) => "1 key found".into(),
            (count, _) => format!("{count} keys found"),
        }
    }
}

#[derive(Clone, Copy)]
enum Read {
    Connect,
    Scan,
    More,
    Value(usize, u64),
}

struct Pending {
    abort: AbortHandle,
    _task: Task<()>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

struct RedisBrowser {
    focus: FocusHandle,
    list_focus: FocusHandle,
    scroll: UniformListScrollHandle,
    value_scroll: gpui::ScrollHandle,
    uri: Entity<TextField>,
    pattern: Entity<TextField>,
    _subscriptions: Vec<Subscription>,
    client: Option<Redis>,
    keys: Keys,
    selected: Option<usize>,
    preview: Option<Preview>,
    pending: Option<Pending>,
    error: Option<(String, Read)>,
    environment: Option<Environment>,
    unlocked: bool,
    draft: Option<edit::Draft>,
    asking: Option<edit::Asking>,
    writing: bool,
}

impl RedisBrowser {
    fn new(cx: &mut Context<Self>) -> Self {
        let uri = cx.new(|cx| TextField::new("redis://localhost:6379/0", cx).masked());
        let pattern = cx.new(|cx| TextField::new("Pattern", cx).with_text("*"));
        let subscriptions = vec![
            cx.subscribe(&uri, |this, _, _: &Submitted, cx| {
                this.read(Read::Connect, cx)
            }),
            cx.subscribe(&pattern, |this, _, _: &Submitted, cx| {
                this.read(Read::Scan, cx)
            }),
        ];
        Self {
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            value_scroll: gpui::ScrollHandle::new(),
            uri,
            pattern,
            _subscriptions: subscriptions,
            client: None,
            keys: Keys::default(),
            selected: None,
            preview: None,
            pending: None,
            error: None,
            environment: None,
            unlocked: false,
            draft: None,
            asking: None,
            writing: false,
        }
    }

    fn request<T: Send + 'static>(
        &mut self,
        read: Read,
        work: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (work, abort) = abortable(work);
        let task = cx.spawn(async move |this, cx| {
            let Ok(result) = db::run(work).await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(value) => done(this, value, cx),
                    Err(error) => this.error = Some((error, read)),
                }
                cx.notify();
            });
        });
        self.error = None;
        self.pending = Some(Pending { abort, _task: task });
        cx.notify();
    }

    fn remove_key(&mut self, index: usize) {
        let removed = self.keys.rows.remove(index);
        self.keys.seen.remove(&removed.name);
        self.selected = None;
        self.preview = None;
    }

    fn read(&mut self, read: Read, cx: &mut Context<Self>) {
        if self.writing || self.draft.is_some() || self.asking.is_some() {
            return;
        }
        let Some(client) = self.client.clone() else {
            let uri = self.uri.read(cx).text().trim().to_owned();
            self.request(
                Read::Connect,
                Redis::connect(uri.clone()),
                move |this, client, cx| {
                    if this.uri.read(cx).text().trim() != uri {
                        this.error = Some(("URL changed. Connect again.".into(), Read::Connect));
                        return;
                    }
                    this.uri.update(cx, |field, cx| field.set_text("", cx));
                    this.client = Some(client);
                    this.read(Read::Scan, cx);
                },
                cx,
            );
            return;
        };
        match read {
            Read::Connect => (),
            Read::Scan | Read::More => {
                let (pattern, cursor) = if matches!(read, Read::More) {
                    if self.keys.cursor == 0 {
                        return;
                    }
                    (self.keys.pattern.clone(), self.keys.cursor)
                } else {
                    let pattern = self.pattern.read(cx).text();
                    (
                        if pattern.is_empty() {
                            "*".to_owned()
                        } else {
                            pattern.to_owned()
                        },
                        0,
                    )
                };
                self.request(
                    read,
                    async move {
                        let page = client.scan(&pattern, cursor).await?;
                        Ok((pattern, page))
                    },
                    move |this, (pattern, page), _| {
                        if cursor == 0 {
                            this.keys = Keys {
                                pattern,
                                ..Default::default()
                            };
                            this.scroll = UniformListScrollHandle::new();
                            this.selected = None;
                            this.preview = None;
                        }
                        this.keys.append(page);
                    },
                    cx,
                );
            }
            Read::Value(index, cursor) => {
                let Some(key) = self.keys.rows.get(index) else {
                    return;
                };
                let name = key.name.clone();
                if self.selected != Some(index) {
                    self.preview = None;
                    self.selected = Some(index);
                }
                self.request(
                    read,
                    async move { client.preview(&name, cursor).await },
                    move |this, preview, cx| {
                        let Some(page) = preview else {
                            this.remove_key(index);
                            this.error = Some(("Key no longer exists.".into(), Read::Scan));
                            return;
                        };
                        let changed = this.keys.rows[index].kind != page.key.kind;
                        this.keys.rows[index] = page.key.clone();
                        if changed && cursor != 0 {
                            this.preview = None;
                            this.read(Read::Value(index, 0), cx);
                        } else {
                            this.value_scroll = gpui::ScrollHandle::new();
                            this.preview = Some(page);
                        }
                    },
                    cx,
                );
            }
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.keys.rows.is_empty() {
            return;
        }
        let index = self.selected.map_or(0, |n| {
            n.saturating_add_signed(delta).min(self.keys.rows.len() - 1)
        });
        self.scroll.scroll_to_item(index, ScrollStrategy::Center);
        self.read(Read::Value(index, 0), cx);
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement> {
        let theme = Theme::default();
        range
            .map(|index| {
                let key = &self.keys.rows[index];
                div()
                    .id(("redis-key", index))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .px_2()
                    .cursor_pointer()
                    .when(self.selected == Some(index), |row| {
                        row.bg(theme.selection_muted)
                    })
                    .when(self.selected != Some(index), |row| {
                        row.hover(move |row| row.bg(theme.hover))
                    })
                    .child(div().flex_1().truncate().font_family("Menlo").child(
                        if key.name.is_empty() {
                            "(empty key)".into()
                        } else {
                            display(&key.name)
                        },
                    ))
                    .child(div().w(px(68.)).truncate().child(key.kind.clone()))
                    .child(div().w(px(86.)).truncate().child(ttl(key.ttl)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.list_focus);
                        this.read(Read::Value(index, 0), cx);
                    }))
            })
            .collect()
    }

    fn key_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let more = self.keys.cursor != 0;
        let mut status = self.keys.status();
        if self.keys.pattern.is_empty() {
            status.clear();
        } else if self.pattern.read(cx).text() != self.keys.pattern {
            status.push_str(&format!(" for {}", self.keys.pattern));
        }
        div()
            .flex()
            .flex_col()
            .w(gpui::relative(0.46))
            .min_w(px(340.))
            .border_r_1()
            .border_color(theme.border)
            .key_context("RedisKeys")
            .track_focus(&self.list_focus)
            .on_action(cx.listener(|this, _: &PreviousKey, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &NextKey, _, cx| this.step(1, cx)))
            .child(
                div()
                    .flex()
                    .p_2()
                    .bg(theme.surface_muted)
                    .child(div().flex_1().child("Key"))
                    .child(div().w(px(68.)).child("Type"))
                    .child(div().w(px(86.)).child("TTL")),
            )
            .child(
                uniform_list("redis-keys", self.keys.rows.len(), cx.processor(Self::rows))
                    .track_scroll(self.scroll.clone())
                    .flex_1()
                    .min_h(px(0.)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .p_2()
                    .gap_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1().truncate().child(status))
                    .when(more, |bar| {
                        bar.child(
                            Button::new("scan-more", "Scan more")
                                .disabled(self.pending.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.read(Read::More, cx))),
                        )
                    }),
            )
    }

    fn inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let root = div().flex_1().min_w(px(0.)).flex().flex_col().p_3().gap_2();
        let Some(index) = self.selected else {
            return root.child("Select a key to inspect its value.");
        };
        let key = &self.keys.rows[index];
        let root = root
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .font_family("Menlo")
                            .child(display(&key.name)),
                    )
                    .child(
                        Button::new("refresh-key", "Refresh")
                            .disabled(self.pending.is_some())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.read(Read::Value(index, 0), cx)
                            })),
                    ),
            )
            .child(div().text_color(theme.text_muted).child(format!(
                "{} · {}",
                key.kind,
                ttl(key.ttl)
            )));
        let Some(page) = &self.preview else {
            return root;
        };
        let root = root.when(self.writable(), |root| root.child(self.key_actions(cx)));
        let labels = match key.kind.as_str() {
            "hash" => ("Field", "Value"),
            "list" => ("Index", "Value"),
            "zset" => ("Member", "Score"),
            "set" => ("Member", ""),
            "string" => ("", "Value"),
            _ => return root.child("No preview for this key type."),
        };
        let pair = |a: String, b: String| {
            div()
                .flex()
                .gap_2()
                .py_1()
                .border_b_1()
                .border_color(theme.border_subtle)
                .when(!labels.0.is_empty(), |row| {
                    row.child(div().flex_1().min_w(px(0.)).child(a))
                })
                .when(!labels.1.is_empty(), |row| {
                    row.child(div().flex_1().min_w(px(0.)).child(b))
                })
        };
        let next = page.cursor;
        root.child(pair(labels.0.into(), labels.1.into()).text_color(theme.text_muted))
            .child(
                div()
                    .id(("redis-value", index))
                    .track_scroll(&self.value_scroll)
                    .tab_index(0)
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_scroll()
                    .font_family("Menlo")
                    .children(page.rows.iter().enumerate().map(|(row, (a, b))| {
                        let editable =
                            self.writable() && page.editable.get(row).is_some_and(Option::is_some);
                        pair(a.clone(), b.clone()).when(editable, |line| {
                            let label = if key.kind == "hash" {
                                "Edit field"
                            } else {
                                "Edit string"
                            };
                            line.child(Button::new(("redis-edit", row), label).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.begin(Some(row), window, cx)
                                }),
                            ))
                        })
                    }))
                    .when(page.rows.is_empty() && next != 0, |d| {
                        d.child("No entries in this batch.")
                    }),
            )
            .when(next != 0, |root| {
                root.child(
                    Button::new("next-value", "Next batch")
                        .disabled(self.pending.is_some())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.read(Read::Value(index, next), cx)
                        })),
                )
            })
    }
}

impl Render for RedisBrowser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.writing || self.draft.is_some() || self.asking.is_some() {
            return self.editing(cx).into_any_element();
        }
        let theme = Theme::default();
        let connected = self.client.is_some();
        let busy = self.pending.is_some();
        let submit = if connected { Read::Scan } else { Read::Connect };
        let field = if connected {
            self.pattern.clone()
        } else {
            self.uri.clone()
        };
        let cancel = |this: &mut Self, cx: &mut Context<Self>| {
            this.pending = None;
            cx.notify();
        };
        let toolbar = div()
            .flex()
            .items_center()
            .p_2()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child(if connected { "Pattern" } else { "Redis URL" })
            .child(div().flex_1().min_w(px(0.)).child(field.clone()))
            .child(
                Button::new("redis-submit", if connected { "Scan" } else { "Connect" })
                    .primary()
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.read(submit, cx))),
            )
            .when(busy, |bar| {
                bar.child("Loading…").child(
                    Button::new("redis-cancel", "Cancel")
                        .on_click(cx.listener(move |this, _, _, cx| cancel(this, cx))),
                )
            })
            .when(connected, |bar| {
                bar.child(
                    Button::new("redis-disconnect", "Disconnect").on_click(cx.listener(
                        |this, _, window, cx| {
                            *this = Self::new(cx);
                            window.focus(&this.uri.focus_handle(cx));
                            cx.notify();
                        },
                    )),
                )
            });
        div().size_full().flex().flex_col().key_context(CONTEXT).track_focus(&self.focus)
            .bg(theme.canvas).text_color(theme.text).text_size(px(13.))
            .on_action(|_:&Close,window,_|window.remove_window())
            .on_action(|_:&FocusNext,window,_|window.focus_next())
            .on_action(|_:&FocusPrevious,window,_|window.focus_prev())
            .on_action(cx.listener(move |this,_:&Cancel,_,cx|cancel(this,cx)))
            .on_action(cx.listener(move |this,_:&ScanKeys,_,cx|this.read(submit,cx)))
            .on_action(cx.listener(move |_,_:&Find,window,cx|window.focus(&field.focus_handle(cx))))
            .child(toolbar)
            .child(self.access(cx))
            .when_some(self.error.clone(), |root,(message,read)| {
                root.child(div().flex().items_center().p_2().gap_2().text_color(theme.danger)
                    .child(message)
                    .child(Button::new("redis-retry",if matches!(read,Read::Value(..)) {"Refresh"} else {"Retry"})
                        .on_click(cx.listener(move |this,_,_,cx|this.read(read,cx)))))
            })
            .when(!connected,|root| {
                root.child(div().p_4().text_color(theme.text_muted).child(
                    "Use redis:// on a trusted network. The connection is not encrypted. The URL is masked and not saved."
                ))
            })
            .when(connected,|root| {
                root.child(div().flex().flex_1().min_h(px(0.)).child(self.key_list(cx)).child(self.inspector(cx)))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_batches_and_duplicate_binary_keys() {
        let mut keys = Keys::default();
        keys.append(Scan {
            keys: vec![],
            cursor: 42,
        });
        assert_eq!(keys.status(), "No matches yet");
        let key = Key {
            name: vec![255],
            kind: "set".into(),
            ttl: -1,
        };
        keys.append(Scan {
            keys: vec![key.clone()],
            cursor: 17,
        });
        keys.append(Scan {
            keys: vec![key],
            cursor: 0,
        });
        assert_eq!(keys.status(), "1 key found");
        assert_eq!(keys.cursor, 0);
        assert_eq!(ttl(keys.rows[0].ttl), "No expiry");
        assert_eq!(ttl(0), "<1s");
        assert_eq!(ttl(192), "3m 12s");
    }

    #[gpui::test]
    #[ignore = "REDIS_TEST_URI with hash session:42 and unrelated keys"]
    fn inspect_hash_by_keyboard(cx: &mut gpui::TestAppContext) {
        cx.update(bind_keys);
        let (view, cx) = cx.add_window_view(|_, cx| RedisBrowser::new(cx));
        let wait = |cx: &mut gpui::VisualTestContext| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                cx.run_until_parked();
                if cx.update(|_, cx| view.read(cx).pending.is_none()) {
                    break;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        cx.update(|_, cx| {
            view.update(cx, |browser, cx| {
                browser.uri.update(cx, |field, cx| {
                    field.set_text(std::env::var("REDIS_TEST_URI").unwrap(), cx)
                });
                browser.read(Read::Connect, cx);
            })
        });
        wait(cx);
        cx.update(|_, cx| {
            view.update(cx, |browser, cx| {
                assert!(browser.uri.read(cx).text().is_empty());
                assert!(browser.keys.rows.len() > 1);
                browser
                    .pattern
                    .update(cx, |field, cx| field.set_text("session:*", cx));
                browser.read(Read::Scan, cx);
            })
        });
        wait(cx);
        cx.update(|window, cx| {
            let browser = view.read(cx);
            assert_eq!(browser.keys.rows.len(), 1);
            window.focus(&browser.list_focus);
        });
        cx.simulate_keystrokes("down");
        wait(cx);
        cx.update(|_, cx| {
            let browser = view.read(cx);
            let page = browser.preview.as_ref().unwrap();
            assert_eq!(page.key.name, b"session:42");
            assert_eq!(page.key.kind, "hash");
            assert!(page.rows.contains(&("user".into(), "42".into())));
        });
    }
}
