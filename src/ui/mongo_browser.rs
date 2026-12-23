//! MongoDB window. Keep document navigation out of the SQL workspace.
mod edit;
use crate::profiles::Environment;
use std::future::Future;

use futures_util::future::{abortable, AbortHandle};
use gpui::{
    actions, div, prelude::*, px, size, App, Bounds, Context, Entity, FocusHandle, Focusable,
    KeyBinding, Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowOptions,
};

use super::components::{Button, FocusNext, FocusPrevious, ListRow, Submitted, TextField};
use crate::db::{
    self,
    mongo::{Mongo, Page, PAGE_SIZE},
};
use crate::theme::Theme;

const CONTEXT: &str = "MongoBrowser";
actions!(
    mongo_browser,
    [Close, Cancel, Find, Apply, PreviousDocument, NextDocument]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-enter", Apply, Some("MongoEdit")),
        KeyBinding::new("escape", Cancel, Some("MongoEdit")),
        KeyBinding::new("escape", Cancel, Some("MongoEdit > CodeEditor")),
        KeyBinding::new("secondary-w", Close, Some(CONTEXT)),
        KeyBinding::new("secondary-.", Cancel, Some(CONTEXT)),
        KeyBinding::new("secondary-f", Find, Some(CONTEXT)),
        KeyBinding::new("secondary-enter", Apply, Some(CONTEXT)),
        KeyBinding::new("up", PreviousDocument, Some(CONTEXT)),
        KeyBinding::new("down", NextDocument, Some(CONTEXT)),
    ]);
}

pub fn open(cx: &mut App) {
    if let Some(handle) = cx
        .windows()
        .into_iter()
        .find_map(|w| w.downcast::<MongoBrowser>())
    {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let bounds = Bounds::centered(None, size(px(1080.), px(680.)), cx);
    if let Err(error) = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(820.), px(460.))),
            titlebar: Some(TitlebarOptions {
                title: Some("MongoDB".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |window, cx| {
            crate::theme::follow_system(window);
            let browser = cx.new(MongoBrowser::new);
            let weak = browser.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                weak.update(cx, |this, cx| {
                    if this.draft.is_some() {
                        this.error = Some("Save or cancel the document before closing.".into());
                        cx.notify();
                    }
                    !this.writing && this.draft.is_none() && this.asking.is_none()
                })
                .unwrap_or(true)
            });
            window.focus(&browser.read(cx).uri.focus_handle(cx));
            browser
        },
    ) {
        eprintln!("Couldn't open MongoDB: {error:#}");
    }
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

struct Results {
    collection: String,
    filter: String,
    number: usize,
    page: Page,
    selected: usize,
}

pub(super) struct MongoBrowser {
    focus: FocusHandle,
    uri: Entity<TextField>,
    filter: Entity<TextField>,
    _subscriptions: Vec<Subscription>,
    pending: Option<Pending>,
    error: Option<String>,
    client: Option<Mongo>,
    databases: Vec<String>,
    database: Option<String>,
    collections: Vec<String>,
    results: Option<Results>,
    json: bool,
    environment: Option<Environment>,
    unlocked: bool,
    draft: Option<edit::Draft>,
    asking: Option<edit::Asking>,
    writing: bool,
}

impl MongoBrowser {
    fn new(cx: &mut Context<Self>) -> Self {
        let uri = cx.new(|cx| TextField::new("mongodb://localhost:27017", cx).masked());
        let filter = cx.new(|cx| TextField::new("Filter · {\"status\": \"paid\"}", cx));
        let subscriptions = vec![
            cx.subscribe(&uri, |this, _, _: &Submitted, cx| this.submit(cx)),
            cx.subscribe(&filter, |this, _, _: &Submitted, cx| this.submit(cx)),
        ];
        Self {
            focus: cx.focus_handle(),
            uri,
            filter,
            _subscriptions: subscriptions,
            pending: None,
            error: None,
            client: None,
            databases: vec![],
            database: None,
            collections: vec![],
            results: None,
            json: false,
            environment: None,
            unlocked: false,
            draft: None,
            asking: None,
            writing: false,
        }
    }

    // Replacing a request drops both the UI continuation and the database future.
    fn request<T: Send + 'static>(
        &mut self,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        let (future, abort) = abortable(work);
        let task = cx.spawn(async move |this, cx| {
            let Ok(result) = db::run(future).await else {
                return;
            };
            let _ = this.update(cx, |browser, cx| {
                browser.pending = None;
                match result {
                    Ok(value) => done(browser, value, cx),
                    Err(error) => browser.error = Some(error),
                }
                cx.notify();
            });
        });
        self.pending = Some(Pending { abort, _task: task });
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if let Some(results) = &self.results {
            let filter = self.filter.read(cx).text().trim().to_owned();
            self.load(results.collection.clone(), filter, 0, cx);
        } else if self.client.is_none() {
            let uri = self.uri.read(cx).text().trim().to_owned();
            self.request(
                Mongo::connect(uri.clone()),
                move |this, (client, databases), cx| {
                    if this.uri.read(cx).text().trim() != uri {
                        this.error = Some("URL changed. Connect again.".into());
                        return;
                    }
                    this.client = Some(client);
                    this.databases = databases;
                    this.uri.update(cx, |field, cx| field.set_text("", cx));
                },
                cx,
            );
        }
    }

    fn choose_database(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.request(
            async move {
                let collections = client.collections(&name).await?;
                Ok((name, collections))
            },
            |this, (name, collections), _| {
                this.database = Some(name);
                this.collections = collections;
                this.results = None;
            },
            cx,
        );
    }

    fn load(&mut self, collection: String, filter: String, number: usize, cx: &mut Context<Self>) {
        let (Some(client), Some(database)) = (self.client.clone(), self.database.clone()) else {
            return;
        };
        let draft = self.filter.read(cx).text().to_owned();
        self.request(
            async move {
                let page = client.page(&database, &collection, &filter, number).await?;
                Ok(Results {
                    collection,
                    filter,
                    number,
                    page,
                    selected: 0,
                })
            },
            move |this, results, cx| {
                if this.filter.read(cx).text() == draft && draft != results.filter {
                    this.filter
                        .update(cx, |field, cx| field.set_text(results.filter.clone(), cx));
                }
                this.results = Some(results);
            },
            cx,
        );
    }

    pub(super) fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(results) = &mut self.results {
            results.selected = index.min(results.page.documents.len().saturating_sub(1));
            cx.notify();
        }
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let mut sidebar = div()
            .id("mongo-sidebar")
            .w(px(205.))
            .flex_shrink_0()
            .overflow_y_scroll()
            .bg(theme.surface_muted)
            .border_r_1()
            .border_color(theme.border)
            .p_2()
            .child("Databases");
        for (i, name) in self.databases.iter().enumerate() {
            let active = self.database.as_ref() == Some(name);
            let name = name.clone();
            sidebar = sidebar.child(
                ListRow::new(("database", i), name.clone())
                    .selected(active)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.choose_database(name.clone(), cx)),
                    ),
            );
            if active {
                let mut items = div()
                    .pl_3()
                    .when(self.collections.is_empty(), |d| d.child("No collections"));
                for (j, collection) in self.collections.iter().enumerate() {
                    let selected = self
                        .results
                        .as_ref()
                        .is_some_and(|r| r.collection == *collection);
                    let collection = collection.clone();
                    items = items.child(
                        ListRow::new(("collection", j), collection.clone())
                            .selected(selected)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.load(collection.clone(), String::new(), 0, cx)
                            })),
                    );
                }
                sidebar = sidebar.child(items);
            }
        }
        sidebar
    }

    fn content(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(r) = &self.results else {
            let message = if self.databases.is_empty() {
                "No databases available"
            } else if self.database.is_none() {
                "Choose a database"
            } else {
                "Choose a collection"
            };
            return div().p_4().child(message).into_any_element();
        };
        let count = r.page.documents.len();
        let start = r.number * PAGE_SIZE;
        let status = if count > 0 {
            format!("Documents {}–{}", start + 1, start + count)
        } else if r.number > 0 {
            "No more documents".into()
        } else if r.filter.is_empty() || r.filter == "{}" {
            "Empty collection".into()
        } else {
            "No matching documents".into()
        };
        let busy = self.pending.is_some();
        let row = || div().flex().items_center().gap_2().p_2();
        let theme = Theme::default();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .child(
                row()
                    .child(div().flex_1().truncate().child(r.collection.clone()))
                    .children([(false, "Grid"), (true, "JSON")].map(|(json, label)| {
                        let button = Button::new(label, label).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.json = json;
                                cx.notify();
                            },
                        ));
                        if self.json == json {
                            button.primary()
                        } else {
                            button
                        }
                    })),
            )
            .child(
                row()
                    .child(div().flex_1().min_w(px(0.)).child(self.filter.clone()))
                    .child(
                        Button::new("apply-filter", "Apply")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    )
                    .child(
                        Button::new("clear-filter", "Clear filter")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.filter.update(cx, |field, cx| field.set_text("", cx));
                                this.submit(cx);
                            })),
                    ),
            )
            .when(self.environment.is_some(), |layout| {
                layout.child(self.edit_buttons(cx))
            })
            .child(super::mongo_documents::documents(
                &r.page.documents,
                self.json,
                r.selected,
                cx,
            ))
            .child(
                row()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1().child(status))
                    .children(
                        [
                            ("Previous", r.number.saturating_sub(1), r.number == 0),
                            ("Next", r.number + 1, !r.page.has_next),
                        ]
                        .map(|(label, number, disabled)| {
                            Button::new(label, label)
                                .disabled(disabled || busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(r) = &this.results {
                                        this.load(
                                            r.collection.clone(),
                                            r.filter.clone(),
                                            number,
                                            cx,
                                        );
                                    }
                                }))
                        }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for MongoBrowser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.writing || self.asking.is_some() || self.draft.is_some() {
            return self.editing(cx).into_any_element();
        }
        let theme = Theme::default();
        let busy = self.pending.is_some();
        let selected = self.results.as_ref().map_or(0, |r| r.selected);
        let cancel = |this: &mut Self, cx: &mut Context<Self>| {
            this.pending = None;
            cx.notify();
        };
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.canvas)
            .text_color(theme.text)
            .text_size(px(13.))
            .on_action(|_: &Close, window, _| window.remove_window())
            .on_action(|_: &FocusNext, window, _| window.focus_next())
            .on_action(|_: &FocusPrevious, window, _| window.focus_prev())
            .on_action(cx.listener(move |this, _: &Cancel, _, cx| cancel(this, cx)))
            .on_action(cx.listener(|this, _: &Apply, _, cx| this.submit(cx)))
            .on_action(cx.listener(|this, _: &Find, window, cx| {
                if this.results.is_some() {
                    window.focus(&this.filter.focus_handle(cx));
                } else if this.client.is_none() {
                    window.focus(&this.uri.focus_handle(cx));
                }
            }))
            .on_action(cx.listener(move |this, _: &PreviousDocument, _, cx| {
                this.select(selected.saturating_sub(1), cx)
            }))
            .on_action(
                cx.listener(move |this, _: &NextDocument, _, cx| this.select(selected + 1, cx)),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .p_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child("MongoDB")
                    .when(self.client.is_some(), |bar| {
                        bar.child(self.environment.map_or("Read only", Environment::word))
                            .when(self.environment == Some(Environment::Production), |bar| {
                                bar.child(Button::new("production-lock", if self.unlocked { "Lock writes" } else { "Unlock writes" })
                                    .on_click(cx.listener(|this,_,_,cx| {
                                        this.unlocked = !this.unlocked;
                                        cx.notify();
                                    })))
                            })
                    })
                    .when(self.client.is_none(), |bar| {
                        bar.child(div().flex_1().min_w(px(0.)).child(self.uri.clone()))
                            .child(
                                Button::new("mongo-connect", "Connect")
                                    .primary()
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                            )
                    })
                    .when(self.client.is_some(), |bar| {
                        bar.child(div().flex_1()).child(
                            Button::new("disconnect", "Disconnect").on_click(cx.listener(
                                |this, _, window, cx| {
                                    *this = Self::new(cx);
                                    window.focus(&this.uri.focus_handle(cx));
                                    cx.notify();
                                },
                            )),
                        )
                    })
                    .when(busy, |bar| {
                        bar.child("Loading…").child(
                            Button::new("cancel", "Cancel")
                                .on_click(cx.listener(move |this, _, _, cx| cancel(this, cx))),
                        )
                    }),
            )
            .when_some(self.error.clone(), |root, error| {
                root.child(div().p_2().text_color(theme.danger).child(error))
            })
            .when(self.client.is_some(), |root| {
                root.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h(px(0.))
                        .child(self.sidebar(cx))
                        .child(self.content(cx)),
                )
            })
            .when(self.client.is_none(), |root| {
                root.child(self.access_picker(cx)).child(div().p_4().text_color(theme.text_muted).child(
                    "Enter a mongodb:// URL. The URL is not saved. Choose an environment to enable document editing.",
                ))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn opening_twice_reuses_the_browser(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            open(cx);
            open(cx);
            assert_eq!(
                cx.windows()
                    .iter()
                    .filter(|w| w.downcast::<MongoBrowser>().is_some())
                    .count(),
                1
            );
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    #[ignore = "requires MONGODB_TEST_URI with shop.orders: 51 documents, 25 paid"]
    fn browse_orders(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| MongoBrowser::new(cx));
        let wait = |cx: &mut gpui::VisualTestContext| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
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
                    field.set_text(std::env::var("MONGODB_TEST_URI").unwrap(), cx)
                });
                browser.submit(cx);
            })
        });
        wait(cx);
        cx.update(|_, cx| {
            view.update(cx, |browser, cx| {
                assert!(browser.uri.read(cx).text().is_empty());
                assert!(browser.databases.iter().any(|db| db == "shop"));
                browser.choose_database("shop".into(), cx);
            })
        });
        wait(cx);
        cx.update(|_, cx| {
            view.update(cx, |browser, cx| {
                assert!(browser.collections.iter().any(|c| c == "orders"));
                browser.load("orders".into(), String::new(), 0, cx);
            })
        });
        wait(cx);
        cx.update(|_, cx| {
            view.update(cx, |browser, cx| {
                assert!(browser.results.as_ref().unwrap().page.has_next);
                browser.json = true;
                browser
                    .filter
                    .update(cx, |field, cx| field.set_text(r#"{"status":"paid"}"#, cx));
                browser.submit(cx);
            })
        });
        wait(cx);
        cx.update(|_, cx| {
            view.update(cx, |browser, cx| {
                assert_eq!(browser.results.as_ref().unwrap().page.documents.len(), 25);
                browser
                    .filter
                    .update(cx, |field, cx| field.set_text("{", cx));
                browser.submit(cx);
            })
        });
        wait(cx);
        cx.update(|_, cx| {
            let browser = view.read(cx);
            assert!(browser.error.as_ref().unwrap().contains("column"));
            assert_eq!(browser.results.as_ref().unwrap().page.documents.len(), 25);
        });
    }
}
