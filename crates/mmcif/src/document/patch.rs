//! Writes a changed document. Only the bytes of the changes are new, and all
//! other bytes of the file stay as they are.

use std::ops::Range;

use super::{Document, Row, Table};
use crate::dictionary::item_name;
use crate::index::{is_keyword, next_line};
use crate::tokenizer::{is_line_start, is_space};
use crate::{Error, Tokenizer};

impl Document {
    /// The text of the file, with the changes. It is not compressed.
    ///
    /// Comments, spacing, quotes, other data blocks and the line endings stay as
    /// they are in the file.
    pub fn to_bytes(&self) -> Result<Vec<u8>, Error> {
        let mut patch = Patch {
            text: self.index.text(),
            edits: Vec::new(),
        };
        for table in self.tables() {
            patch.add_table(table);
        }
        patch.apply()
    }
}

/// How a value is written.
enum Form {
    Bare,
    Quoted(u8),
    TextField,
}

/// The form with the least quotes that is safe. `None` if no form can hold the
/// value.
fn form(value: &[u8]) -> Option<Form> {
    let has = |byte| value.contains(&byte);
    let (single, double) = (has(b'\''), has(b'"'));
    if has(b'\n') || (single && double) {
        // A line that starts with ';' ends a text field.
        let ends_early = value.starts_with(b";") || memchr::memmem::find(value, b"\n;").is_some();
        return (!ends_early).then_some(Form::TextField);
    }
    // CIF allows quotes inside a bare word, but wwPDB files always quote such
    // values, and some readers need that.
    let quote = single
        || double
        || value.iter().any(|&byte| is_space(byte))
        || is_keyword(value)
        || matches!(
            value,
            [
                b'$' | b'#' | b'_' | b';' | b'(' | b')' | b'[' | b']' | b'{' | b'}',
                ..
            ]
        );
    Some(match quote {
        true if single => Form::Quoted(b'"'),
        true => Form::Quoted(b'\''),
        false => Form::Bare,
    })
}

/// Whether a file can hold the value.
pub(super) fn can_write(value: &[u8]) -> bool {
    form(value).is_some()
}

/// Replaces `range` of the file with `text`.
struct Edit {
    range: Range<usize>,
    text: Vec<u8>,
}

/// Collects the edits of a document.
struct Patch<'a> {
    text: &'a [u8],
    edits: Vec<Edit>,
}

impl Patch<'_> {
    fn edit(&mut self, range: Range<usize>, text: impl Into<Vec<u8>>) {
        let text = text.into();
        self.edits.push(Edit { range, text });
    }

    fn apply(mut self) -> Result<Vec<u8>, Error> {
        // Stable: edits at the same place stay in the order of `add_table`.
        self.edits.sort_by_key(|edit| edit.range.start);
        let added: usize = self.edits.iter().map(|edit| edit.text.len()).sum();
        let mut result = Vec::with_capacity(self.text.len() + added);
        let mut position = 0;
        for Edit { range, text } in self.edits {
            if range.start < position {
                return Err(Error::OverlappingChanges);
            }
            result.extend_from_slice(&self.text[position..range.start]);
            result.extend(text);
            position = range.end;
        }
        result.extend_from_slice(&self.text[position..]);
        Ok(result)
    }

    fn add_table(&mut self, table: Table) {
        self.delete_rows(table);
        // More than one row needs a loop, also if the file has single items.
        let to_loop = !table.source.is_loop() && table.row_count() > 1;
        // Rows of the file are always before new rows.
        let source_changes = match table.data.rows.first() {
            Some(Row::Source { changes, .. }) => Some(changes),
            _ => None,
        };
        if let (true, Some(changes)) = (to_loop, source_changes) {
            self.turn_into_loop(table, changes);
        }
        self.update_values(table);
        self.insert_rows(table, to_loop, to_loop && source_changes.is_none());
    }

    fn delete_rows(&mut self, table: Table) {
        let mut rows = table.data.deleted.clone();
        if rows.is_empty() {
            return;
        }
        rows.sort_unstable_by_key(|row| row.start);
        // A loop without rows is not valid CIF: the items after it would be read
        // as its columns. So the header goes with the last row.
        let header = match table.row_count() {
            0 if table.source.is_loop() => table.source.loop_header().unwrap_or_default(),
            _ => Vec::new(),
        };
        // Cut the tags and values, not the row: a comment inside it must stay.
        // Tokens with only whitespace between them are cut together.
        let mut run: Option<Range<usize>> = None;
        let text = self.text;
        let tokens = rows
            .into_iter()
            .flat_map(|row| row_tokens(text, table, row));
        for token in header.into_iter().chain(tokens) {
            run = match run {
                Some(run) if self.is_blank(run.end..token.start) => Some(run.start..token.end),
                Some(run) => {
                    self.cut(run);
                    Some(token)
                }
                None => Some(token),
            };
        }
        if let Some(run) = run {
            self.cut(run);
        }
    }

    fn is_blank(&self, range: Range<usize>) -> bool {
        self.text[range].iter().all(|&byte| is_space(byte))
    }

    /// Cuts deleted tokens out, and leaves no blank line. If other values share
    /// a line with them, it cuts one separator too.
    fn cut(&mut self, run: Range<usize>) {
        let text = self.text;
        let before = text[..run.start]
            .iter()
            .rposition(|&byte| !is_blank_in_line(byte))
            .map_or(0, |last| last + 1);
        let starts_line = is_line_start(text, before);
        let mut after = run.end;
        if text[after - 1] != b'\n' {
            after = skip_blanks(text, after);
        }
        let ends_line = after == text.len() || text[after] == b'\n' || text[after - 1] == b'\n';

        let range = if starts_line && ends_line {
            if text.get(after) == Some(&b'\n') {
                before..after + 1
            } else if after == text.len() && before > 0 && !text.ends_with(b"\n") {
                before - 1..after // the last line has no newline: take the one before
            } else {
                before..after
            }
        } else if starts_line {
            run.start..after // keep the indentation for the next value
        } else {
            before..run.end
        };
        self.edit(range, "");
    }

    /// Turns single items into a loop with one row. The values stay in place,
    /// and only the tags move.
    fn turn_into_loop(&mut self, table: Table, changes: &[(usize, Vec<u8>)]) {
        let text = self.text;
        let singles = table.source.singles();
        let start = singles[0].tag.start;
        self.edit(start..start, loop_header(table, self.line_ending_at(start)));
        for single in singles {
            let (tag, value) = (&single.tag, &single.value);
            let mut end = tag.end;
            if !value.is_empty() && value.start >= next_line(text, tag.start) {
                // The tag has its own line, which must not become a blank line.
                end = skip_blanks(text, end);
                if text.get(end) == Some(&b'\n') {
                    end += 1;
                }
            }
            self.edit(tag.start..end, "");
            let is_changed = changes.iter().any(|(column, _)| *column == single.column);
            if value.is_empty() && !is_changed {
                self.edit(value.clone(), " ?");
            }
        }
    }

    fn update_values(&mut self, table: Table) {
        for row in &table.data.rows {
            let Row::Source { range, changes } = row else {
                continue;
            };
            if changes.is_empty() {
                continue;
            }
            let cells = table.source.cell_ranges(range.clone());
            for (column, value) in changes {
                let cell = cells[*column].clone().expect("update checks the position");
                let before = if cell.is_empty() {
                    End::Token // there was no value: the tag is directly before
                } else if is_line_start(self.text, cell.start) {
                    End::LineStart
                } else {
                    End::Space
                };
                let mut line = Line::new(before, self.line_ending_at(cell.start));
                line.value(value);
                if line.end == End::TextField && self.has_more_on_line(cell.end) {
                    line.finish();
                }
                self.edit(cell, line.text);
            }
        }
    }

    fn insert_rows(&mut self, table: Table, as_loop: bool, with_header: bool) {
        let mut new_rows = table
            .data
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::New(values) => Some(values),
                Row::Source { .. } => None,
            })
            .peekable();
        if new_rows.peek().is_none() {
            return;
        }
        let at = self.insert_position(table);
        let ending = line_ending_before(self.text, at);
        let mut line = Line::new(End::LineStart, ending);
        if !is_line_start(self.text, at) {
            line.text.extend(ending); // the last line of the file has no newline
        }
        if with_header {
            line.text.extend(loop_header(table, ending));
        }
        for values in new_rows {
            if as_loop || table.source.is_loop() {
                values.iter().for_each(|value| line.value(value));
                line.finish();
            } else {
                for (column, value) in table.columns().zip(values) {
                    line.token(&item_name(table.name(), column));
                    line.value(value);
                    line.finish();
                }
            }
        }
        self.edit(at..at, line.text);
    }

    /// Where new rows go: the line after the last row that the file had, also if
    /// that row is deleted now.
    fn insert_position(&self, table: Table) -> usize {
        let last_row = table.data.rows.iter().rev().find_map(|row| match row {
            Row::Source { range, .. } if table.source.is_loop() => Some(range.end),
            Row::Source { range, .. } => Some(next_line(self.text, range.end)),
            Row::New(_) => None,
        });
        let deleted = table.data.deleted.iter().map(|row| row.end);
        let end = deleted.chain(last_row).max().unwrap_or_else(|| {
            let Range { start, end } = table.source.data();
            if end != 0 { end } else { start }
        });
        // Go to the end of the line, unless this is the start of one.
        match self.text[end - 1] {
            b'\n' => end,
            _ => next_line(self.text, end),
        }
    }

    fn has_more_on_line(&self, at: usize) -> bool {
        let next = self.text.get(skip_blanks(self.text, at));
        next.is_some_and(|&byte| byte != b'\n')
    }

    /// The line ending of the line at `at`.
    fn line_ending_at(&self, at: usize) -> &'static [u8] {
        line_ending_before(self.text, next_line(self.text, at))
    }
}

/// The line ending before `at`, which is the start of a line.
fn line_ending_before(text: &[u8], at: usize) -> &'static [u8] {
    if text[..at].ends_with(b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    }
}

fn is_blank_in_line(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r')
}

/// The first position at or after `at` that is not a blank in the line.
fn skip_blanks(text: &[u8], at: usize) -> usize {
    text[at..]
        .iter()
        .position(|&byte| !is_blank_in_line(byte))
        .map_or(text.len(), |n| at + n)
}

/// The tags and values of a row, in the order of the file.
fn row_tokens<'a>(
    text: &'a [u8],
    table: Table<'a>,
    row: Range<usize>,
) -> impl Iterator<Item = Range<usize>> + use<'a> {
    let is_loop = table.source.is_loop();
    let in_loop = is_loop.then(|| Tokenizer::with_range(text, row));
    // A loop has no singles, so only one of the two parts has tokens.
    let singles = table.source.singles().iter();
    let in_singles = singles
        .flat_map(|single| [single.tag.clone(), single.value.clone()])
        .filter(|token| !token.is_empty());
    in_loop
        .into_iter()
        .flatten()
        .map(|token| token.range())
        .chain(in_singles)
}

fn loop_header(table: Table, ending: &[u8]) -> Vec<u8> {
    let mut header = [b"loop_", ending].concat();
    for column in table.columns() {
        header.extend(item_name(table.name(), column));
        header.extend(ending);
    }
    header
}

/// Builds new text, and puts text fields at the start of a line.
struct Line {
    text: Vec<u8>,
    ending: &'static [u8],
    end: End,
}

/// What is before the next token.
#[derive(Clone, Copy, PartialEq)]
enum End {
    LineStart,
    Space,
    Token,
    TextField,
}

impl Line {
    fn new(end: End, ending: &'static [u8]) -> Self {
        Self {
            text: Vec::new(),
            ending,
            end,
        }
    }

    fn value(&mut self, value: &[u8]) {
        if value.is_empty() {
            return self.token(b"?");
        }
        match form(value).expect("update and insert check the value") {
            Form::Bare => self.token(value),
            Form::Quoted(quote) => {
                self.token(&[quote]);
                self.text.extend(value);
                self.text.push(quote);
            }
            Form::TextField => {
                self.finish();
                self.text.push(b';');
                self.text.extend(value);
                // The "\r" of a "\r\n" is not part of the value, so a value that
                // ends with "\r" needs one more.
                self.text.extend(match value {
                    [.., b'\r'] => b"\r\n",
                    _ => self.ending,
                });
                self.text.push(b';');
                self.end = End::TextField;
            }
        }
    }

    fn token(&mut self, token: &[u8]) {
        match self.end {
            End::LineStart | End::Space => {}
            End::Token => self.text.push(b' '),
            // Some readers lose a value after the ';' that closes a text field.
            End::TextField => self.finish(),
        }
        self.text.extend(token);
        self.end = End::Token;
    }

    /// Ends the line, unless nothing is on it.
    fn finish(&mut self) {
        if self.end != End::LineStart {
            self.text.extend(self.ending);
            self.end = End::LineStart;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::document::tests::{self, document};
    use crate::{Index, TableMut};

    const ATOMS: &str = "# top comment\ndata_test\n#\nloop_\n_atom.id\n_atom.name\n\
                         1 alpha\n2 beta\n# trailing comment\n";

    fn text(document: &Document) -> String {
        String::from_utf8(document.to_bytes().unwrap()).unwrap()
    }

    /// The text after a change to one table.
    fn change(text_before: &str, table: &str, change: impl FnOnce(&mut TableMut)) -> String {
        let mut document = document(text_before);
        change(&mut document.table_mut(table).unwrap());
        text(&document)
    }

    fn insert(table: &mut TableMut, values: &[&str]) {
        let values = values.iter().map(|&value| value.into()).collect();
        table.insert(values).unwrap();
    }

    /// The rows of a table, after the text is read again.
    fn rows(text: &str, table: &str) -> Vec<Vec<Option<String>>> {
        tests::rows(&document(text), table)
            .into_iter()
            .map(|row| row.into_iter().map(|v| v.map(str::to_owned)).collect())
            .collect()
    }

    fn some(values: &[&str]) -> Vec<Option<String>> {
        values.iter().map(|value| Some(value.to_string())).collect()
    }

    #[test]
    fn no_change_gives_the_same_bytes() {
        assert_eq!(text(&document(ATOMS)), ATOMS);
        let after = change(ATOMS, "atom", |atom| {
            insert(atom, &["3", "gamma"]);
            atom.delete([2]);
        });
        assert_eq!(after, ATOMS);
    }

    #[test]
    fn an_update_changes_only_the_value() {
        let after = change(ATOMS, "atom", |atom| atom.update(0, 1, "ALPHA").unwrap());
        assert_eq!(after, ATOMS.replace("alpha", "ALPHA"));
    }

    #[test]
    fn a_delete_removes_the_line() {
        let after = change(ATOMS, "atom", |atom| atom.delete([0]));
        assert_eq!(after, ATOMS.replace("1 alpha\n", ""));
    }

    #[test]
    fn an_insert_goes_after_the_last_row() {
        let after = change(ATOMS, "atom", |atom| insert(atom, &["3", "gamma"]));
        assert_eq!(after, ATOMS.replace("2 beta\n", "2 beta\n3 gamma\n"));
    }

    #[test]
    fn a_delete_keeps_other_rows_on_the_line() {
        let head = "data_t\nloop_\n_c.x\n_c.y\n";
        let delete = |rows: &[usize]| {
            let after = change(&format!("{head}  1 2 3 4\n5 6\n"), "c", |c| {
                c.delete(rows.iter().copied())
            });
            after.strip_prefix(head).unwrap().to_string()
        };
        assert_eq!(delete(&[0]), "  3 4\n5 6\n");
        assert_eq!(delete(&[1]), "  1 2\n5 6\n");
        assert_eq!(delete(&[0, 1]), "5 6\n");
        assert_eq!(delete(&[1, 2]), "  1 2\n");
    }

    #[test]
    fn a_delete_keeps_comments() {
        let after = change("data_t\nloop_\n_c.x\nA\n# about B\nB\nC\n", "c", |c| {
            c.delete([0, 1])
        });
        assert_eq!(after, "data_t\nloop_\n_c.x\n# about B\nC\n");

        for ending in ["\n", "\r\n"] {
            let lines = |text: &str| text.replace('\n', ending);
            let after = change(
                &lines("data_t\nloop_\n_e.id\n_e.note\nA\n# inside row\nB\nC D\n"),
                "e",
                |e| e.delete([0]),
            );
            assert_eq!(
                after,
                lines("data_t\nloop_\n_e.id\n_e.note\n# inside row\nC D\n")
            );
            let after = change(
                &lines(
                    "data_t\n_e.id\n# before value\nA\n# between items\n_e.note\n\
                     ;body\n# part of value\n;\n_other.id keep\n",
                ),
                "e",
                |e| e.delete([0]),
            );
            assert_eq!(
                after,
                lines("data_t\n# before value\n# between items\n_other.id keep\n")
            );
        }
    }

    #[test]
    fn a_delete_of_all_rows_removes_the_loop() {
        let before = "data_t\n_x.y 1\n#\nloop_\n_c.x\n# about y\n_c.y\n1 2\n# end\n3 4\n_e.id 5\n";
        let after = change(before, "c", |c| c.delete([0, 1]));
        assert_eq!(after, "data_t\n_x.y 1\n#\n# about y\n# end\n_e.id 5\n");
        assert_eq!(rows(&after, "e"), [some(&["5"])]);
        // With a new row, the loop stays.
        let after = change(before, "c", |c| {
            c.delete([0, 1]);
            insert(c, &["6", "7"]);
        });
        assert_eq!(rows(&after, "c"), [some(&["6", "7"])]);
        // A loop that was empty before is not touched.
        let before = "data_t\nloop_\n_c.x\n";
        let after = change(before, "c", |c| {
            insert(c, &["1"]);
            c.delete([0]);
        });
        assert_eq!(after, before);
    }

    #[test]
    fn a_delete_of_single_items_removes_the_tags() {
        let before = "data_t\n#\n_entry.title\n;a long\ntitle\n;\n_entry.id B\n#\n_x.y 1\n";
        let after = change(before, "entry", |entry| entry.delete([0]));
        assert_eq!(after, "data_t\n#\n#\n_x.y 1\n");

        let before = "data_t\n_entry.id\n# comment\n\noriginal\n_other.id keep\n";
        let after = change(before, "entry", |entry| entry.delete([0]));
        assert_eq!(after, "data_t\n# comment\n\n_other.id keep\n");

        // An item that is there two times goes away with both values.
        let after = change("data_t\n_a.x 1\n_a.x 2\n_b.y 3\n", "a", |a| a.delete([0]));
        assert_eq!(after, "data_t\n_b.y 3\n");
    }

    #[test]
    fn an_insert_goes_after_a_line_with_several_rows() {
        let before = "data_t\nloop_\n_c.x\n_c.y\n1 2 3 4\n# end\n";
        let after = change(before, "c", |c| insert(c, &["5", "6"]));
        assert_eq!(after, before.replace("3 4\n", "3 4\n5 6\n"));
    }

    #[test]
    fn an_insert_works_without_a_newline_at_the_end() {
        let head = "data_t\nloop_\n_c.x\n_c.y\n";
        let before = format!("{head}1 2");
        let after = change(&before, "c", |c| insert(c, &["3", "4"]));
        assert_eq!(after, format!("{head}1 2\n3 4\n"));
        let after = change(&before, "c", |c| {
            insert(c, &["3", "4"]);
            c.delete([0]);
        });
        assert_eq!(after, format!("{head}3 4\n"));
    }

    #[test]
    fn an_insert_works_in_an_empty_loop() {
        let empty = "data_t\nloop_\n_e.id\n";
        let filled = change(empty, "e", |e| insert(e, &["new"]));
        assert_eq!(filled, format!("{empty}new\n"));

        let before = "data_t\nloop_\n_e.id\n# keep\nloop_\n_other.id\nx\n";
        let after = change(before, "e", |e| insert(e, &["new"]));
        assert_eq!(rows(&after, "e"), [some(&["new"])]);
        assert_eq!(rows(&after, "other"), [some(&["x"])]);
    }

    #[test]
    fn a_text_field_starts_on_its_own_line() {
        let after = change(ATOMS, "atom", |atom| {
            atom.update(0, 1, "line one\nline two").unwrap()
        });
        assert_eq!(after, ATOMS.replace("alpha", "\n;line one\nline two\n;"));

        let head = "data_t\nloop_\n_c.x\n_c.y\n_c.z\n";
        let after = change(&format!("{head}1 a 2\n"), "c", |c| {
            c.update(0, 1, "both ' and \"").unwrap();
            insert(c, &["3", "x\ny", "4"]);
        });
        assert_eq!(
            after,
            format!("{head}1 \n;both ' and \"\n;\n 2\n3\n;x\ny\n;\n4\n")
        );
    }

    #[test]
    fn a_text_field_keeps_line_breaks_at_its_end() {
        for ending in ["\n", "\r\n"] {
            let before = format!("data_t{ending}_e.note original{ending}");
            for value in ["hello\n", "hello\n\n", "\n", "a\nb\r", "a\r\n\r"] {
                let after = change(&before, "e", |e| e.update(0, 0, value).unwrap());
                assert_eq!(rows(&after, "e"), [some(&[value])]);
            }
        }
    }

    #[test]
    fn values_get_quotes_only_if_they_need_them() {
        let written = |value: &str| {
            let after = change("data_t\n_e.v x\n", "e", |e| e.update(0, 0, value).unwrap());
            let after = after.strip_prefix("data_t\n_e.v ").unwrap();
            after.strip_suffix('\n').unwrap().to_string()
        };
        for value in ["plain", "x#_;$", "loopy", "1.5", ".", "?"] {
            assert_eq!(written(value), value);
        }
        for value in [
            "two words",
            "a\tb",
            "a\rb",
            "a\r",
            "a\x0bb",
            "\x0c",
            "a\"b",
            "#x",
            "_x",
            ";x",
            "[x",
            "LOOP_x",
            "stop_",
        ] {
            assert_eq!(written(value), format!("'{value}'"));
        }
        assert_eq!(written("H5'1"), "\"H5'1\"");
        assert_eq!(written(""), "?");
    }

    #[test]
    fn a_value_that_a_file_cannot_hold_is_an_error() {
        let mut document = document(ATOMS);
        let mut atom = document.table_mut("atom").unwrap();
        for value in ["ok\n;not ok", ";a\nb", "; ' \""] {
            let error = atom.update(0, 1, value).unwrap_err();
            assert!(error.to_string().contains("'atom.name'"), "{error}");
            assert!(atom.insert(vec!["3".into(), value.into()]).is_err());
        }
        assert!(!document.is_changed());
        assert_eq!(text(&document), ATOMS);
    }

    #[test]
    fn an_update_of_a_value_that_is_not_in_the_file_is_an_error() {
        let mut document = document("data_t\nloop_\n_c.x\n_c.y\n1 2\n3\n");
        let mut c = document.table_mut("c").unwrap();
        assert!(matches!(c.update(1, 1, "4"), Err(Error::NoPosition(name)) if name == "c.y"));
        c.update(1, 0, "5").unwrap();
        assert_eq!(text(&document), "data_t\nloop_\n_c.x\n_c.y\n1 2\n5\n");
    }

    #[test]
    fn an_update_can_fill_an_item_without_a_value() {
        let after = change("data_t\n_e.a\n_e.b 1\n", "e", |e| {
            e.update(0, 0, "x").unwrap()
        });
        assert_eq!(after, "data_t\n_e.a x\n_e.b 1\n");
    }

    #[test]
    fn new_text_uses_the_line_endings_of_the_file() {
        let head = "data_test\r\nloop_\r\n_atom.id\r\n_atom.name\r\n";
        let after = change(&format!("{head}1 alpha\r\n2 beta\r\n"), "atom", |atom| {
            atom.update(0, 1, "ALPHA").unwrap();
            atom.update(1, 1, "both 'quotes' and \"quotes\"").unwrap();
            insert(atom, &["3", "gamma"]);
        });
        assert_eq!(
            after,
            format!("{head}1 ALPHA\r\n2 \r\n;both 'quotes' and \"quotes\"\r\n;\r\n3 gamma\r\n")
        );
    }

    #[test]
    fn an_insert_turns_single_items_into_a_loop() {
        let before = "data_t\n_e.id original\n\n# keep\n_e.note\n;long\nnote\n;\n_e.empty\n";
        let mut document = document(before);
        let mut e = document.table_mut("e").unwrap();
        insert(&mut e, &["added", "new note", "present"]);
        e.update(0, 0, "updated").unwrap();
        let after = text(&document);
        assert_eq!(
            rows(&after, "e"),
            [
                vec![Some("updated".into()), Some("long\nnote".into()), None],
                some(&["added", "new note", "present"])
            ]
        );
        assert!(after.contains("\n\n# keep\n"));

        // The same with no row of the file left.
        let mut e = document.table_mut("e").unwrap();
        e.delete([0]);
        insert(&mut e, &["another", "note", "value"]);
        assert_eq!(
            rows(&text(&document), "e"),
            [
                some(&["added", "new note", "present"]),
                some(&["another", "note", "value"])
            ]
        );
    }

    #[test]
    fn other_blocks_stay_as_they_are() {
        let first = "# data_comment\r\nDATA_First  # header\r\n_a.v first\r\n";
        let last = "data_empty\r\n_a.v 'last value'\r\n";
        let block = "data_Second\r\nloop_\r\n_a.v\r\n'data_quoted'\r\n;\r\ndata_text\r\n;\r\n";
        let all = format!("{first}{block}{last}");
        let index = Index::with_block(all.into(), "second").unwrap();
        let mut document = Document::new(Arc::new(index));
        let mut a = document.table_mut("a").unwrap();
        a.update(0, 0, "changed").unwrap();
        let block = block.replace("'data_quoted'", "changed");
        assert_eq!(text(&document), format!("{first}{block}{last}"));
    }
}
