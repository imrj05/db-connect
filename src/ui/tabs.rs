//! What is open in the tab strip (tables and SQL queries), and which tab is
//! in front.
//!
//! Plain data with no GPUI types, so the rules (one tab per table, which tab
//! takes over when one closes, the preview tab) are tested without a window.
//!
//! At most one tab is a preview: a table opened with a single click shows in
//! it, and the next single click replaces it rather than adding a tab. Keeping
//! it (a double-click, or an edit) makes it an ordinary tab.

/// A table open in a tab.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TableRef {
    pub schema: String,
    pub name: String,
}

impl TableRef {
    pub fn new(schema: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            schema: schema.into(),
            name: name.into(),
        }
    }

    /// `schema.table`, as the breadcrumb and environment bar show it.
    pub fn qualified(&self) -> String {
        format!("{}.{}", self.schema, self.name)
    }
}

/// What a tab shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Table(TableRef),
    /// A SQL query, by its number ("Query 2").
    Query(usize),
}

impl Tab {
    pub fn as_table(&self) -> Option<&TableRef> {
        match self {
            Self::Table(table) => Some(table),
            Self::Query(_) => None,
        }
    }

    /// The tab's label.
    pub fn label(&self) -> String {
        match self {
            Self::Table(table) => table.name.clone(),
            Self::Query(number) => format!("Query {number}"),
        }
    }

    /// A name unique among tabs, for element ids and tooltips.
    pub fn key(&self) -> String {
        match self {
            Self::Table(table) => table.qualified(),
            Self::Query(number) => format!("query-{number}"),
        }
    }
}

pub struct OpenTabs<T = Tab> {
    tabs: Vec<T>,
    active: Option<usize>,
    /// The preview tab, by index.
    preview: Option<usize>,
}

impl<T> Default for OpenTabs<T> {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            preview: None,
        }
    }
}

impl<T: PartialEq> OpenTabs<T> {
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.tabs.iter()
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn active(&self) -> Option<&T> {
        self.active.map(|index| &self.tabs[index])
    }

    /// Brings `table` to the front, opening a tab at the end only if it has none.
    pub fn open(&mut self, table: T) {
        let index = match self.tabs.iter().position(|tab| *tab == table) {
            Some(index) => index,
            None => {
                self.tabs.push(table);
                self.tabs.len() - 1
            }
        };
        self.active = Some(index);
    }

    /// A single click: brings `tab` to the front if it is open; otherwise
    /// shows it in the preview tab, in place of what was previewed, or in a
    /// new preview tab at the end. Returns the tab it replaced.
    pub fn preview(&mut self, tab: T) -> Option<T> {
        if let Some(index) = self.tabs.iter().position(|open| *open == tab) {
            self.active = Some(index);
            return None;
        }
        match self.preview {
            Some(index) => {
                self.active = Some(index);
                Some(std::mem::replace(&mut self.tabs[index], tab))
            }
            None => {
                self.tabs.push(tab);
                let index = self.tabs.len() - 1;
                self.preview = Some(index);
                self.active = Some(index);
                None
            }
        }
    }

    /// Whether the tab at `index` is the preview tab.
    pub fn is_preview(&self, index: usize) -> bool {
        self.preview == Some(index)
    }

    /// The preview tab, if there is one.
    pub fn previewed(&self) -> Option<&T> {
        self.preview.map(|index| &self.tabs[index])
    }

    /// Makes `tab` an ordinary tab if it is the preview; the next single
    /// click opens another preview instead of replacing it.
    pub fn keep(&mut self, tab: &T) {
        if self.previewed() == Some(tab) {
            self.preview = None;
        }
    }

    /// Brings the tab at `index` to the front; ignored if there is none.
    pub fn activate(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = Some(index);
        }
    }

    /// Closes the tab at `index`. Closing the front tab brings forward the one
    /// to its right, or to its left when it was the last, as browsers do.
    pub fn close(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        self.preview = match self.preview {
            Some(preview) if preview == index => None,
            Some(preview) if preview > index => Some(preview - 1),
            other => other,
        };

        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(active) if active > index => Some(active - 1),
            Some(active) if active == index => Some(index.min(self.tabs.len() - 1)),
            other => other,
        };
    }

    pub fn close_active(&mut self) {
        if let Some(index) = self.active {
            self.close(index);
        }
    }

    pub fn contains(&self, table: &T) -> bool {
        self.tabs.contains(table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(names: &[&str]) -> OpenTabs<TableRef> {
        let mut tabs = OpenTabs::<TableRef>::default();
        for name in names {
            tabs.open(TableRef::new("public", *name));
        }
        tabs
    }

    fn names(tabs: &OpenTabs<TableRef>) -> Vec<&str> {
        tabs.iter().map(|tab| tab.name.as_str()).collect()
    }

    #[test]
    fn opening_a_table_twice_reuses_its_tab() {
        let mut tabs = tabs(&["users", "orders"]);
        tabs.open(TableRef::new("public", "users"));

        assert_eq!(names(&tabs), ["users", "orders"]);
        assert_eq!(tabs.active_index(), Some(0));
    }

    #[test]
    fn the_same_name_in_another_schema_is_another_tab() {
        let mut tabs = tabs(&["users"]);
        tabs.open(TableRef::new("audit", "users"));

        assert_eq!(names(&tabs), ["users", "users"]);
        assert_eq!(tabs.active().unwrap().qualified(), "audit.users");
    }

    #[test]
    fn closing_the_front_tab_brings_its_right_neighbour_forward() {
        let mut tabs = tabs(&["a", "b", "c"]);
        tabs.activate(1);
        tabs.close_active();

        assert_eq!(names(&tabs), ["a", "c"]);
        assert_eq!(tabs.active().unwrap().name, "c");
    }

    #[test]
    fn closing_the_last_front_tab_falls_back_to_the_left() {
        let mut tabs = tabs(&["a", "b", "c"]);
        tabs.close_active();

        assert_eq!(tabs.active().unwrap().name, "b");
    }

    #[test]
    fn closing_a_tab_left_of_the_front_one_keeps_the_front_one() {
        let mut tabs = tabs(&["a", "b", "c"]);
        tabs.close(0);

        assert_eq!(tabs.active().unwrap().name, "c");
        assert_eq!(tabs.active_index(), Some(1));
    }

    #[test]
    fn closing_a_tab_right_of_the_front_one_keeps_the_front_one() {
        let mut tabs = tabs(&["a", "b", "c"]);
        tabs.activate(0);
        tabs.close(2);

        assert_eq!(tabs.active().unwrap().name, "a");
    }

    #[test]
    fn closing_the_only_tab_leaves_nothing_in_front() {
        let mut tabs = tabs(&["a"]);
        tabs.close_active();

        assert!(tabs.active().is_none());
        assert_eq!(tabs.iter().count(), 0);
    }

    #[test]
    fn out_of_range_indexes_are_ignored() {
        let mut tabs = tabs(&["a"]);
        tabs.activate(5);
        tabs.close(5);

        assert_eq!(names(&tabs), ["a"]);
        assert_eq!(tabs.active_index(), Some(0));
    }

    #[test]
    fn single_clicks_replace_the_preview_tab() {
        let mut tabs = tabs(&["users"]);
        assert_eq!(tabs.preview(TableRef::new("public", "orders")), None);
        assert_eq!(names(&tabs), ["users", "orders"]);
        assert!(tabs.is_preview(1) && !tabs.is_preview(0));

        // The next single click replaces it, in place, and says what went.
        let replaced = tabs.preview(TableRef::new("public", "items"));
        assert_eq!(replaced.map(|tab| tab.name), Some("orders".to_string()));
        assert_eq!(names(&tabs), ["users", "items"]);
        assert_eq!(tabs.active().unwrap().name, "items");

        // A table that has a tab is brought forward, not previewed.
        assert_eq!(tabs.preview(TableRef::new("public", "users")), None);
        assert_eq!(names(&tabs), ["users", "items"]);
        assert_eq!(tabs.active_index(), Some(0));
        assert!(tabs.is_preview(1));
    }

    #[test]
    fn a_kept_preview_stays_and_the_next_click_previews_anew() {
        let mut tabs = tabs(&["users"]);
        tabs.preview(TableRef::new("public", "orders"));
        // Keeping another table changes nothing.
        tabs.keep(&TableRef::new("public", "users"));
        assert!(tabs.is_preview(1));
        // A double-click or an edit keeps it.
        tabs.keep(&TableRef::new("public", "orders"));
        assert!(!tabs.is_preview(1));
        assert_eq!(tabs.preview(TableRef::new("public", "items")), None);
        assert_eq!(names(&tabs), ["users", "orders", "items"]);
        assert!(tabs.is_preview(2));
        // Opening the previewed table again doesn't keep it.
        tabs.open(TableRef::new("public", "items"));
        assert!(tabs.is_preview(2));
    }

    #[test]
    fn closing_tabs_moves_or_ends_the_preview() {
        let mut tabs = tabs(&["a", "b"]);
        tabs.preview(TableRef::new("public", "c"));
        tabs.close(0);
        assert!(tabs.is_preview(1), "the preview moved left with its tab");
        tabs.close(1);
        assert_eq!(tabs.previewed(), None);
        tabs.preview(TableRef::new("public", "d"));
        assert_eq!(names(&tabs), ["b", "d"]);
    }
}

#[cfg(test)]
mod tab_tests {
    use super::*;

    #[test]
    fn tables_and_queries_have_distinct_keys_and_labels() {
        let table = Tab::Table(TableRef::new("public", "users"));
        let query = Tab::Query(2);
        assert_eq!(table.label(), "users");
        assert_eq!(table.key(), "public.users");
        assert_eq!(query.label(), "Query 2");
        assert_eq!(query.key(), "query-2");
        assert!(query.as_table().is_none());
    }

    #[test]
    fn a_query_tab_sits_beside_table_tabs() {
        let mut tabs = OpenTabs::default();
        tabs.open(Tab::Table(TableRef::new("public", "users")));
        tabs.open(Tab::Query(1));
        tabs.open(Tab::Table(TableRef::new("public", "users")));

        assert_eq!(tabs.iter().count(), 2);
        assert_eq!(tabs.active_index(), Some(0));
    }
}
