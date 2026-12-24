//! The right-hand panel: the selected row as a list of fields, each value shown
//! in full (design.md §3 and §7). The grid cuts long values at the column edge;
//! this is where they can be read.
//!
//! With two or more rows selected (Space or ⌘-click), it describes them
//! together, as Finder's Get Info does: a value they share is shown, and a
//! field where they differ says "Multiple values" and how many.
//!
//! On a table that can be edited, each value sits in a box: clicking it opens
//! an editor there, and Enter (or clicking away) keeps what was typed as a
//! pending edit of that cell, the same edit the grid makes, and of each
//! selected row when several are described. Esc puts the value back.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, svg, AnyElement, App, ElementId, Entity, FontWeight, SharedString, Window,
};

use super::components::{EmptyState, SearchField, TextField};
use super::grid::{Field, RowDetails};
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;

/// A value longer than this is cut, so one huge document cannot stall a frame.
pub const MAX_VALUE_CHARS: usize = 20_000;

const MONO: &str = "Menlo";

/// The fields whose name contains `query`, ignoring case and surrounding
/// spaces. An empty query keeps every field.
pub fn matching_fields(fields: &[Field], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    fields
        .iter()
        .enumerate()
        .filter(|(_, field)| query.is_empty() || field.name.to_lowercase().contains(&query))
        .map(|(index, _)| index)
        .collect()
}

/// A value as the inspector shows it: line breaks kept, tabs as four spaces,
/// cut at [`MAX_VALUE_CHARS`].
pub fn value_text(value: &str) -> String {
    let mut text: String = value
        .chars()
        .take(MAX_VALUE_CHARS)
        .collect::<String>()
        .replace('\t', "    ")
        .replace("\r\n", "\n");
    if value.chars().nth(MAX_VALUE_CHARS).is_some() {
        text.push_str("\n… cut at 20,000 characters");
    }
    text
}

/// "Multiple values · 3 distinct", for a field the selected rows disagree on.
pub fn multiple_text(distinct: usize) -> String {
    format!(
        "Multiple values · {} distinct",
        super::grid::thousands(distinct)
    )
}

/// The header's count: "Row 12", or "3 rows" when several are described.
fn rows_text(details: &RowDetails) -> String {
    if details.rows > 1 {
        format!("{} rows", super::grid::thousands(details.rows))
    } else {
        format!("Row {}", super::grid::thousands(details.row + 1))
    }
}

type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Inspector {
    details: Option<RowDetails>,
    search: Entity<SearchField>,
    on_pick: OnPick,
    on_edit: Option<OnPick>,
    /// The open editor: the field it edits, by column.
    editor: Option<(usize, Entity<TextField>)>,
}

impl Inspector {
    /// `on_pick` gets a field's column index when it is clicked.
    pub fn new(
        details: Option<RowDetails>,
        search: Entity<SearchField>,
        on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            details,
            search,
            on_pick: Rc::new(on_pick),
            on_edit: None,
            editor: None,
        }
    }

    /// Editable fields: `on_edit` gets a field's column when its box is
    /// clicked, and `editor` is drawn in place of the field it edits.
    pub fn editing(
        mut self,
        editor: Option<(usize, Entity<TextField>)>,
        on_edit: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.editor = editor;
        self.on_edit = Some(Rc::new(on_edit));
        self
    }

    fn field(
        index: usize,
        field: &Field,
        selected: bool,
        on_pick: OnPick,
        edit: Option<(OnPick, Option<Entity<TextField>>)>,
        theme: Theme,
    ) -> AnyElement {
        let value = match &field.value {
            _ if field.distinct > 1 => div()
                .italic()
                .text_color(theme.text_subtle)
                .child(multiple_text(field.distinct)),
            Some(text) => div()
                .text_color(theme.sidebar_text)
                .child(SharedString::from(value_text(text))),
            None => div().italic().text_color(theme.text_subtle).child("NULL"),
        };

        div()
            .id(ElementId::Name(format!("field-{index}").into()))
            .relative()
            .flex()
            .flex_col()
            .gap_1()
            .px(px(12.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .when(selected, |row| {
                row.bg(theme.selection_muted).child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(2.0))
                        .bg(theme.accent),
                )
            })
            .when(!selected, |row| {
                row.hover(move |style| style.bg(theme.sidebar_hover))
            })
            .on_click(move |_, window, cx| on_pick(index, window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(field.primary_key, |label| {
                        label.child(
                            svg()
                                .path(IconKind::Key.path(IconTone::Muted))
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(theme.text_muted),
                        )
                    })
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.sidebar_text)
                            .child(field.name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.text_subtle)
                            .child(field.type_name.clone()),
                    ),
            )
            .map(|row| {
                let value = value.font_family(MONO).text_size(px(12.0));
                match edit {
                    None => row.child(value),
                    Some((_, Some(editor))) => row.child(editor),
                    // design.md §7: an editable value sits in a box, tinted
                    // amber while it has a pending edit, as its grid cell is.
                    Some((on_edit, None)) => row.child(
                        div()
                            .id(ElementId::Name(format!("field-value-{index}").into()))
                            .min_h(px(28.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if field.pending {
                                theme.env_staging
                            } else {
                                theme.border
                            })
                            .bg(if field.pending {
                                theme.cell_dirty_bg
                            } else {
                                theme.surface
                            })
                            .cursor_text()
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                on_edit(index, window, cx);
                            })
                            .child(value),
                    ),
                }
            })
            .into_any_element()
    }
}

impl RenderOnce for Inspector {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();

        let header = div()
            .h(px(32.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .h_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .border_b_2()
                    .border_color(theme.accent)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.sidebar_text)
                    .child("Details"),
            )
            .children(self.details.as_ref().map(|details| {
                div()
                    .pr(px(4.0))
                    .text_size(px(11.0))
                    .text_color(theme.sidebar_text_muted)
                    .child(rows_text(details))
            }));

        let body: AnyElement =
            match &self.details {
                None => div()
                    .p(px(16.0))
                    .child(
                        EmptyState::new("No row selected")
                            .description("Select a row to see its fields here.")
                            .on_sidebar(),
                    )
                    .into_any_element(),
                Some(details) => {
                    let query = self.search.read(cx).text(cx).to_string();
                    let matches = matching_fields(&details.fields, &query);

                    if matches.is_empty() {
                        div()
                            .p(px(16.0))
                            .text_size(px(12.0))
                            .text_color(theme.sidebar_text_muted)
                            .child(format!("No fields match \u{201c}{}\u{201d}.", query.trim()))
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .flex_col()
                            .children(matches.into_iter().map(|index| {
                                let edit = self.on_edit.clone().filter(|_| details.editable).map(
                                    |on_edit| {
                                        let editor = self
                                            .editor
                                            .as_ref()
                                            .filter(|(column, _)| *column == index)
                                            .map(|(_, editor)| editor.clone());
                                        (on_edit, editor)
                                    },
                                );
                                Self::field(
                                    index,
                                    &details.fields[index],
                                    index == details.selected_column,
                                    self.on_pick.clone(),
                                    edit,
                                    theme,
                                )
                            }))
                            .into_any_element()
                    }
                }
            };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_l_1()
            .border_color(theme.border)
            .child(header)
            .when(self.details.is_some(), |panel| {
                panel.child(
                    div()
                        .flex_shrink_0()
                        .p(px(8.0))
                        .border_b_1()
                        .border_color(theme.border_subtle)
                        .child(self.search.clone()),
                )
            })
            .child(
                div()
                    .id("inspector-fields")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str) -> Field {
        Field {
            name: name.to_string(),
            type_name: "text".to_string(),
            primary_key: false,
            value: None,
            distinct: 1,
            pending: false,
        }
    }

    #[test]
    fn several_rows_are_counted_and_differences_named() {
        let details = |row, rows| RowDetails {
            row,
            selected_column: 0,
            rows,
            indices: Vec::new(),
            editable: false,
            fields: Vec::new(),
        };
        assert_eq!(rows_text(&details(11, 1)), "Row 12");
        assert_eq!(rows_text(&details(11, 3)), "3 rows");
        assert_eq!(multiple_text(1200), "Multiple values · 1,200 distinct");
    }

    #[test]
    fn an_empty_query_keeps_every_field() {
        let fields = [field("id"), field("email")];
        assert_eq!(matching_fields(&fields, "  "), [0, 1]);
    }

    #[test]
    fn search_matches_names_ignoring_case() {
        let fields = [
            field("id"),
            field("Email"),
            field("shipped_at"),
            field("placed_at"),
        ];
        assert_eq!(matching_fields(&fields, "MAIL"), [1]);
        assert_eq!(matching_fields(&fields, " _at "), [2, 3]);
        assert!(matching_fields(&fields, "zzz").is_empty());
    }

    #[test]
    fn values_keep_their_lines() {
        assert_eq!(value_text("a\r\nb\n\tc"), "a\nb\n    c");
    }

    #[test]
    fn huge_values_are_cut_with_a_note() {
        let text = value_text(&"x".repeat(MAX_VALUE_CHARS + 1));
        assert!(text.starts_with(&"x".repeat(MAX_VALUE_CHARS)));
        assert!(text.ends_with("cut at 20,000 characters"));
        assert_eq!(
            value_text(&"x".repeat(MAX_VALUE_CHARS)).len(),
            MAX_VALUE_CHARS
        );
    }
}
