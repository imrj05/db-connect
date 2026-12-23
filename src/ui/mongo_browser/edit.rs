//! One document at a time. Navigation is unavailable until the edit is resolved.
use gpui::{div, prelude::*, px, Context, Entity, Focusable, Subscription, Window};

use super::MongoBrowser;
use crate::db::{self, mongo::Change};
use crate::profiles::{Environment, WriteGuard};
use crate::theme::Theme;
use crate::ui::{
    components::{Button, CodeEditor},
    confirm::{self, ConfirmEvent, Confirmation, Request},
};

pub(super) struct Draft {
    editor: Entity<CodeEditor>,
    insert: bool,
}

pub(super) struct Asking {
    modal: Entity<Confirmation>,
    change: Change,
    _subscription: Subscription,
}

impl MongoBrowser {
    fn guard(&self) -> WriteGuard {
        self.environment
            .map_or(WriteGuard::Locked, |env| env.write_guard(self.unlocked))
    }

    pub(super) fn access_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_1()
            .p_2()
            .child("Access")
            .children(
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

    pub(super) fn edit_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.pending.is_some();
        let empty = self
            .results
            .as_ref()
            .is_none_or(|r| r.page.documents.is_empty());
        div()
            .flex()
            .gap_1()
            .p_2()
            .when(self.guard() != WriteGuard::Locked, |bar| {
                bar.child(
                    Button::new("add-document", "Add document")
                        .disabled(busy)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.begin_edit(true, window, cx)),
                        ),
                )
                .child(
                    Button::new("edit-document", "Edit document")
                        .disabled(busy || empty)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.begin_edit(false, window, cx)),
                        ),
                )
                .child(
                    Button::new("delete-document", "Delete document…")
                        .disabled(busy || empty)
                        .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
                )
            })
    }

    fn begin_edit(&mut self, insert: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.guard() == WriteGuard::Locked || self.pending.is_some() {
            return;
        }
        let Some(r) = &self.results else { return };
        let text = if insert {
            "{}".into()
        } else {
            let Some(value) = r.page.documents.get(r.selected) else {
                return;
            };
            format!("{value:#}")
        };
        let editor = cx.new(|cx| {
            let mut editor = CodeEditor::plain(cx);
            editor.set_text(text, cx);
            editor
        });
        window.focus(&editor.focus_handle(cx));
        self.draft = Some(Draft { editor, insert });
        self.error = None;
        cx.notify();
    }

    pub(super) fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing || self.asking.is_some() {
            return;
        }
        self.draft = None;
        self.error = None;
        window.focus(&self.focus);
        cx.notify();
    }

    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(draft), Some(r)) = (&self.draft, &self.results) else {
            return;
        };
        let text = draft.editor.read(cx).text();
        let change = if draft.insert {
            Change::insert(text)
        } else {
            Change::replace(&r.page, r.selected, text)
        };
        self.review(change, window, cx);
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.results else { return };
        self.review(Change::delete(&r.page, r.selected), window, cx);
    }

    fn review(
        &mut self,
        change: Result<Change, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some()
            || self.writing
            || self.asking.is_some()
            || self.guard() == WriteGuard::Locked
        {
            return;
        }
        let change = match change {
            Ok(change) => change,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        self.error = None;
        let verb = match change {
            Change::Insert { .. } => "Add",
            Change::Replace { .. } => "Replace",
            Change::Delete { .. } => "Delete",
        };
        if self.guard() == WriteGuard::Allowed && !matches!(change, Change::Delete { .. }) {
            self.write(change, cx);
            return;
        }
        let (Some(env), Some(database), Some(r)) =
            (self.environment, &self.database, &self.results)
        else {
            return;
        };
        let target = if matches!(change, Change::Insert { .. }) {
            "a new document".into()
        } else {
            let id = r.page.documents[r.selected]["_id"].to_string();
            format!(
                "document with _id {}",
                id.chars().take(120).collect::<String>()
            )
        };
        let request = Request {
            title: format!("{verb} document on {}?", env.label()),
            message: format!(
                "{verb} {target} in {database}.{}? This cannot be undone.",
                r.collection
            ),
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
                }
                if let Some(draft) = &this.draft {
                    window.focus(&draft.editor.focus_handle(cx));
                } else {
                    window.focus(&this.focus);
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
        let (Some(client), Some(database), Some(r)) =
            (self.client.clone(), self.database.clone(), &self.results)
        else {
            return;
        };
        let collection = r.collection.clone();
        let number = if matches!(change, Change::Delete { .. }) && r.page.documents.len() == 1 {
            r.number.saturating_sub(1)
        } else {
            r.number
        };
        let filter = r.filter.clone();
        // A submitted write cannot be cancelled like a read: it may already have committed.
        self.writing = true;
        cx.spawn(async move |this, cx| {
            let result =
                db::run(async move { client.write(&database, &collection, change).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.writing = false;
                match result {
                    Ok(()) => {
                        this.draft = None;
                        if let Some(r) = this.results.take() {
                            this.load(r.collection, filter, number, cx);
                        }
                    }
                    Err(error) => this.error = Some(error),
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
            .relative()
            .size_full()
            .bg(theme.canvas)
            .text_color(theme.text)
            .text_size(px(13.));
        if let Some(asking) = &self.asking {
            return root.child(confirm::overlay(asking.modal.clone()));
        }
        if self.writing {
            return root.p_4().child("Saving document…");
        }
        let draft = self.draft.as_ref().unwrap();
        let r = self.results.as_ref().unwrap();
        let title = if draft.insert {
            "Add document"
        } else {
            "Edit document · Keep _id unchanged"
        };
        root.flex()
            .flex_col()
            .key_context("MongoEdit")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &super::Apply, window, cx| this.save(window, cx)))
            .on_action(cx.listener(|this, _: &super::Cancel, window, cx| this.discard(window, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .child(div().flex_1().truncate().child(format!(
                        "{} · {}.{} · {title}",
                        self.environment.unwrap().word(),
                        self.database.as_deref().unwrap(),
                        r.collection
                    )))
                    .child(
                        Button::new("discard", "Cancel")
                            .on_click(cx.listener(|this, _, window, cx| this.discard(window, cx))),
                    )
                    .child(
                        Button::new("save-document", "Save")
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
            .when_some(self.error.clone(), |root, error| {
                root.child(div().p_2().text_color(theme.danger).child(error))
            })
            .child(div().flex_1().min_h(px(0.)).child(draft.editor.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Results;
    use super::*;

    #[gpui::test]
    fn guarded_edits_validate_then_confirm_and_escape_returns_to_draft(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            crate::ui::bind_code_editor_keys(cx);
            super::super::bind_keys(cx);
            confirm::bind_keys(cx);
        });
        let (view, cx) = cx.add_window_view(|_, cx| MongoBrowser::new(cx));
        cx.update(|window, cx| {
            view.update(cx, |browser, cx| {
                browser.database = Some("shop".into());
                browser.results = Some(Results {
                    collection: "orders".into(),
                    filter: String::new(),
                    number: 0,
                    page: Default::default(),
                    selected: 0,
                });
                browser.begin_edit(true, window, cx);
                assert!(browser.draft.is_none());
                browser.environment = Some(Environment::Production);
                browser.begin_edit(true, window, cx);
                assert!(browser.draft.is_none());
                browser.unlocked = true;
                browser.begin_edit(true, window, cx);
                let editor = browser.draft.as_ref().unwrap().editor.clone();
                editor.update(cx, |editor, cx| editor.set_text("{", cx));
                browser.save(window, cx);
                assert!(browser.error.as_ref().unwrap().contains("column"));
                assert!(browser.asking.is_none());
                editor.update(cx, |editor, cx| editor.set_text("{}", cx));
                browser.save(window, cx);
                assert!(browser.asking.is_some());
            })
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            let browser = view.read(cx);
            assert!(browser.asking.is_none());
            assert_eq!(browser.draft.as_ref().unwrap().editor.read(cx).text(), "{}");
            assert!(!browser.writing);
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(view.read(cx).draft.is_none()));
    }
}
