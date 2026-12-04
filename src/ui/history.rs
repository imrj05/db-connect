//! Back / forward through the tables you visited, like a browser's history
//! (design.md §3, navigation bar).
//!
//! A visit is a choice you made: opening a table from the sidebar or clicking
//! its tab. Moving back or forward is not a visit, and neither is the tab that
//! comes forward when another closes. Going back to a table whose tab was
//! closed opens it again.

use super::tabs::TableRef;

/// Entries kept; the oldest are dropped past this.
pub const HISTORY_LIMIT: usize = 100;

#[derive(Default)]
pub struct History {
    entries: Vec<TableRef>,
    /// The entry being shown; meaningless while `entries` is empty.
    current: usize,
}

impl History {
    /// Records a visit to `table`. Visiting the table already shown changes
    /// nothing; otherwise any forward entries are dropped, as in a browser.
    pub fn visit(&mut self, table: TableRef) {
        if self.entries.get(self.current) == Some(&table) {
            return;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.current + 1);
        }
        self.entries.push(table);
        if self.entries.len() > HISTORY_LIMIT {
            self.entries.remove(0);
        }
        self.current = self.entries.len() - 1;
    }

    pub fn can_go_back(&self) -> bool {
        !self.entries.is_empty() && self.current > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.current + 1 < self.entries.len()
    }

    /// Steps back and returns the table to show, or `None` at the start.
    pub fn back(&mut self) -> Option<&TableRef> {
        if !self.can_go_back() {
            return None;
        }
        self.current -= 1;
        self.entries.get(self.current)
    }

    /// Steps forward and returns the table to show, or `None` at the end.
    pub fn forward(&mut self) -> Option<&TableRef> {
        if !self.can_go_forward() {
            return None;
        }
        self.current += 1;
        self.entries.get(self.current)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.current = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str) -> TableRef {
        TableRef::new("public", name)
    }

    fn visited(names: &[&str]) -> History {
        let mut history = History::default();
        for name in names {
            history.visit(table(name));
        }
        history
    }

    #[test]
    fn nothing_to_go_back_or_forward_to_at_first() {
        let mut history = History::default();
        assert!(!history.can_go_back());
        assert!(!history.can_go_forward());
        assert_eq!(history.back(), None);
        assert_eq!(history.forward(), None);

        history.visit(table("a"));
        assert!(!history.can_go_back());
    }

    #[test]
    fn back_and_forward_walk_the_visits() {
        let mut history = visited(&["a", "b", "c"]);

        assert_eq!(history.back(), Some(&table("b")));
        assert_eq!(history.back(), Some(&table("a")));
        assert_eq!(history.back(), None);
        assert_eq!(history.forward(), Some(&table("b")));
        assert_eq!(history.forward(), Some(&table("c")));
        assert_eq!(history.forward(), None);
    }

    #[test]
    fn a_new_visit_drops_the_forward_entries() {
        let mut history = visited(&["a", "b", "c"]);
        history.back();
        history.back();
        history.visit(table("d"));

        assert!(!history.can_go_forward());
        assert_eq!(history.back(), Some(&table("a")));
    }

    #[test]
    fn revisiting_the_current_table_changes_nothing() {
        let mut history = visited(&["a", "b"]);
        history.visit(table("b"));
        history.back();
        // Clicking the tab that back just showed keeps the way forward.
        history.visit(table("a"));

        assert!(history.can_go_forward());
        assert_eq!(history.forward(), Some(&table("b")));
    }

    #[test]
    fn the_same_table_can_appear_twice_when_visited_twice() {
        let mut history = visited(&["a", "b", "a"]);
        assert_eq!(history.back(), Some(&table("b")));
        assert_eq!(history.back(), Some(&table("a")));
    }

    #[test]
    fn the_oldest_entries_are_dropped_past_the_limit() {
        let mut history = History::default();
        for index in 0..HISTORY_LIMIT + 5 {
            history.visit(table(&index.to_string()));
        }

        let mut steps = 0;
        let mut first = None;
        while let Some(entry) = history.back() {
            first = Some(entry.name.clone());
            steps += 1;
        }
        assert_eq!(steps, HISTORY_LIMIT - 1);
        assert_eq!(first.as_deref(), Some("5"));
    }

    #[test]
    fn clear_forgets_everything() {
        let mut history = visited(&["a", "b"]);
        history.clear();
        assert!(!history.can_go_back());
        assert!(!history.can_go_forward());
        history.visit(table("c"));
        assert!(!history.can_go_back());
    }
}
