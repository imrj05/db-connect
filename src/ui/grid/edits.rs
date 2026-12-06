//! Edits made in a table's grid that haven't reached the server yet.
//!
//! Each one remembers the table, the row's primary key as it was read, the
//! column, and the value before and after, which is everything a later commit
//! needs to write it as `UPDATE … WHERE key = …`. Editing a cell back to the
//! value it was read with drops its edit.
//!
//! Rows read can be marked for deletion: each keeps its key as read, and its
//! cell edits are dropped. Rows can also be added. They come after the rows read, and each of their
//! cells is either filled in or untouched; an untouched cell is left out of
//! the `INSERT`, so the server fills it from the column's default.
//!
//! A cell can also be set to NULL or to its column's default ([`Entry`]); a
//! commit writes those as the keywords `null` and `default`, never as text.

use std::collections::BTreeMap;

use super::model::Cell;
use crate::db::{CellValue, Column, RowInsert, RowSet, RowUpdate, TableChanges};
use crate::ui::tabs::TableRef;

/// What a cell is set to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Text(String),
    Null,
    /// The column's default, which the server fills in.
    Default,
}

impl Entry {
    /// A value as read: `None` is NULL.
    pub fn from_value(value: Option<String>) -> Self {
        value.map_or(Self::Null, Self::Text)
    }

    /// The text, if there is any: NULL and DEFAULT have none.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Null | Self::Default => None,
        }
    }

    /// Whether this is what was read (`None` is NULL). DEFAULT never is: the
    /// server decides what it becomes.
    fn is_read(&self, read: &Option<String>) -> bool {
        match self {
            Self::Text(text) => read.as_deref() == Some(text.as_str()),
            Self::Null => read.is_none(),
            Self::Default => false,
        }
    }
}

/// One changed cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingEdit {
    pub column: String,
    /// The row's primary key, column by column, as it was read.
    pub key: Vec<(String, Option<String>)>,
    /// `None` is SQL NULL.
    pub old: Option<String>,
    pub new: Entry,
}

/// The pending edits of one table's grid, by cell.
#[derive(Clone, Debug)]
pub struct Edits {
    table: TableRef,
    cells: BTreeMap<Cell, PendingEdit>,
    /// How many rows were read; added rows are numbered after them.
    read_rows: usize,
    columns: usize,
    /// Added rows, one entry per column, each [`Entry::Default`] until set.
    added: Vec<Vec<Entry>>,
    /// Rows read that a commit deletes, with their keys as read.
    deleted: BTreeMap<usize, Vec<(String, Option<String>)>>,
}

/// What [`Edits::delete_rows`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Deletion {
    /// Marked for deletion; added rows among them were removed outright.
    Marked,
    /// They were all marked already, and now aren't.
    Restored,
    Nothing,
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
            read_rows: set.rows.len(),
            columns: set.columns.len(),
            added: Vec::new(),
            deleted: BTreeMap::new(),
        })
    }

    pub fn table(&self) -> &TableRef {
        &self.table
    }

    /// Adds an empty row after the others and returns its index.
    pub fn add_row(&mut self) -> usize {
        self.added.push(vec![Entry::Default; self.columns]);
        self.read_rows + self.added.len() - 1
    }

    /// Whether `row` is an added row rather than one read.
    pub fn is_added(&self, row: usize) -> bool {
        row >= self.read_rows
    }

    /// How many rows were added.
    pub fn added_rows(&self) -> usize {
        self.added.len()
    }

    /// An added row's cell; `None` for a cell of a row that was read.
    pub fn added_value(&self, cell: Cell) -> Option<&Entry> {
        let row = self.added.get(cell.row.checked_sub(self.read_rows)?)?;
        row.get(cell.column)
    }

    /// Whether `row` will be deleted by a commit.
    pub fn is_deleted(&self, row: usize) -> bool {
        self.deleted.contains_key(&row)
    }

    /// Delete: marks `rows` of `set` for deletion, dropping their edits, and
    /// removes added rows among them outright (later added rows move up). If
    /// every row read among them is marked already, unmarks them instead.
    pub fn delete_rows(&mut self, set: &RowSet, rows: &[usize]) -> Deletion {
        let read: Vec<usize> = rows
            .iter()
            .copied()
            .filter(|&row| row < self.read_rows && row < set.rows.len())
            .collect();
        let added: Vec<usize> = rows
            .iter()
            .filter_map(|&row| row.checked_sub(self.read_rows))
            .filter(|&index| index < self.added.len())
            .collect();
        if added.is_empty() && !read.is_empty() && read.iter().all(|row| self.is_deleted(*row)) {
            for row in read {
                self.deleted.remove(&row);
            }
            return Deletion::Restored;
        }
        if read.is_empty() && added.is_empty() {
            return Deletion::Nothing;
        }
        for row in read {
            self.cells.retain(|cell, _| cell.row != row);
            let key = set
                .columns
                .iter()
                .zip(&set.rows[row])
                .filter(|(column, _)| column.primary_key)
                .map(|(column, value)| (column.name.clone(), value.clone()))
                .collect();
            self.deleted.insert(row, key);
        }
        let mut added = added;
        added.sort_unstable();
        for index in added.into_iter().rev() {
            self.added.remove(index);
        }
        Deletion::Marked
    }

    /// Sets `cell` of `set` to `new`. True when what is pending changed. Set
    /// back to the value read, a cell's edit is dropped. A row marked for
    /// deletion can't be edited.
    pub fn set(&mut self, set: &RowSet, cell: Cell, new: Entry) -> bool {
        if self.is_deleted(cell.row) {
            return false;
        }
        if self.is_added(cell.row) {
            let Some(slot) = self
                .added
                .get_mut(cell.row - self.read_rows)
                .and_then(|row| row.get_mut(cell.column))
            else {
                return false;
            };
            return std::mem::replace(slot, new.clone()) != new;
        }
        let Some(old) = set.rows.get(cell.row).and_then(|row| row.get(cell.column)) else {
            return false;
        };
        if new.is_read(old) {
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

    /// Whether any cell of `row` has an edit, or the row was added.
    pub fn row_changed(&self, row: usize) -> bool {
        self.is_added(row)
            || self
                .cells
                .range(
                    Cell { row, column: 0 }..=Cell {
                        row,
                        column: usize::MAX,
                    },
                )
                .next()
                .is_some()
    }

    /// How many changes are pending: each edited cell, each added row, and
    /// each row to delete.
    pub fn len(&self) -> usize {
        self.cells.len() + self.added.len() + self.deleted.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.added.is_empty() && self.deleted.is_empty()
    }

    pub fn clear(&mut self) {
        self.cells.clear();
        self.added.clear();
        self.deleted.clear();
    }

    /// Everything a commit writes, typed by `columns` (the columns of the
    /// rows the edits were made on).
    pub fn changes(&self, columns: &[Column]) -> TableChanges {
        let typed = |name: &str, value: &Option<String>| CellValue {
            column: name.to_string(),
            sql_type: columns
                .iter()
                .find(|column| column.name == name)
                .map_or_else(|| "text".to_string(), |column| column.sql_type.clone()),
            value: value.clone(),
        };
        TableChanges {
            updates: self.updates(columns),
            deletes: self
                .deleted
                .values()
                .map(|key| key.iter().map(|(name, value)| typed(name, value)).collect())
                .collect(),
            inserts: self
                .added
                .iter()
                .map(|row| RowInsert {
                    values: columns
                        .iter()
                        .zip(row)
                        // DEFAULT is left out; NULL is written as `null`.
                        .filter(|(_, entry)| **entry != Entry::Default)
                        .map(|(column, entry)| CellValue {
                            column: column.name.clone(),
                            sql_type: column.sql_type.clone(),
                            value: entry.text().map(str::to_string),
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    /// One update per changed row, in row order, typed by `columns` (the
    /// columns of the rows the edits were made on).
    fn updates(&self, columns: &[Column]) -> Vec<RowUpdate> {
        let typed = |name: &str, value: &Option<String>| CellValue {
            column: name.to_string(),
            sql_type: columns
                .iter()
                .find(|column| column.name == name)
                .map_or_else(|| "text".to_string(), |column| column.sql_type.clone()),
            value: value.clone(),
        };
        let mut updates: Vec<(usize, RowUpdate)> = Vec::new();
        for (cell, edit) in &self.cells {
            if !matches!(updates.last(), Some((row, _)) if *row == cell.row) {
                updates.push((
                    cell.row,
                    RowUpdate {
                        key: edit
                            .key
                            .iter()
                            .map(|(name, value)| typed(name, value))
                            .collect(),
                        ..RowUpdate::default()
                    },
                ));
            }
            let (_, update) = updates.last_mut().expect("pushed above");
            match &edit.new {
                Entry::Default => update.defaults.push(edit.column.clone()),
                entry => update
                    .set
                    .push(typed(&edit.column, &entry.text().map(str::to_string))),
            }
        }
        updates.into_iter().map(|(_, update)| update).collect()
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
        assert!(edits.set(&set, NAME_2, Entry::Text("Hopper".into())));
        assert_eq!(edits.table(), &TableRef::new("public", "customers"));
        assert_eq!(
            edits.get(NAME_2),
            Some(&PendingEdit {
                column: "name".into(),
                key: vec![("id".into(), Some("2".into()))],
                old: Some("Grace".into()),
                new: Entry::Text("Hopper".into()),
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
        edits.set(&set, Cell { row: 0, column: 2 }, Entry::Text("x".into()));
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
        edits.set(&set, NAME_2, Entry::Text("Hopper".into()));
        assert!(edits.set(&set, NAME_2, Entry::Text("Grace".into())));
        assert!(edits.is_empty());
        assert!(!edits.set(&set, NAME_2, Entry::Text("Grace".into())));
    }

    #[test]
    fn the_same_value_twice_changes_nothing() {
        let set = customers();
        let mut edits = edits();
        assert!(edits.set(&set, NAME_2, Entry::Text("Hopper".into())));
        assert!(!edits.set(&set, NAME_2, Entry::Text("Hopper".into())));
        // The old value stays the one read from the server.
        edits.set(&set, NAME_2, Entry::Text("Lovelace".into()));
        assert_eq!(edits.get(NAME_2).unwrap().old.as_deref(), Some("Grace"));
    }

    #[test]
    fn an_empty_string_is_not_null() {
        let set = customers();
        let mut edits = edits();
        assert!(edits.set(&set, Cell { row: 0, column: 2 }, Entry::Text(String::new())));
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
    fn edits_become_one_typed_update_per_row() {
        let mut set = customers();
        set.columns[0].sql_type = "integer".into();
        let mut edits = edits();
        edits.set(&set, Cell { row: 1, column: 2 }, Entry::Null);
        edits.set(&set, NAME_2, Entry::Text("Hopper".into()));
        edits.set(
            &set,
            Cell { row: 0, column: 1 },
            Entry::Text("Lovelace".into()),
        );
        let value = |column: &str, sql_type: &str, value: Option<&str>| CellValue {
            column: column.into(),
            sql_type: sql_type.into(),
            value: value.map(str::to_string),
        };
        assert_eq!(
            edits.changes(&set.columns).updates,
            [
                RowUpdate {
                    key: vec![value("id", "integer", Some("1"))],
                    set: vec![value("name", "text", Some("Lovelace"))],
                    defaults: vec![],
                },
                RowUpdate {
                    key: vec![value("id", "integer", Some("2"))],
                    // Columns in grid order, whatever order they were edited in.
                    set: vec![
                        value("name", "text", Some("Hopper")),
                        value("note", "text", None)
                    ],
                    defaults: vec![],
                },
            ]
        );
    }

    #[test]
    fn an_added_row_inserts_only_its_filled_cells() {
        let mut set = customers();
        set.columns[0].sql_type = "integer".into();
        let mut edits = edits();
        let row = edits.add_row();
        assert_eq!(row, 2, "after the two rows read");
        assert!(edits.is_added(row) && !edits.is_added(1));
        assert!(edits.row_changed(row));
        assert_eq!(edits.len(), 1, "an empty new row is one change");
        assert_eq!(
            edits.added_value(Cell { row, column: 1 }),
            Some(&Entry::Default)
        );
        assert_eq!(edits.added_value(Cell { row: 0, column: 1 }), None);

        assert!(edits.set(&set, Cell { row, column: 1 }, Entry::Text("Edsger".into())));
        assert!(!edits.set(&set, Cell { row, column: 1 }, Entry::Text("Edsger".into())));
        assert_eq!(edits.len(), 1, "filling it in is still one change");
        let changes = edits.changes(&set.columns);
        assert!(changes.updates.is_empty());
        assert_eq!(
            changes.inserts,
            [RowInsert {
                values: vec![CellValue {
                    column: "name".into(),
                    sql_type: "text".into(),
                    value: Some("Edsger".into()),
                }]
            }]
        );

        // Back to the default: left out again.
        assert!(edits.set(&set, Cell { row, column: 1 }, Entry::Default));
        assert!(edits.changes(&set.columns).inserts[0].values.is_empty());
        edits.clear();
        assert!(edits.is_empty());
        assert_eq!(edits.add_row(), 2, "numbering starts again after a clear");
    }

    #[test]
    fn deleting_marks_rows_drops_their_edits_and_toggles_back() {
        let mut set = customers();
        set.columns[0].sql_type = "integer".into();
        let mut edits = edits();
        edits.set(&set, NAME_2, Entry::Text("Hopper".into()));
        assert_eq!(edits.delete_rows(&set, &[1]), Deletion::Marked);
        assert!(edits.is_deleted(1));
        assert!(edits.get(NAME_2).is_none(), "the row's edit is dropped");
        assert_eq!(edits.len(), 1);
        assert!(
            !edits.set(&set, NAME_2, Entry::Text("x".into())),
            "a deleted row can't be edited"
        );
        let changes = edits.changes(&set.columns);
        assert!(changes.updates.is_empty());
        assert_eq!(
            changes.deletes,
            [vec![CellValue {
                column: "id".into(),
                sql_type: "integer".into(),
                value: Some("2".into()),
            }]]
        );

        // Both rows: one is not marked yet, so both get marked.
        assert_eq!(edits.delete_rows(&set, &[0, 1]), Deletion::Marked);
        assert_eq!(edits.len(), 2);
        // Again: all are marked, so Delete restores them.
        assert_eq!(edits.delete_rows(&set, &[0, 1]), Deletion::Restored);
        assert!(edits.is_empty());
    }

    #[test]
    fn deleting_an_added_row_removes_it() {
        let set = customers();
        let mut edits = edits();
        let first = edits.add_row();
        let second = edits.add_row();
        edits.set(
            &set,
            Cell {
                row: second,
                column: 1,
            },
            Entry::Text("kept".into()),
        );
        assert_eq!(edits.delete_rows(&set, &[first]), Deletion::Marked);
        assert_eq!(edits.added_rows(), 1);
        // The second added row moved up into the first's place.
        assert_eq!(
            edits.added_value(Cell {
                row: first,
                column: 1
            }),
            Some(&Entry::Text("kept".into()))
        );
        assert!(edits.changes(&set.columns).deletes.is_empty());
        assert_eq!(edits.delete_rows(&set, &[]), Deletion::Nothing);
    }

    #[test]
    fn cells_outside_the_rows_are_ignored() {
        let set = customers();
        let mut edits = edits();
        assert!(!edits.set(&set, Cell { row: 9, column: 0 }, Entry::Text("x".into())));
        assert!(edits.is_empty());
    }

    #[test]
    fn null_and_default_are_entries_of_their_own() {
        let mut set = customers();
        set.columns[0].sql_type = "integer".into();
        let mut edits = edits();
        let note_1 = Cell { row: 0, column: 2 };
        // The note read is NULL already: setting NULL changes nothing.
        assert!(!edits.set(&set, note_1, Entry::Null));
        // DEFAULT always does: the server decides what it becomes.
        assert!(edits.set(&set, note_1, Entry::Default));
        assert!(edits.set(&set, NAME_2, Entry::Null));
        assert!(!edits.set(&set, NAME_2, Entry::Null));
        // The text "NULL" is a value, not NULL.
        assert!(edits.set(&set, Cell { row: 1, column: 2 }, Entry::Text("NULL".into())));
        let updates = edits.changes(&set.columns).updates;
        assert_eq!(updates[0].defaults, ["note"]);
        assert!(updates[0].set.is_empty());
        assert_eq!(updates[1].set[0].value, None, "name is NULL");
        assert_eq!(updates[1].set[1].value.as_deref(), Some("NULL"));
        // Back to the value read: the edit goes.
        assert!(edits.set(&set, NAME_2, Entry::Text("Grace".into())));
        assert!(edits.get(NAME_2).is_none());
    }

    #[test]
    fn an_added_row_writes_null_and_leaves_out_default() {
        let set = customers();
        let mut edits = edits();
        let row = edits.add_row();
        edits.set(&set, Cell { row, column: 1 }, Entry::Text("Edsger".into()));
        edits.set(&set, Cell { row, column: 2 }, Entry::Null);
        let values = &edits.changes(&set.columns).inserts[0].values;
        assert_eq!(
            values
                .iter()
                .map(|cell| (cell.column.as_str(), cell.value.as_deref()))
                .collect::<Vec<_>>(),
            [("name", Some("Edsger")), ("note", None)],
            "id is left to its default; note is written as NULL"
        );
    }
}
