//! Edits made in a table's grid that haven't reached the server yet.
//!
//! Each one remembers the table, the row's primary key as it was read, the
//! column, and the value before and after, which is everything a later commit
//! needs to write it as `UPDATE … WHERE key = …`. Editing a cell back to the
//! value it was read with drops its edit.

use std::collections::BTreeMap;

use super::model::Cell;
use crate::db::RowSet;
use crate::ui::tabs::TableRef;

/// One changed cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingEdit {
    pub column: String,
    /// The row's primary key, column by column, as it was read.
    pub key: Vec<(String, Option<String>)>,
    /// `None` is SQL NULL.
    pub old: Option<String>,
    pub new: Option<String>,
}

/// The pending edits of one table's grid, by cell.
#[derive(Clone, Debug)]
pub struct Edits {
    table: TableRef,
    cells: BTreeMap<Cell, PendingEdit>,
}

impl Edits {
    /// Edits for `table`, whose rows are `set`. Refused, with the reason the
    /// footer shows, when nothing identifies a row.
    pub fn new(table: TableRef, set: &RowSet) -> Result<Self, &'static str> {
        if !set.columns.iter().any(|column| column.primary_key) {
            return Err(NO_KEY);
        }
        Ok(Self {
            table,
            cells: BTreeMap::new(),
        })
    }

    #[allow(dead_code)] // Read by the commit (S-002).
    pub fn table(&self) -> &TableRef {
        &self.table
    }

    /// Sets `cell` of `set` to `new`. True when what is pending changed.
    pub fn set(&mut self, set: &RowSet, cell: Cell, new: Option<String>) -> bool {
        let Some(old) = set.rows.get(cell.row).and_then(|row| row.get(cell.column)) else {
            return false;
        };
        if *old == new {
            return self.cells.remove(&cell).is_some();
        }
        let key = set
            .columns
            .iter()
            .zip(&set.rows[cell.row])
            .filter(|(column, _)| column.primary_key)
            .map(|(column, value)| (column.name.clone(), value.clone()))
            .collect();
        let edit = PendingEdit {
            column: set.columns[cell.column].name.clone(),
            key,
            old: old.clone(),
            new,
        };
        self.cells.insert(cell, edit.clone()) != Some(edit)
    }

    pub fn get(&self, cell: Cell) -> Option<&PendingEdit> {
        self.cells.get(&cell)
    }

    /// Whether any cell of `row` has an edit.
    pub fn row_changed(&self, row: usize) -> bool {
        self.cells
            .range(
                Cell { row, column: 0 }..=Cell {
                    row,
                    column: usize::MAX,
                },
            )
            .next()
            .is_some()
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    #[allow(dead_code)] // Read by the commit (S-002).
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn clear(&mut self) {
        self.cells.clear();
    }

    #[allow(dead_code)] // Read by the commit (S-002).
    /// Every edit, in row then column order.
    pub fn iter(&self) -> impl Iterator<Item = (Cell, &PendingEdit)> {
        self.cells.iter().map(|(cell, edit)| (*cell, edit))
    }
}

/// Why a table without a primary key can't be edited.
pub const NO_KEY: &str = "Read-only: no primary key identifies its rows";

/// Why query results can't be edited.
pub const QUERY_RESULTS: &str = "Read-only: query results can't be edited";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Column;

    fn column(name: &str, primary_key: bool) -> Column {
        Column {
            name: name.into(),
            type_name: "text".into(),
            sql_type: "text".into(),
            primary_key,
        }
    }

    fn customers() -> RowSet {
        RowSet {
            columns: vec![
                column("id", true),
                column("name", false),
                column("note", false),
            ],
            rows: vec![
                vec![Some("1".into()), Some("Ada".into()), None],
                vec![Some("2".into()), Some("Grace".into()), Some("vip".into())],
            ],
            truncated: false,
        }
    }

    fn edits() -> Edits {
        Edits::new(TableRef::new("public", "customers"), &customers()).unwrap()
    }

    const NAME_2: Cell = Cell { row: 1, column: 1 };

    #[test]
    fn an_edit_records_table_key_column_and_both_values() {
        let set = customers();
        let mut edits = edits();
        assert!(edits.set(&set, NAME_2, Some("Hopper".into())));
        assert_eq!(edits.table(), &TableRef::new("public", "customers"));
        assert_eq!(
            edits.get(NAME_2),
            Some(&PendingEdit {
                column: "name".into(),
                key: vec![("id".into(), Some("2".into()))],
                old: Some("Grace".into()),
                new: Some("Hopper".into()),
            })
        );
        assert!(edits.row_changed(1));
        assert!(!edits.row_changed(0));
        assert_eq!(edits.len(), 1);
    }

    #[test]
    fn a_composite_key_keeps_every_key_column() {
        let mut set = customers();
        set.columns[1].primary_key = true;
        let mut edits = Edits::new(TableRef::new("public", "t"), &set).unwrap();
        edits.set(&set, Cell { row: 0, column: 2 }, Some("x".into()));
        let key = &edits.get(Cell { row: 0, column: 2 }).unwrap().key;
        assert_eq!(
            key,
            &[
                ("id".to_string(), Some("1".to_string())),
                ("name".to_string(), Some("Ada".to_string()))
            ]
        );
    }

    #[test]
    fn editing_back_to_the_read_value_drops_the_edit() {
        let set = customers();
        let mut edits = edits();
        edits.set(&set, NAME_2, Some("Hopper".into()));
        assert!(edits.set(&set, NAME_2, Some("Grace".into())));
        assert!(edits.is_empty());
        assert!(!edits.set(&set, NAME_2, Some("Grace".into())));
    }

    #[test]
    fn the_same_value_twice_changes_nothing() {
        let set = customers();
        let mut edits = edits();
        assert!(edits.set(&set, NAME_2, Some("Hopper".into())));
        assert!(!edits.set(&set, NAME_2, Some("Hopper".into())));
        // The old value stays the one read from the server.
        edits.set(&set, NAME_2, Some("Lovelace".into()));
        assert_eq!(edits.get(NAME_2).unwrap().old.as_deref(), Some("Grace"));
    }

    #[test]
    fn an_empty_string_is_not_null() {
        let set = customers();
        let mut edits = edits();
        assert!(edits.set(&set, Cell { row: 0, column: 2 }, Some(String::new())));
        assert_eq!(edits.get(Cell { row: 0, column: 2 }).unwrap().old, None);
    }

    #[test]
    fn a_table_without_a_primary_key_is_refused() {
        let mut set = customers();
        set.columns[0].primary_key = false;
        assert_eq!(
            Edits::new(TableRef::new("public", "log"), &set).unwrap_err(),
            NO_KEY
        );
    }

    #[test]
    fn cells_outside_the_rows_are_ignored() {
        let set = customers();
        let mut edits = edits();
        assert!(!edits.set(&set, Cell { row: 9, column: 0 }, Some("x".into())));
        assert!(edits.is_empty());
    }
}
