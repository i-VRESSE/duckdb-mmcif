//! The rows of a data block, with the changes that are made to them.

mod patch;

use std::ops::Range;
use std::sync::Arc;

use crate::index::Category;
use crate::{Error, Index};

/// A data block that can be changed.
///
/// It keeps the original text and the changes apart. A copy is cheap compared
/// with the text, because only changed values are stored.
#[derive(Debug, Clone)]
pub struct Document {
    index: Arc<Index>,
    /// One for each category of the index, in the same order.
    tables: Vec<TableData>,
}

/// The rows of one category.
#[derive(Debug, Clone)]
struct TableData {
    rows: Vec<Row>,
    /// Where the deleted rows of the file are.
    deleted: Vec<Range<usize>>,
    changed: bool,
}

#[derive(Debug, Clone)]
enum Row {
    /// A row of the file.
    Source {
        /// See [`Category::row_ranges`].
        range: Range<usize>,
        /// New values by column. A list, because most rows have none or one.
        changes: Vec<(usize, Vec<u8>)>,
    },
    /// A new row, with one value for each column.
    New(Vec<Vec<u8>>),
}

impl Document {
    /// Starts with the rows of `index`.
    pub fn new(index: Arc<Index>) -> Self {
        let source_row = |range| Row::Source {
            range,
            changes: Vec::new(),
        };
        let tables = index
            .categories()
            .map(|category| TableData {
                rows: category.row_ranges().into_iter().map(source_row).collect(),
                deleted: Vec::new(),
                changed: false,
            })
            .collect();
        Self { index, tables }
    }

    /// The original file.
    pub fn index(&self) -> &Arc<Index> {
        &self.index
    }

    /// The tables, in the order of the file.
    pub fn tables(&self) -> impl ExactSizeIterator<Item = Table<'_>> {
        (0..self.tables.len()).map(|position| self.table_at(position))
    }

    /// The first table with this name. Upper and lower case are the same.
    pub fn table(&self, name: impl AsRef<[u8]>) -> Option<Table<'_>> {
        let position = self.index.category_position(name.as_ref())?;
        Some(self.table_at(position))
    }

    fn table_at(&self, position: usize) -> Table<'_> {
        Table {
            source: self.index.category_at(position),
            data: &self.tables[position],
        }
    }

    /// The first table with this name, to change it.
    pub fn table_mut(&mut self, name: impl AsRef<[u8]>) -> Option<TableMut<'_>> {
        let position = self.index.category_position(name.as_ref())?;
        Some(TableMut {
            source: self.index.category_at(position),
            data: &mut self.tables[position],
        })
    }

    /// Whether a table was changed since the start, or since
    /// [`Document::mark_saved`].
    pub fn is_changed(&self) -> bool {
        self.tables.iter().any(|table| table.changed)
    }

    /// Call this after you save the document. The changes stay in the document.
    pub fn mark_saved(&mut self) {
        for table in &mut self.tables {
            table.changed = false;
        }
    }
}

/// One table of a [`Document`], with its changes.
#[derive(Debug, Clone, Copy)]
pub struct Table<'a> {
    source: Category<'a>,
    data: &'a TableData,
}

impl<'a> Table<'a> {
    /// The name, without the `_` at the start.
    pub fn name(&self) -> &'a [u8] {
        self.source.name()
    }

    /// The item names, in the order of the file.
    pub fn columns(&self) -> impl ExactSizeIterator<Item = &'a [u8]> + use<'a> {
        self.source.columns()
    }

    /// The number of rows.
    pub fn row_count(&self) -> usize {
        self.data.rows.len()
    }

    /// The values of a row, one for each column. `None` is null.
    ///
    /// # Panics
    ///
    /// Panics if there is no such row. The first row is 0.
    pub fn row(&self, row: usize) -> Vec<Option<&'a [u8]>> {
        fn new_value(value: &[u8]) -> Option<&[u8]> {
            (!matches!(value, b"" | b"." | b"?")).then_some(value)
        }
        match &self.data.rows[row] {
            Row::Source { range, changes } => {
                let mut values: Vec<_> = self
                    .source
                    .row(range.clone())
                    .into_iter()
                    .map(|cell| cell.filter(|t| !t.is_null()).map(|t| t.value()))
                    .collect();
                for (column, value) in changes {
                    values[*column] = new_value(value);
                }
                values
            }
            Row::New(values) => values.iter().map(|value| new_value(value)).collect(),
        }
    }
}

/// One table of a [`Document`], to change it.
///
/// A value can have any bytes. An empty value, `.` and `?` mean null. The first
/// row and the first column are 0.
#[derive(Debug)]
pub struct TableMut<'a> {
    source: Category<'a>,
    data: &'a mut TableData,
}

impl TableMut<'_> {
    /// Changes one value.
    ///
    /// # Errors
    ///
    /// Returns an error if no file can hold the value, or if this file has no
    /// place for it. The table does not change then.
    ///
    /// # Panics
    ///
    /// Panics if there is no such row or column.
    pub fn update(
        &mut self,
        row: usize,
        column: usize,
        value: impl Into<Vec<u8>>,
    ) -> Result<(), Error> {
        assert!(column < self.source.columns().len(), "no column {column}");
        let value = value.into();
        self.check(column, &value)?;
        match &mut self.data.rows[row] {
            Row::Source { range, changes } => {
                if !self.source.has_cell(range.clone(), column) {
                    return Err(Error::NoPosition(self.item_name(column)));
                }
                match changes.iter_mut().find(|(changed, _)| *changed == column) {
                    Some((_, old)) => *old = value,
                    None => changes.push((column, value)),
                }
            }
            Row::New(values) => values[column] = value,
        }
        self.data.changed = true;
        Ok(())
    }

    /// Adds a row at the end.
    ///
    /// # Errors
    ///
    /// Returns an error if no file can hold one of the values. The table does
    /// not change then.
    ///
    /// # Panics
    ///
    /// Panics if there is not exactly one value for each column.
    pub fn insert(&mut self, values: Vec<Vec<u8>>) -> Result<(), Error> {
        let columns = self.source.columns().len();
        assert_eq!(values.len(), columns, "one value for each column");
        for (column, value) in values.iter().enumerate() {
            self.check(column, value)?;
        }
        self.data.rows.push(Row::New(values));
        self.data.changed = true;
        Ok(())
    }

    /// Deletes rows. The numbers are those from before the call, in any order.
    ///
    /// # Panics
    ///
    /// Panics if there is no such row.
    pub fn delete(&mut self, rows: impl IntoIterator<Item = usize>) {
        let mut delete = vec![false; self.data.rows.len()];
        for row in rows {
            delete[row] = true;
        }
        let mut delete = delete.into_iter();
        let TableData { rows, deleted, .. } = &mut *self.data;
        let before = rows.len();
        rows.retain(|row| {
            let keep = delete.next() == Some(false);
            if let (false, Row::Source { range, .. }) = (keep, row) {
                deleted.push(range.clone());
            }
            keep
        });
        self.data.changed |= self.data.rows.len() < before;
    }

    fn check(&self, column: usize, value: &[u8]) -> Result<(), Error> {
        if patch::can_write(value) {
            Ok(())
        } else {
            Err(Error::InvalidValue(self.item_name(column)))
        }
    }

    /// "category.item", for error messages.
    fn item_name(&self, column: usize) -> String {
        let item = self.source.columns().nth(column).unwrap_or_default();
        let name = [self.source.name(), b".", item].concat();
        String::from_utf8_lossy(&name).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn document(text: &str) -> Document {
        Document::new(Arc::new(Index::new(text.into()).unwrap()))
    }

    /// All rows of a table. Null is `None`.
    pub(super) fn rows<'a>(document: &'a Document, table: &str) -> Vec<Vec<Option<&'a str>>> {
        let table = document.table(table).unwrap();
        (0..table.row_count())
            .map(|row| {
                let values = table.row(row).into_iter();
                values
                    .map(|value| value.map(|v| std::str::from_utf8(v).unwrap()))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn inserts_updates_and_deletes_rows() {
        let mut document = document("data_t\nloop_\n_foo.a\n_foo.b\n1 x\n2 y\n3 z\n");
        assert_eq!(document.tables().len(), 1);
        assert!(document.table("missing").is_none());
        assert!(!document.is_changed());

        let mut foo = document.table_mut("FOO").unwrap();
        foo.insert(vec!["4".into(), "w".into()]).unwrap();
        foo.update(2, 1, "zz").unwrap();
        foo.update(1, 1, "first").unwrap();
        foo.update(1, 1, "second").unwrap();
        foo.update(3, 0, "5").unwrap();
        foo.delete([2, 0, 2]);
        assert!(document.is_changed());
        assert_eq!(
            rows(&document, "foo"),
            [[Some("2"), Some("second")], [Some("5"), Some("w")]]
        );

        document.mark_saved();
        assert!(!document.is_changed());
    }

    #[test]
    fn reads_the_rows_of_the_file() {
        let document = document(
            "data_t\nloop_\n_a.x\n_a.y\n1 'two words' . '.'\n;text\nfield\n;\n?\n5\n\
             _b.x\n;value\n;\n_b.y\n_b.z 3\n",
        );
        assert_eq!(
            rows(&document, "a"),
            [
                [Some("1"), Some("two words")],
                [None, Some(".")], // a quoted dot is not null
                [Some("text\nfield"), None],
                [Some("5"), None], // an incomplete row
            ]
        );
        assert_eq!(rows(&document, "b"), [[Some("value"), None, Some("3")]]);
    }

    #[test]
    fn a_single_item_after_a_loop_of_its_category_is_a_column() {
        let mut document = document("data_t\nloop_\n_a.x\n1\n2\n_a.y 3\n");
        assert_eq!(rows(&document, "a"), [[Some("1"), None], [Some("2"), None]]);
        document.table_mut("a").unwrap().delete([0]);
        assert_eq!(rows(&document, "a"), [[Some("2"), None]]);
    }

    #[test]
    fn empty_values_and_null_markers_are_null() {
        let mut document = document("data_t\n_a.x 1\n_a.y 2\n_a.z 3\n");
        let mut a = document.table_mut("a").unwrap();
        a.update(0, 0, "").unwrap();
        a.update(0, 1, ".").unwrap();
        a.insert(vec!["?".into(), "".into(), "3".into()]).unwrap();
        assert_eq!(
            rows(&document, "a"),
            [[None, None, Some("3")], [None, None, Some("3")]]
        );
    }

    #[test]
    fn a_copy_has_its_own_changes() {
        let original = document("data_t\n_a.x 1\n");
        let mut copy = original.clone();
        copy.table_mut("a").unwrap().update(0, 0, "2").unwrap();
        assert_eq!(rows(&original, "a"), [[Some("1")]]);
        assert_eq!(rows(&copy, "a"), [[Some("2")]]);
    }
}
