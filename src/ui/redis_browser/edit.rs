//! Only edit a selected key. Keep its raw name and field separate from display text.
use super::{Read, RedisBrowser};
use crate::db::{
    self,
    redis::{display, Change, MAX_EXPIRY_SECONDS},
};
use crate::profiles::{Environment, WriteGuard};
use crate::theme::Theme;
use crate::ui::{
    components::{Button, CodeEditor, TextField},
    confirm::{self, ConfirmEvent, Confirmation, Request},
};
use gpui::{div, prelude::*, px, Context, Entity, Focusable, Subscription, Window};

pub(super) enum Draft {
    Value {
        field: Option<String>,
        editor: Entity<CodeEditor>,
    },
    Expiry(Entity<TextField>),
}

impl Draft {
    fn focus(&self, window: &mut Window, cx: &Context<RedisBrowser>) {
        window.focus(&match self {
            Self::Value { editor, .. } => editor.focus_handle(cx),
            Self::Expiry(input) => input.focus_handle(cx),
        });
    }

    fn change(&self, cx: &Context<RedisBrowser>) -> Result<Change, String> {
        match self {
            Self::Value { field, editor } => {
                let value = editor.read(cx).text().to_owned();
                Ok(match field {
                    Some(field) => Change::SetField {
                        field: field.clone(),
                        value,
                    },
                    None => Change::SetString(value),
                })
            }
            Self::Expiry(input) => input
                .read(cx)
                .text()
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|n| (1..=MAX_EXPIRY_SECONDS).contains(n))
                .map(Change::SetExpiry)
                .ok_or_else(|| "Enter a positive whole number of seconds within range.".into()),
        }
    }
}

pub(super) struct Asking {
    modal: Entity<Confirmation>,
    change: Change,
    _subscription: Subscription,
}

impl RedisBrowser {
    fn guard(&self) -> WriteGuard {
        self.environment
            .map_or(WriteGuard::Locked, |env| env.write_guard(self.unlocked))
    }

    pub(super) fn writable(&self) -> bool {
        self.guard() != WriteGuard::Locked
            && self.pending.is_none()
            && !self.writing
            && self.asking.is_none()
    }

    pub(super) fn access(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = div().flex().items_center().gap_1().p_2().child("Access");
        if self.client.is_some() {
            return bar
                .child(self.environment.map_or("Read only", Environment::label))
                .when(self.environment == Some(Environment::Production), |bar| {
                    bar.child(
                        Button::new(
                            "redis-lock",
                            if self.unlocked {
                                "Lock writes"
                            } else {
                                "Unlock writes"
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.unlocked = !this.unlocked;
                            cx.notify();
                        })),
                    )
                });
        }
        bar.children(
            std::iter::once(None)
                .chain(Environment::ALL.map(Some))
                .map(|env| {
                    let label = env.map_or("Read only", Environment::label);
                    let button = Button::new(label, label)
                        .disabled(self.pending.is_some())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.environment = env;
                            this.unlocked = false;
                            cx.notify();
                        }));
                    if env == self.environment {
                        button.primary()
                    } else {
                        button
                    }
                }),
        )
    }

    pub(super) fn key_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let expiring = self.preview.as_ref().is_some_and(|p| p.key.ttl >= 0);
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(
                Button::new("set-expiry", "Set expiry…").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.begin(None, window, cx);
                    },
                )),
            )
            .when(expiring, |bar| {
                bar.child(Button::new("remove-expiry", "Remove expiry").on_click(
                    cx.listener(|this, _, window, cx| this.review(Change::Persist, window, cx)),
                ))
            })
            .child(Button::new("delete-key", "Delete key…").danger().on_click(
                cx.listener(|this, _, window, cx| this.review(Change::Delete, window, cx)),
            ))
    }

    pub(super) fn begin(
        &mut self,
        row: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable() {
            return;
        }
        let Some(page) = &self.preview else { return };
        let draft = if let Some(row) = row {
            let Some(Some((name, value))) = page.editable.get(row) else {
                return;
            };
            let field = (page.key.kind == "hash").then(|| name.clone());
            let editor = cx.new(|cx| {
                let mut editor = CodeEditor::plain(cx);
                editor.set_text(value.clone(), cx);
                editor
            });
            Draft::Value { field, editor }
        } else {
            Draft::Expiry(cx.new(|cx| TextField::new("Seconds from now", cx)))
        };
        self.error = None;
        draft.focus(window, cx);
        self.draft = Some(draft);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        match draft.change(cx) {
            Ok(change) => self.review(change, window, cx),
            Err(message) => {
                self.error = Some((message, Read::Scan));
                cx.notify();
            }
        }
    }

    fn review(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable() {
            return;
        }
        let (Some(page), Some(env)) = (&self.preview, self.environment) else {
            return;
        };
        self.error = None;
        if self.guard() == WriteGuard::Allowed && !matches!(change, Change::Delete) {
            self.write(change, cx);
            return;
        }
        let key = display(&page.key.name);
        let action = match &change {
            Change::SetString(_) => format!("Replace the string at {key:?}"),
            Change::SetField { field, .. } => format!("Replace field {field:?} in {key:?}"),
            Change::SetExpiry(seconds) => format!("Expire {key:?} in {seconds} seconds"),
            Change::Persist => format!("Remove the expiry from {key:?}"),
            Change::Delete => format!("Permanently delete {key:?} and its value"),
        };
        let verb = if matches!(change, Change::Delete) {
            "Delete"
        } else {
            "Save"
        };
        let request = Request {
            title: format!("{verb} on {}?", env.label()),
            message: format!("{action}?"),
            verb: verb.into(),
            statements: vec![],
            copy: false,
            blocked: None,
        };
        let modal = cx.new(|cx| Confirmation::new(request, cx));
        let subscription = cx.subscribe_in(
            &modal,
            window,
            |this, _, answer: &ConfirmEvent, window, cx| {
                let Some(asking) = this.asking.take() else {
                    return;
                };
                if *answer == ConfirmEvent::Confirmed {
                    this.write(asking.change, cx);
                } else if let Some(draft) = &this.draft {
                    draft.focus(window, cx);
                } else {
                    window.focus(&this.list_focus);
                }
                cx.notify();
            },
        );
        window.focus(&modal.focus_handle(cx));
        self.asking = Some(Asking {
            modal,
            change,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn write(&mut self, change: Change, cx: &mut Context<Self>) {
        let (Some(client), Some(index), Some(page)) =
            (self.client.clone(), self.selected, &self.preview)
        else {
            return;
        };
        let key = page.key.name.clone();
        let delete = matches!(change, Change::Delete);
        // The browser is frozen during a write. Cancelling a read must never abort a write.
        self.writing = true;
        cx.spawn(async move |this, cx| {
            let result = db::run(async move { client.write(&key, change).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.writing = false;
                this.draft = None;
                this.preview = None;
                match result {
                    Ok(()) if delete => this.remove_key(index),
                    Ok(()) => this.read(Read::Value(index, 0), cx),
                    // Retry only the read, never a possibly committed write.
                    Err(message) => this.error = Some((message, Read::Value(index, 0))),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn editing(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let root = div()
            .size_full()
            .relative()
            .bg(theme.canvas)
            .text_color(theme.text)
            .text_size(px(13.));
        if let Some(asking) = &self.asking {
            return root.child(confirm::overlay(asking.modal.clone()));
        }
        if self.writing {
            return root.p_4().child("Saving Redis change…");
        }
        let (Some(draft), Some(page), Some(env)) = (&self.draft, &self.preview, self.environment)
        else {
            return root;
        };
        let (label, input) = match draft {
            Draft::Value { editor, field } => (
                field
                    .as_ref()
                    .map_or("Edit string".into(), |name| format!("Edit field {name:?}")),
                editor.clone().into_any_element(),
            ),
            Draft::Expiry(input) => (
                "Set expiry in seconds".into(),
                input.clone().into_any_element(),
            ),
        };
        let discard = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.draft = None;
            this.error = None;
            window.focus(&this.list_focus);
            cx.notify();
        };
        root.key_context("RedisEdit")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .on_action(cx.listener(|this, _: &super::Save, window, cx| this.save(window, cx)))
            .on_action(
                cx.listener(move |this, _: &super::Cancel, window, cx| discard(this, window, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().truncate().child(format!(
                        "{} · {label} · {:?}",
                        env.word(),
                        display(&page.key.name)
                    )))
                    .child(Button::new("discard", "Cancel").on_click(
                        cx.listener(move |this, _, window, cx| discard(this, window, cx)),
                    ))
                    .child(
                        Button::new("save", "Save")
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
            .when_some(self.error.clone(), |root, (message, _)| {
                root.child(div().text_color(theme.danger).child(message))
            })
            .child(div().flex_1().min_h(px(0.)).child(input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::redis::{Key, Preview};

    #[gpui::test]
    fn staged_delete_and_expiry_require_confirmation(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::ui::bind_text_field_keys(cx);
            crate::ui::bind_code_editor_keys(cx);
            super::super::bind_keys(cx);
            confirm::bind_keys(cx);
        });
        let (view, cx) = cx.add_window_view(|_, cx| RedisBrowser::new(cx));
        cx.update(|window, cx| {
            view.update(cx, |browser, cx| {
                let key = Key {
                    name: b"session:42".to_vec(),
                    kind: "hash".into(),
                    ttl: -1,
                };
                browser.keys.rows.push(key.clone());
                browser.selected = Some(0);
                browser.preview = Some(Preview {
                    key,
                    rows: vec![("user".into(), "42".into())],
                    editable: vec![Some(("user".into(), "42".into()))],
                    cursor: 0,
                });
                browser.review(Change::Delete, window, cx);
                assert!(browser.asking.is_none());
                browser.environment = Some(Environment::Production);
                browser.begin(Some(0), window, cx);
                assert!(browser.draft.is_none());
                browser.environment = Some(Environment::Staging);
                browser.review(Change::Delete, window, cx);
                assert!(matches!(
                    browser.asking.as_ref().unwrap().change,
                    Change::Delete
                ));
                assert!(!browser.writing);
            })
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            view.update(cx, |browser, cx| {
                assert!(browser.asking.is_none());
                assert_eq!(browser.keys.rows.len(), 1);
                browser.begin(None, window, cx);
                let Draft::Expiry(input) = browser.draft.as_ref().unwrap() else {
                    panic!()
                };
                input.update(cx, |field, cx| field.set_text("0", cx));
            })
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            let browser = view.read(cx);
            assert!(browser.error.is_some());
            assert!(browser.asking.is_none());
            let Draft::Expiry(input) = browser.draft.as_ref().unwrap() else {
                panic!()
            };
            let input = input.clone();
            input.update(cx, |field, cx| field.set_text("60", cx));
        });
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            assert!(matches!(
                view.read(cx).asking.as_ref().unwrap().change,
                Change::SetExpiry(60)
            ))
        });
        cx.simulate_keystrokes("escape");
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            view.update(cx, |browser, cx| {
                assert!(browser.draft.is_none());
                browser.begin(Some(0), window, cx);
                let Draft::Value { editor, .. } = browser.draft.as_ref().unwrap() else {
                    panic!()
                };
                editor.update(cx, |editor, cx| editor.set_text(" 43\n", cx));
                browser.save(window, cx);
                assert!(matches!(&browser.asking.as_ref().unwrap().change,
                Change::SetField{field,value} if field=="user" && value==" 43\n"));
            })
        });
    }
}
