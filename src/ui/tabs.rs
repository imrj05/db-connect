//! Which tables are open in the tab strip, and which one is in front.
//!
//! Plain data with no GPUI types, so the rules (one tab per table, which tab
//! takes over when one closes) are tested without a window.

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

#[derive(Default)]
pub struct OpenTabs {
    tabs: Vec<TableRef>,
    active: Option<usize>,
}

impl OpenTabs {
    pub fn iter(&self) -> impl Iterator<Item = &TableRef> {
        self.tabs.iter()
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn active(&self) -> Option<&TableRef> {
        self.active.map(|index| &self.tabs[index])
    }

    /// Brings `table` to the front, opening a tab at the end only if it has none.
    pub fn open(&mut self, table: TableRef) {
        let index = match self.tabs.iter().position(|tab| *tab == table) {
            Some(index) => index,
            None => {
                self.tabs.push(table);
                self.tabs.len() - 1
            }
        };
        self.active = Some(index);
    }

    /// Brings the tab at `index` to the front; ignored if there is none.
    /// The app brings tabs forward by table (`open`); tests use indexes.
    #[cfg(test)]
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

    pub fn contains(&self, table: &TableRef) -> bool {
        self.tabs.contains(table)
    }

    pub fn clear(&mut self) {
        self.tabs.clear();
        self.active = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(names: &[&str]) -> OpenTabs {
        let mut tabs = OpenTabs::default();
        for name in names {
            tabs.open(TableRef::new("public", *name));
        }
        tabs
    }

    fn names(tabs: &OpenTabs) -> Vec<&str> {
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
}
