//! Read-only views of one page of canonical MongoDB Extended JSON.

use std::collections::BTreeSet;

use gpui::{div, prelude::*, px, Context, Div, FontWeight};
use serde_json::Value;

use super::mongo_browser::MongoBrowser;
use crate::theme::Theme;

fn columns(page: &[Value]) -> Vec<&str> {
    let mut fields: BTreeSet<_> = page
        .iter()
        .filter_map(Value::as_object)
        .flat_map(|object| object.keys().map(String::as_str))
        .collect();
    let id = fields.take("_id");
    id.into_iter().chain(fields).collect()
}

fn preview(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return "missing".into();
    };
    if let Some((key, scalar)) = value
        .as_object()
        .filter(|o| o.len() == 1)
        .and_then(|o| o.iter().next())
    {
        match key.as_str() {
            "$oid" | "$numberInt" | "$numberLong" | "$numberDouble" | "$numberDecimal" => {
                if let Some(text) = scalar.as_str() {
                    return text.to_owned();
                }
            }
            "$date" => {
                if let Some(ms) = scalar.get("$numberLong").and_then(Value::as_str) {
                    return format!("{ms} ms");
                }
            }
            _ => {}
        }
    }
    value.to_string()
}

fn pretty(document: &Value) -> String {
    format!("{document:#}")
}

const WIDTH: f32 = 200.0;

fn cell(text: String, theme: Theme) -> Div {
    div()
        .w(px(WIDTH))
        .flex_shrink_0()
        .px_2()
        .py_1()
        .border_r_1()
        .border_color(theme.border_subtle)
        .truncate()
        .child(text)
}

pub(super) fn documents(
    documents: &[Value],
    json: bool,
    selected: usize,
    cx: &mut Context<MongoBrowser>,
) -> impl IntoElement {
    let theme = Theme::default();
    let fields = if json { Vec::new() } else { columns(documents) };
    let width = px(WIDTH * fields.len() as f32);
    let page = div()
        .id(if json { "mongo-json" } else { "mongo-grid" })
        .flex_1()
        .min_w(px(0.0))
        .overflow_scroll()
        .when(!json, |page| {
            page.child(
                div()
                    .flex()
                    .min_w(width)
                    .bg(theme.surface_muted)
                    .font_weight(FontWeight::MEDIUM)
                    .children(fields.iter().map(|name| cell((*name).to_owned(), theme))),
            )
        })
        .children(documents.iter().enumerate().map(|(index, document)| {
            div()
                .id(("mongo-document", index))
                .min_w(width)
                .border_b_1()
                .border_color(theme.border_subtle)
                .font_family("Menlo")
                .cursor_pointer()
                .when(index == selected, |row| row.bg(theme.selection_muted))
                .when(index != selected, |row| {
                    row.hover(move |s| s.bg(theme.hover))
                })
                .on_click(cx.listener(move |browser, _, _, cx| browser.select(index, cx)))
                .when(json, |row| {
                    row.p_2().whitespace_normal().child(pretty(document))
                })
                .when(!json, |row| {
                    row.flex().children(fields.iter().map(|name| {
                        let value = document.get(*name);
                        cell(preview(value), theme)
                            .when(value.is_none(), |cell| cell.text_color(theme.text_muted))
                            .when(value == Some(&Value::Null), |cell| {
                                cell.text_color(theme.code_keyword)
                            })
                    }))
                })
        }));

    div()
        .flex()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .text_size(px(12.0))
        .text_color(theme.text)
        .bg(theme.canvas)
        .child(page)
        .when_some(documents.get(selected), |layout, document| {
            layout.child(
                div()
                    .id("mongo-inspector")
                    .tab_index(0)
                    .w(px(320.0))
                    .max_w(gpui::relative(0.45))
                    .overflow_scroll()
                    .border_l_1()
                    .border_color(theme.border)
                    .focus(move |s| s.border_color(theme.focus_ring))
                    .bg(theme.surface)
                    .p_3()
                    .child(div().font_weight(FontWeight::MEDIUM).child("Document"))
                    .child(
                        div()
                            .mt_2()
                            .font_family("Menlo")
                            .whitespace_normal()
                            .child(pretty(document)),
                    ),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn columns_include_late_fields_but_not_nested_keys() {
        let page = [
            json!({"a": {"nested": true}}),
            json!({"a": null, "b": true, "_id": 1}),
        ];
        assert_eq!(columns(&page), ["_id", "a", "b"]);
        assert_eq!(preview(page[0].get("b")), "missing");
        assert_eq!(preview(page[1].get("a")), "null");
        assert_eq!(preview(Some(&json!("null"))), "\"null\"");
    }

    #[test]
    fn only_grid_compacts_scalar_wrappers() {
        let doc = json!({
            "_id": {"$oid": "507f1f77bcf86cd799439011"},
            "total": {"$numberDecimal": "42.00"},
            "when": {"$date": {"$numberLong": "123"}},
            "nested": {"$numberInt": "1", "other": true}
        });
        assert_eq!(preview(doc.get("_id")), "507f1f77bcf86cd799439011");
        assert_eq!(preview(doc.get("total")), "42.00");
        assert_eq!(preview(doc.get("when")), "123 ms");
        assert_eq!(preview(doc.get("nested")), doc["nested"].to_string());
        assert_eq!(serde_json::from_str::<Value>(&pretty(&doc)).unwrap(), doc);
    }
}
