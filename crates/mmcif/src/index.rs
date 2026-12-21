//! The category index: where each category is in the text.

use std::io::Read;
use std::iter::FusedIterator;
use std::ops::Range;
use std::sync::OnceLock;

use flate2::read::MultiGzDecoder;

use crate::tokenizer::{is_space, line_end, text_field_end, word_end};
use crate::{Error, Token, Tokenizer};

/// The text of an mmCIF file, and the position of each category in one of its
/// data blocks.
///
/// The index records names and positions only. Values are read from the text
/// when you ask for them, so a large file opens fast.
#[derive(Debug)]
pub struct Index {
    text: Vec<u8>,
    block_names: Vec<Vec<u8>>,
    selected: usize,
    categories: Vec<Entry>,
}

/// What the index knows about one category.
#[derive(Debug, Default)]
struct Entry {
    name: Vec<u8>,
    columns: Vec<Vec<u8>>,
    /// Position in a loop row -> column. Not the same if an item is repeated.
    /// Empty if the category is not a loop.
    loop_columns: Vec<usize>,
    /// Where `loop_` is.
    loop_start: usize,
    /// The values of a loop.
    data: Range<usize>,
    /// The values of a category that is not a loop.
    singles: Vec<Single>,
    row_count: OnceLock<usize>,
}

impl Entry {
    fn is_loop(&self) -> bool {
        !self.loop_columns.is_empty()
    }

    /// The column of `item`, which is added when it is new.
    fn column(&mut self, item: &[u8]) -> usize {
        self.columns
            .iter()
            .position(|column| column == item)
            .unwrap_or_else(|| {
                self.columns.push(item.to_vec());
                self.columns.len() - 1
            })
    }
}

/// One `_category.item value` pair.
#[derive(Debug)]
pub(crate) struct Single {
    pub(crate) column: usize,
    pub(crate) tag: Range<usize>,
    /// Empty when the item has no value. It is then the place for one.
    pub(crate) value: Range<usize>,
}

impl Index {
    /// Reads the first data block of a file. The data can be gzip-compressed.
    pub fn new(data: Vec<u8>) -> Result<Self, Error> {
        Self::build(data, None)
    }

    /// Reads the data block with this name. The name has no `data_` prefix, and
    /// upper and lower case are the same.
    pub fn with_block(data: Vec<u8>, name: impl AsRef<[u8]>) -> Result<Self, Error> {
        Self::build(data, Some(name.as_ref()))
    }

    fn build(data: Vec<u8>, block: Option<&[u8]>) -> Result<Self, Error> {
        let text = decompress(data)?;
        // Look for blocks in the tokens, not in the lines: "data_" can also be
        // in a comment or in a value. Most files have one block at the start, so
        // stop after the last place where one can be.
        let last = last_data_word(&text);
        let (block_names, starts): (Vec<_>, Vec<_>) = Tokenizer::new(&text)
            .take_while(|token| last.is_some_and(|last| token.range().start <= last))
            .filter(|token| starts_with_word(token.raw(), b"data_"))
            .map(|token| (token.raw()[5..].to_vec(), token.range().start))
            .unzip();
        let selected = match block {
            Some(name) => select_block(&block_names, name)?,
            None => 0,
        };
        let start = starts.get(selected).copied().unwrap_or(0);
        let end = starts
            .get(selected + 1)
            .map_or(text.len(), |&next| line_start(&text, next));
        let categories = Builder::new(&text[..end]).run(start);
        Ok(Self {
            text,
            block_names,
            selected,
            categories,
        })
    }

    /// The text of the file, decompressed.
    pub fn text(&self) -> &[u8] {
        &self.text
    }

    /// The names of all data blocks in the file, without `data_`.
    pub fn block_names(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        self.block_names.iter().map(Vec::as_slice)
    }

    /// The name of the data block of this index. `None` if the file has no
    /// `data_` line.
    pub fn block_name(&self) -> Option<&[u8]> {
        self.block_names.get(self.selected).map(Vec::as_slice)
    }

    /// The categories, in the order of the file.
    pub fn categories(&self) -> impl ExactSizeIterator<Item = Category<'_>> {
        (0..self.categories.len()).map(|position| self.category_at(position))
    }

    pub(crate) fn category_at(&self, position: usize) -> Category<'_> {
        Category {
            text: &self.text,
            entry: &self.categories[position],
        }
    }

    /// The first category with this name. Upper and lower case are the same.
    pub fn category(&self, name: impl AsRef<[u8]>) -> Option<Category<'_>> {
        let position = self.category_position(name)?;
        Some(self.category_at(position))
    }

    /// The position in [`Index::categories`] of the first category with this name.
    /// Upper and lower case are the same.
    pub fn category_position(&self, name: impl AsRef<[u8]>) -> Option<usize> {
        let name = name.as_ref();
        self.categories
            .iter()
            .position(|entry| entry.name.eq_ignore_ascii_case(name))
    }
}

/// One category of an [`Index`]: a table with named columns.
#[derive(Debug, Clone, Copy)]
pub struct Category<'a> {
    text: &'a [u8],
    entry: &'a Entry,
}

impl<'a> Category<'a> {
    /// The name, without the `_` at the start.
    pub fn name(&self) -> &'a [u8] {
        &self.entry.name
    }

    /// The item names, in the order of the file.
    pub fn columns(&self) -> impl ExactSizeIterator<Item = &'a [u8]> + use<'a> {
        self.entry.columns.iter().map(Vec::as_slice)
    }

    /// Whether the file has this category as a `loop_`. If not, the category
    /// has `_category.item value` pairs, and always one row.
    pub fn is_loop(&self) -> bool {
        self.entry.is_loop()
    }

    /// The number of rows. The first call for a loop reads all its values.
    pub fn row_count(&self) -> usize {
        *self.entry.row_count.get_or_init(|| {
            if self.is_loop() {
                // An incomplete last row is also a row.
                self.tokens()
                    .count()
                    .div_ceil(self.entry.loop_columns.len())
            } else {
                1
            }
        })
    }

    /// The number of rows, if it is known without reading the values. `None` for
    /// a loop until the first call of [`Category::row_count`].
    pub fn known_row_count(&self) -> Option<usize> {
        if self.is_loop() {
            self.entry.row_count.get().copied()
        } else {
            Some(1)
        }
    }

    /// The rows. Each row has one cell for each column. A cell is `None` if the
    /// file has no value there, for example in an incomplete last row.
    pub fn rows(&self) -> Rows<'a> {
        Rows {
            category: *self,
            cursor: self.cursor(),
        }
    }

    /// A cursor before the first row, for [`Category::read_row`].
    pub fn cursor(&self) -> Cursor {
        Cursor { rest: self.range() }
    }

    /// Reads the next row into `row`, which you can use again for each row.
    /// Returns `false` if there are no more rows. The cells are the same as those
    /// of [`Category::rows`].
    ///
    /// # Panics
    ///
    /// Panics if `row` does not have one cell for each column. It can also panic
    /// if the cursor comes from another category.
    // Not `#[inline]`: that makes a scan about 30% slower.
    pub fn read_row(&self, cursor: &mut Cursor, row: &mut [Option<Token<'a>>]) -> bool {
        let entry = self.entry;
        assert_eq!(row.len(), entry.columns.len(), "one cell for each column");
        row.fill(None);
        if cursor.rest.is_empty() {
            return false;
        }
        if !self.is_loop() {
            for single in &entry.singles {
                row[single.column] = Token::from_range(self.text, single.value.clone());
            }
            cursor.rest.start = cursor.rest.end;
            return true;
        }
        let mut tokens = Tokenizer::with_range(self.text, cursor.rest.clone());
        let mut has_row = false;
        // The last row can be incomplete, and has fewer tokens then.
        for &column in &entry.loop_columns {
            let Some(token) = tokens.next() else {
                break;
            };
            row[column] = Some(token);
            has_row = true;
        }
        cursor.rest.start = tokens.position();
        has_row
    }

    /// Where the rows are, from the first to the last.
    fn range(&self) -> Range<usize> {
        match self.singles() {
            [] => self.entry.data.clone(),
            [only] => only.tag.start..only.value.end,
            [first, .., last] => first.tag.start..last.value.end,
        }
    }

    /// Where each row is: from its first value to the end of its last value. The
    /// row of a category that is not a loop starts at its first tag.
    pub(crate) fn row_ranges(&self) -> Vec<Range<usize>> {
        if !self.is_loop() {
            return vec![self.range()];
        }
        let mut ranges = Vec::new();
        let others = self.entry.loop_columns.len() - 1;
        let mut tokens = self.tokens();
        while let Some(first) = tokens.next() {
            let last = tokens.by_ref().take(others).last().unwrap_or(first);
            ranges.push(first.range().start..last.range().end);
        }
        ranges
    }

    /// The cells of the row at `range`, which comes from
    /// [`Category::row_ranges`].
    pub(crate) fn row(&self, range: Range<usize>) -> Vec<Option<Token<'a>>> {
        let mut row = vec![None; self.entry.columns.len()];
        let has_row = self.read_row(&mut Cursor { rest: range }, &mut row);
        assert!(has_row, "the range has a row");
        row
    }

    /// Whether the row at `range` has a place for a value in `column`. It reads
    /// no more of the row than necessary.
    pub(crate) fn has_cell(&self, range: Range<usize>, column: usize) -> bool {
        if !self.is_loop() {
            return self.singles().iter().any(|single| single.column == column);
        }
        let mut columns = self.entry.loop_columns.iter();
        columns
            .position(|&at| at == column)
            .is_some_and(|n| Tokenizer::with_range(self.text, range).nth(n).is_some())
    }

    /// Where the cells of the row at `range` are. An empty range is the place for
    /// a value that is not there.
    pub(crate) fn cell_ranges(&self, range: Range<usize>) -> Vec<Option<Range<usize>>> {
        if self.is_loop() {
            let cells = self.row(range).into_iter();
            return cells.map(|cell| cell.map(|token| token.range())).collect();
        }
        let mut cells = vec![None; self.entry.columns.len()];
        for single in self.singles() {
            cells[single.column] = Some(single.value.clone());
        }
        cells
    }

    /// The `loop_` and the tags of a loop. `None` if there is something else on
    /// their lines.
    pub(crate) fn loop_header(&self) -> Option<Vec<Range<usize>>> {
        let header = self.entry.loop_start..self.entry.data.start;
        Tokenizer::with_range(self.text, header.clone())
            .map(|token| {
                let is_header = token.range().start == header.start || token.raw()[0] == b'_';
                is_header.then(|| token.range())
            })
            .collect()
    }

    /// Where the values of a loop are.
    pub(crate) fn data(&self) -> Range<usize> {
        self.entry.data.clone()
    }

    /// The items of a category that is not a loop. A loop has none.
    pub(crate) fn singles(&self) -> &'a [Single] {
        // Items that directly follow a loop are columns without values.
        if self.is_loop() {
            &[]
        } else {
            &self.entry.singles
        }
    }

    fn tokens(&self) -> Tokenizer<'a> {
        Tokenizer::with_range(self.text, self.entry.data.clone())
    }
}

/// A place between two rows of a [`Category`]. It has only positions, so you can
/// keep it without a borrow of the [`Index`].
#[derive(Debug, Clone)]
pub struct Cursor {
    /// Where the rows are that were not read yet.
    rest: Range<usize>,
}

/// Iterates over the rows of a [`Category`].
#[derive(Debug, Clone)]
pub struct Rows<'a> {
    category: Category<'a>,
    cursor: Cursor,
}

impl<'a> Iterator for Rows<'a> {
    type Item = Vec<Option<Token<'a>>>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut row = vec![None; self.category.entry.columns.len()];
        let has_row = self.category.read_row(&mut self.cursor, &mut row);
        has_row.then_some(row)
    }
}

impl FusedIterator for Rows<'_> {}

fn decompress(data: Vec<u8>) -> Result<Vec<u8>, Error> {
    if !data.starts_with(b"\x1f\x8b\x08") {
        return Ok(data);
    }
    let mut text = Vec::new();
    MultiGzDecoder::new(data.as_slice())
        .read_to_end(&mut text)
        .map_err(Error::Gzip)?;
    Ok(text)
}

fn select_block(names: &[Vec<u8>], name: &[u8]) -> Result<usize, Error> {
    let shown = || String::from_utf8_lossy(name).into_owned();
    let mut matches = (0..names.len()).filter(|&i| names[i].eq_ignore_ascii_case(name));
    let selected = matches
        .next()
        .ok_or_else(|| Error::BlockNotFound(shown()))?;
    match matches.next() {
        Some(_) => Err(Error::AmbiguousBlock(shown())),
        None => Ok(selected),
    }
}

/// Finds the categories of one data block, line by line.
struct Builder<'a> {
    /// The text up to the end of the block.
    text: &'a [u8],
    state: State,
    /// Where the last `loop_` is.
    loop_start: usize,
    current: Option<Entry>,
    categories: Vec<Entry>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Top,
    LoopHeader,
    LoopData,
}

impl<'a> Builder<'a> {
    fn new(text: &'a [u8]) -> Self {
        Self {
            text,
            state: State::Top,
            loop_start: 0,
            current: None,
            categories: Vec::new(),
        }
    }

    fn run(mut self, start: usize) -> Vec<Entry> {
        let mut line = start;
        while line < self.text.len() {
            line = self.read_line(line);
        }
        self.end_loop(self.text.len());
        self.finish_category();
        self.categories
    }

    /// Reads the line at `start`. Returns the start of the next line to read.
    fn read_line(&mut self, start: usize) -> usize {
        let text = self.text;
        let next = next_line(text, start);
        let Some(first) = (start..next).find(|&at| !is_space(text[at])) else {
            return next;
        };
        let content = &text[first..next];
        if content[0] == b'#' {
            return next; // a comment does not end the loop that it is in
        }
        if content[0] == b'_' {
            return self.read_tag(start, first, next);
        }
        let is_loop = starts_with_word(content, b"loop_");
        // The contents of a save frame are read like any other category.
        if is_loop || starts_with_word(content, b"data_") || starts_with_word(content, b"save_") {
            self.end_loop(start);
            self.finish_category();
            if is_loop {
                self.state = State::LoopHeader;
                self.loop_start = first;
            }
            return next;
        }
        if self.state == State::LoopHeader {
            if let Some(entry) = &mut self.current {
                entry.data.start = start;
            }
            self.state = State::LoopData;
        }
        if self.state == State::LoopData && text[start] == b';' {
            // Skip a text field, so that its lines are not read as tags.
            return next_line(text, text_field_end(text, start) - 1);
        }
        next
    }

    /// Reads the tag at `tag`, on the line from `start` to `next`. Returns the
    /// start of the next line to read.
    fn read_tag(&mut self, start: usize, tag: usize, next: usize) -> usize {
        let text = self.text;
        let tag_end = word_end(text, tag);
        let name = &text[tag + 1..tag_end];
        let Some(dot) = name.iter().position(|&byte| byte == b'.') else {
            if self.state == State::LoopData {
                self.end_loop(start);
            }
            return next;
        };
        let (category, item) = (&name[..dot], &name[dot + 1..]);

        if self.state == State::LoopHeader {
            let loop_start = self.loop_start;
            let entry = self.enter_category(category);
            let column = entry.column(item);
            entry.loop_columns.push(column);
            entry.loop_start = loop_start;
            // Empty until the data starts. It stays empty if there is no data, or if
            // the header has a second category.
            entry.data = next..next;
            return next;
        }

        self.end_loop(start);
        // The value can be on the same line or on a later one.
        let value = Tokenizer::with_range(text, tag_end..text.len())
            .next()
            .filter(|token| !is_tag_or_keyword(token.raw()))
            // No value: keep the position after the tag, where one can go.
            .map_or(tag_end..tag_end, |token| token.range());
        let entry = self.enter_category(category);
        let column = entry.column(item);
        // Do not read the lines of the value as tags.
        let next = next_line(text, value.end - 1);
        entry.singles.push(Single {
            column,
            tag: tag..tag_end,
            value,
        });
        next
    }

    /// The current category, or a new one if the name changes.
    fn enter_category(&mut self, name: &[u8]) -> &mut Entry {
        if self.current.as_ref().is_none_or(|entry| entry.name != name) {
            self.finish_category();
        }
        self.current.get_or_insert_with(|| Entry {
            name: name.to_vec(),
            ..Entry::default()
        })
    }

    /// Ends a loop at `end`, the first line that is not part of it.
    fn end_loop(&mut self, end: usize) {
        if self.state != State::Top {
            if let Some(entry) = &mut self.current {
                entry.data.end = end;
            }
        }
        self.state = State::Top;
    }

    fn finish_category(&mut self) {
        self.categories
            .extend(self.current.take().filter(|entry| !entry.name.is_empty()));
    }
}

/// Whether `text` starts with `word`. Upper and lower case are the same.
fn starts_with_word(text: &[u8], word: &[u8]) -> bool {
    text.get(..word.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(word))
}

fn is_tag_or_keyword(token: &[u8]) -> bool {
    token.starts_with(b"_") || is_keyword(token)
}

/// Whether a word starts with a CIF keyword.
pub(crate) fn is_keyword(word: &[u8]) -> bool {
    const KEYWORDS: [&[u8]; 5] = [b"loop_", b"data_", b"save_", b"global_", b"stop_"];
    KEYWORDS
        .iter()
        .any(|keyword| starts_with_word(word, keyword))
}

/// The last place where a token can start with `data_`. A token starts at the
/// start of the text, after whitespace, or after a closing delimiter.
fn last_data_word(text: &[u8]) -> Option<usize> {
    memchr::memrchr_iter(b'_', text)
        .filter_map(|underscore| underscore.checked_sub(4))
        .find(|&at| {
            starts_with_word(&text[at..], b"data_")
                && text[..at]
                    .last()
                    .is_none_or(|&before| is_space(before) || b"'\";".contains(&before))
        })
}

/// The start of the line after the one at `at`, or the end of the text.
pub(crate) fn next_line(text: &[u8], at: usize) -> usize {
    text.len().min(line_end(text, at) + 1)
}

/// The start of the line at `at`.
fn line_start(text: &[u8], at: usize) -> usize {
    memchr::memrchr(b'\n', &text[..at]).map_or(0, |newline| newline + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(text: &str) -> Index {
        Index::new(text.into()).unwrap()
    }

    fn names<'a>(names: impl Iterator<Item = &'a [u8]>) -> Vec<&'a str> {
        names
            .map(|name| std::str::from_utf8(name).unwrap())
            .collect()
    }

    /// The rows of a category. `None` is a null or a value that is not there.
    fn rows<'a>(index: &'a Index, category: &str) -> Vec<Vec<Option<&'a str>>> {
        let value = |token: Token<'a>| std::str::from_utf8(token.value()).unwrap();
        let category = index.category(category).unwrap();
        category
            .rows()
            .map(|row| {
                row.into_iter()
                    .map(|cell| cell.filter(|token| !token.is_null()).map(value))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn reads_loops_and_single_items_of_the_first_block() {
        let index = index(
            "data_testblock\nloop_\n_foo.a\n_foo.b\n1 1\n2 2\n\n_single.tag1 value1\n\
             _single.tag2\n;a multi\nline value\n;\n_single.tag3\n_single.tag4 'quoted value'\n\
             data_second\n_foo.x ignored\n",
        );
        assert_eq!(index.block_name(), Some(&b"testblock"[..]));
        assert_eq!(
            names(index.categories().map(|c| c.name())),
            ["foo", "single"]
        );

        let foo = index.category("FOO").unwrap();
        assert!(foo.is_loop());
        assert_eq!(names(foo.columns()), ["a", "b"]);
        assert_eq!(foo.row_count(), 2);
        assert_eq!(
            rows(&index, "foo"),
            [[Some("1"), Some("1")], [Some("2"), Some("2")]]
        );

        let single = index.category("single").unwrap();
        assert!(!single.is_loop());
        assert_eq!(single.row_count(), 1);
        assert_eq!(
            rows(&index, "single"),
            [[
                Some("value1"),
                Some("a multi\nline value"),
                None,
                Some("quoted value")
            ]]
        );
    }

    #[test]
    fn a_row_count_is_known_only_after_a_count() {
        let index = index("data_b\nloop_\n_a.x\n1\n2\n_b.y 9\n");
        let a = index.category("a").unwrap();
        assert_eq!(a.known_row_count(), None);
        assert_eq!(a.row_count(), 2);
        // The index keeps the count, not the `Category`.
        let again = index.category("a").unwrap();
        assert_eq!(again.known_row_count(), Some(2));
        assert_eq!(index.category("b").unwrap().known_row_count(), Some(1));
    }

    #[test]
    fn a_comment_does_not_end_a_loop() {
        let index = index("data_b\nloop_\n_c.x\n1\n2\n# inside the loop\n3\n");
        assert_eq!(index.category("c").unwrap().row_count(), 3);
    }

    #[test]
    fn a_single_item_ends_a_loop() {
        let index = index("data_b\nloop_\n_a.x\n1\n2\n_b.y 9\n");
        assert_eq!(index.category("a").unwrap().row_count(), 2);
        assert_eq!(rows(&index, "b"), [[Some("9")]]);
    }

    #[test]
    fn an_incomplete_last_row_is_a_row() {
        let index = index("data_b\nloop_\n_p.a\n_p.b\n1 2\n3\n");
        let p = index.category("p").unwrap();
        assert_eq!(p.row_count(), 2);
        assert_eq!(p.rows().nth(1).unwrap()[1], None);
        assert_eq!(rows(&index, "p")[1], [Some("3"), None]);
    }

    #[test]
    fn a_cursor_reads_the_same_rows_without_a_borrow() {
        let index =
            index("data_b\nloop_\n_p.a\n_p.b\n1\n;x\n;\n3 # c\n?\n5\nloop_\n_e.a\n_s.x\n7\n_s.y\n");
        for name in ["p", "e", "s"] {
            let mut cursor = index.category(name).unwrap().cursor();
            let mut read = Vec::new();
            loop {
                let category = index.category(name).unwrap();
                let mut row = vec![None; category.columns().len()];
                if !category.read_row(&mut cursor, &mut row) {
                    // It stays at the end.
                    assert!(!category.read_row(&mut cursor, &mut row));
                    break;
                }
                read.push(row);
            }
            let rows: Vec<_> = index.category(name).unwrap().rows().collect();
            assert_eq!(read, rows);
        }
        assert_eq!(index.category("p").unwrap().rows().count(), 3);
        // The cells of the row before do not stay.
        for name in ["p", "s"] {
            let category = index.category(name).unwrap();
            let (mut cursor, mut row) = (category.cursor(), [None; 2]);
            while category.read_row(&mut cursor, &mut row) {}
            assert_eq!(row, [None; 2]);
        }
    }

    #[test]
    fn an_empty_loop_has_columns_and_no_rows() {
        let index = index("data_b\nloop_\n_p.a\n_p.b\nloop_\n_q.a\n1\n");
        assert_eq!(names(index.category("p").unwrap().columns()), ["a", "b"]);
        assert_eq!(index.category("p").unwrap().row_count(), 0);
        assert!(rows(&index, "p").is_empty());
    }

    #[test]
    fn a_text_field_in_a_loop_hides_its_contents() {
        let index = index("data_b\nloop_\n_p.a\n;x\n_not.a_tag\nloop_\n;\n;y\n;\n_q.a 1\n");
        assert_eq!(
            rows(&index, "p"),
            [[Some("x\n_not.a_tag\nloop_")], [Some("y")]]
        );
        assert_eq!(index.categories().len(), 2);
    }

    #[test]
    fn a_missing_category_is_none() {
        assert!(index("data_b\nloop_\n_q.a\n1\n").category("nope").is_none());
    }

    #[test]
    fn selects_a_block_by_name() {
        let text = "# data_comment\r\nDATA_First  # header\r\n_a.v first\r\n\
                    data_Second\r\nloop_\r\n_a.v\r\n'data_quoted'\r\n;\r\ndata_text\r\n;\r\n\
                    data_empty\r\n";
        let second = Index::with_block(text.into(), "SECOND").unwrap();
        assert_eq!(names(second.block_names()), ["First", "Second", "empty"]);
        assert_eq!(second.block_name(), Some(&b"Second"[..]));
        assert_eq!(
            rows(&second, "a"),
            [[Some("data_quoted")], [Some("\r\ndata_text")]]
        );
        assert_eq!(rows(&index(text), "a"), [[Some("first")]]);

        let error = Index::with_block(text.into(), "missing").unwrap_err();
        assert_eq!(
            error.to_string(),
            "data block 'missing' not present in file"
        );
    }

    #[test]
    fn supports_unnamed_blocks_and_rejects_ambiguous_names() {
        let unnamed = "data_\n_a.v unnamed\ndata_named\n_a.v named\n";
        let index = Index::with_block(unnamed.into(), "").unwrap();
        assert_eq!(index.block_name(), Some(&b""[..]));
        assert_eq!(rows(&index, "a"), [[Some("unnamed")]]);

        let duplicate = "data_a\n_a.v one\ndata_A\n_a.v two\n";
        assert_eq!(Index::new(duplicate.into()).unwrap().block_names().len(), 2);
        assert!(matches!(
            Index::with_block(duplicate.into(), "a"),
            Err(Error::AmbiguousBlock(_))
        ));
    }

    #[test]
    fn finds_blocks_only_where_a_token_starts() {
        let names_in = |text| {
            let index = index(text);
            names(index.block_names()).join(" ")
        };
        assert_eq!(names_in("data_a\n_b.data_x 1\n_b.y xdata_z\n#data_c"), "a");
        assert_eq!(names_in("data_a\n_b.y 'data_z'\n_b.z \"data_z\""), "a");
        // Directly after a closing delimiter is also the start of a token.
        assert_eq!(names_in("data_a\n;x\n;data_b\n'''y'''data_c"), "a b c");
    }

    #[test]
    fn reads_text_without_a_block() {
        let index = index("_a.v 1\n");
        assert_eq!(index.block_name(), None);
        assert_eq!(rows(&index, "a"), [[Some("1")]]);
    }

    #[test]
    fn reads_all_members_of_a_gzip_file() {
        use std::io::Write;
        let gzip = |text: &str| {
            let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Default::default());
            encoder.write_all(text.as_bytes()).unwrap();
            encoder.finish().unwrap()
        };
        let mut data = gzip("data_t\nloop_\n_a.v\n1\n");
        data.extend(gzip("2\n"));
        let index = Index::new(data.clone()).unwrap();
        assert_eq!(rows(&index, "a"), [[Some("1")], [Some("2")]]);

        data.truncate(data.len() - 9);
        assert!(matches!(Index::new(data), Err(Error::Gzip(_))));
    }
}
