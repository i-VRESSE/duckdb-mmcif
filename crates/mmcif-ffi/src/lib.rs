//! C interface of the `mmcif` crate, for the DuckDB extension. cbindgen writes
//! `include/mmcif_ffi.h` from this file.
//!
//! The rules for the caller:
//!
//! - A pointer from an `open` or `new` function, and each error, must be freed one time
//!   with its `free` function. The same is true for each `MmcifFfiString`.
//! - The bytes that a function returns belong to the index, the error or the
//!   string. They are valid until that is freed. The names in the dictionary
//!   are always valid.
//! - An index does not change, so more than one thread can use it. A scan does
//!   change, so each thread needs its own.
//! - Categories, columns and blocks are numbers that start at 0. If there is no
//!   such number, a name is empty and a count is 0.

mod dictionary;

use std::mem::MaybeUninit;
use std::panic::{AssertUnwindSafe, catch_unwind};

use mmcif::{Category, Cursor, Error, Index};

pub use dictionary::*;

/// Bytes that are not necessarily UTF-8, and that have no zero at the end.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MmcifFfiBytes {
    /// Can be null if `len` is 0.
    pub data: *const u8,
    /// The number of bytes.
    pub len: usize,
}

impl MmcifFfiBytes {
    /// # Safety
    ///
    /// `data` must point to `len` bytes that stay valid during `'a`.
    unsafe fn as_slice<'a>(self) -> &'a [u8] {
        if self.len == 0 {
            return &[]; // `data` can be null, which a slice does not allow
        }
        unsafe { std::slice::from_raw_parts(self.data, self.len) }
    }
}

impl From<&[u8]> for MmcifFfiBytes {
    fn from(bytes: &[u8]) -> Self {
        Self {
            data: bytes.as_ptr(),
            len: bytes.len(),
        }
    }
}

impl From<Option<&[u8]>> for MmcifFfiBytes {
    fn from(bytes: Option<&[u8]>) -> Self {
        let null = Self {
            data: std::ptr::null(),
            len: 0,
        };
        bytes.map_or(null, Self::from)
    }
}

/// What kind of error it is, so that the caller can select an exception.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmcifFfiErrorKind {
    /// The caller asked for something that the file does not have.
    InvalidInput,
    /// The file cannot be read.
    Io,
    /// A defect in the Rust code.
    Internal,
}

/// Why a function failed.
#[derive(Debug)]
pub struct MmcifFfiError {
    kind: MmcifFfiErrorKind,
    message: String,
}

impl From<Error> for MmcifFfiError {
    fn from(error: Error) -> Self {
        let kind = match error {
            Error::BlockNotFound(_) | Error::AmbiguousBlock(_) => MmcifFfiErrorKind::InvalidInput,
            Error::Gzip(_) => MmcifFfiErrorKind::Io,
            _ => MmcifFfiErrorKind::Internal,
        };
        Self {
            kind,
            message: error.to_string(),
        }
    }
}

/// Runs `body`. A panic must not go into C++, so it becomes an error.
fn guard(body: impl FnOnce() -> Result<(), MmcifFfiError>) -> Option<Box<MmcifFfiError>> {
    // After a panic the caller gets only the error, so it sees no broken state.
    let result = catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|panic| {
        let text = panic.downcast_ref::<&str>().copied();
        let text = text.or_else(|| panic.downcast_ref::<String>().map(String::as_str));
        Err(MmcifFfiError {
            kind: MmcifFfiErrorKind::Internal,
            message: text.unwrap_or("unknown panic").to_owned(),
        })
    });
    result.err().map(Box::new)
}

/// The kind of an error.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_error_kind(error: &MmcifFfiError) -> MmcifFfiErrorKind {
    error.kind
}

/// The message of an error, as UTF-8.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_error_message(error: &MmcifFfiError) -> MmcifFfiBytes {
    error.message.as_bytes().into()
}

/// Frees an error. Null is allowed.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_error_free(error: Option<Box<MmcifFfiError>>) {
    drop(error);
}

/// One data block of a file.
#[derive(Debug)]
pub struct MmcifFfiIndex(Index);

impl MmcifFfiIndex {
    fn category(&self, category: usize) -> Option<Category<'_>> {
        self.0.categories().nth(category)
    }
}

/// Reads the contents of a file, which can be gzip-compressed. `block` is the name
/// of the data block, or null for the first one.
///
/// Returns null and sets `index`, or returns an error. The bytes are copied, so
/// the caller can free `data` after the call.
///
/// # Safety
///
/// `data` and `block` must point to valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmcif_ffi_index_open(
    data: MmcifFfiBytes,
    block: Option<&MmcifFfiBytes>,
    index: &mut *mut MmcifFfiIndex,
) -> Option<Box<MmcifFfiError>> {
    guard(|| {
        let data = unsafe { data.as_slice() }.to_vec();
        let opened = match block {
            Some(name) => Index::with_block(data, unsafe { name.as_slice() })?,
            None => Index::new(data)?,
        };
        *index = Box::into_raw(Box::new(MmcifFfiIndex(opened)));
        Ok(())
    })
}

/// Frees an index. Null is allowed.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_index_free(index: Option<Box<MmcifFfiIndex>>) {
    drop(index);
}

/// The number of data blocks in the file.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_block_count(index: &MmcifFfiIndex) -> usize {
    index.0.block_names().len()
}

/// The name of a data block, without `data_`.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_block_name(index: &MmcifFfiIndex, block: usize) -> MmcifFfiBytes {
    index.0.block_names().nth(block).into()
}

/// The name of the data block of this index. Empty if the file has no block.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_selected_block_name(index: &MmcifFfiIndex) -> MmcifFfiBytes {
    index.0.block_name().into()
}

/// The number of categories.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_category_count(index: &MmcifFfiIndex) -> usize {
    index.0.categories().len()
}

/// Finds the first category with this name. Upper and lower case are the same.
/// Returns false if there is none, and does not change `category` then.
///
/// # Safety
///
/// `name` must point to valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmcif_ffi_category_find(
    index: &MmcifFfiIndex,
    name: MmcifFfiBytes,
    category: &mut usize,
) -> bool {
    let name = unsafe { name.as_slice() };
    let found = index
        .0
        .categories()
        .position(|category| category.name().eq_ignore_ascii_case(name));
    if let Some(found) = found {
        *category = found;
    }
    found.is_some()
}

/// The name of a category, without the `_` at the start.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_category_name(index: &MmcifFfiIndex, category: usize) -> MmcifFfiBytes {
    index.category(category).map(|found| found.name()).into()
}

/// Whether the file has the category as a `loop_`.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_category_is_loop(index: &MmcifFfiIndex, category: usize) -> bool {
    index
        .category(category)
        .is_some_and(|found| found.is_loop())
}

/// The number of columns of a category.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_column_count(index: &MmcifFfiIndex, category: usize) -> usize {
    index
        .category(category)
        .map_or(0, |found| found.columns().len())
}

/// The item name of a column.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_column_name(
    index: &MmcifFfiIndex,
    category: usize,
    column: usize,
) -> MmcifFfiBytes {
    index
        .category(category)
        .and_then(|found| found.columns().nth(column))
        .into()
}

/// Sets `rows` to the number of rows. The first call for a loop reads all its
/// values. Returns null, or an error.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_row_count(
    index: &MmcifFfiIndex,
    category: usize,
    rows: &mut usize,
) -> Option<Box<MmcifFfiError>> {
    guard(|| {
        *rows = index
            .category(category)
            .map_or(0, |found| found.row_count());
        Ok(())
    })
}

/// Sets `rows` to the number of rows if it is known without reading the values.
/// Returns false if it is not, and does not change `rows` then.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_known_row_count(
    index: &MmcifFfiIndex,
    category: usize,
    rows: &mut usize,
) -> bool {
    let known = index
        .category(category)
        .and_then(|found| found.known_row_count());
    if let Some(known) = known {
        *rows = known;
    }
    known.is_some()
}

/// A place in the rows of one category.
#[derive(Debug)]
pub struct MmcifFfiScan {
    category: usize,
    /// `None` if there is no such category.
    cursor: Option<Cursor>,
}

/// Starts a scan before the first row of a category. It does not read anything.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_scan_new(index: &MmcifFfiIndex, category: usize) -> Box<MmcifFfiScan> {
    let cursor = index.category(category).map(|found| found.cursor());
    Box::new(MmcifFfiScan { category, cursor })
}

/// Frees a scan. Null is allowed.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_scan_free(scan: Option<Box<MmcifFfiScan>>) {
    drop(scan);
}

/// Reads the next rows, and sets `rows` to their number. It is less than `max_rows`
/// only at the end of the category. Returns null, or an error.
///
/// `columns` has the columns to read, in any order. The cell of row `r` and of the
/// column at `columns[c]` goes to `cells[c * max_rows + r]`. It has the value
/// without quotes, as a part of the text of the index. Its `data` is null if the
/// value is null or not there. An empty value has a `data` that is not null.
///
/// # Safety
///
/// `columns` must point to `column_count` numbers, and `cells` to space for
/// `column_count * max_rows` cells. `index` must be the one that the scan started
/// with.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmcif_ffi_scan_next(
    index: &MmcifFfiIndex,
    scan: &mut MmcifFfiScan,
    columns: *const usize,
    column_count: usize,
    cells: *mut MmcifFfiBytes,
    max_rows: usize,
    rows: &mut usize,
) -> Option<Box<MmcifFfiError>> {
    guard(|| {
        *rows = 0;
        let (Some(category), Some(cursor)) = (index.category(scan.category), &mut scan.cursor)
        else {
            return Ok(());
        };
        // Both pointers can be null if no column is read, for example to count.
        let (columns, cells) = if column_count == 0 {
            (&[][..], &mut [][..])
        } else {
            unsafe {
                (
                    std::slice::from_raw_parts(columns, column_count),
                    // The caller does not have to set the cells before.
                    std::slice::from_raw_parts_mut(
                        cells.cast::<MaybeUninit<MmcifFfiBytes>>(),
                        column_count * max_rows,
                    ),
                )
            }
        };
        let mut row = vec![None; category.columns().len()];
        while *rows < max_rows && category.read_row(cursor, &mut row) {
            for (&column, cells) in columns.iter().zip(cells.chunks_exact_mut(max_rows)) {
                let value = row[column].filter(|token| !token.is_null());
                cells[*rows].write(value.map(|token| token.value()).into());
            }
            *rows += 1;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "data_a\nloop_\n_p.x\n_p.y\n1 2\n3 4\n_s.z 5\ndata_B\n_t.u 6\n";

    pub(crate) fn text<'a>(bytes: MmcifFfiBytes) -> &'a str {
        std::str::from_utf8(unsafe { bytes.as_slice() }).unwrap()
    }

    fn open(data: &[u8], block: Option<&str>) -> Result<Box<MmcifFfiIndex>, Box<MmcifFfiError>> {
        let block = block.map(|name| name.as_bytes().into());
        let mut index = std::ptr::null_mut();
        match unsafe { mmcif_ffi_index_open(data.into(), block.as_ref(), &mut index) } {
            None => Ok(unsafe { Box::from_raw(index) }),
            Some(error) => {
                assert!(index.is_null());
                Err(error)
            }
        }
    }

    #[test]
    fn describes_a_block() {
        let index = open(TEXT.as_bytes(), None).unwrap();
        assert_eq!(mmcif_ffi_block_count(&index), 2);
        assert_eq!(text(mmcif_ffi_block_name(&index, 1)), "B");
        assert_eq!(text(mmcif_ffi_selected_block_name(&index)), "a");
        assert_eq!(mmcif_ffi_category_count(&index), 2);
        assert_eq!(text(mmcif_ffi_category_name(&index, 1)), "s");
        assert!(mmcif_ffi_category_is_loop(&index, 0));
        assert!(!mmcif_ffi_category_is_loop(&index, 1));
        assert_eq!(mmcif_ffi_column_count(&index, 0), 2);
        assert_eq!(text(mmcif_ffi_column_name(&index, 0, 1)), "y");

        let second = open(TEXT.as_bytes(), Some("b")).unwrap();
        assert_eq!(text(mmcif_ffi_selected_block_name(&second)), "B");
        assert_eq!(text(mmcif_ffi_category_name(&second, 0)), "t");
        mmcif_ffi_index_free(Some(index));
        mmcif_ffi_index_free(None);
    }

    #[test]
    fn finds_categories_and_counts_rows() {
        let index = open(TEXT.as_bytes(), None).unwrap();
        let mut category = 9;
        assert!(!unsafe { mmcif_ffi_category_find(&index, b"no"[..].into(), &mut category) });
        assert_eq!(category, 9);
        assert!(unsafe { mmcif_ffi_category_find(&index, b"P"[..].into(), &mut category) });
        assert_eq!(category, 0);

        let mut rows = 9;
        assert!(!mmcif_ffi_known_row_count(&index, 0, &mut rows));
        assert_eq!(rows, 9);
        assert!(mmcif_ffi_row_count(&index, 0, &mut rows).is_none());
        assert_eq!(rows, 2);
        rows = 9;
        assert!(mmcif_ffi_known_row_count(&index, 0, &mut rows));
        assert_eq!(rows, 2);
    }

    #[test]
    fn a_number_that_does_not_exist_is_empty() {
        let index = open(b"", None).unwrap();
        assert_eq!(text(mmcif_ffi_selected_block_name(&index)), "");
        assert_eq!(text(mmcif_ffi_block_name(&index, 0)), "");
        assert_eq!(text(mmcif_ffi_category_name(&index, 0)), "");
        assert_eq!(text(mmcif_ffi_column_name(&index, 0, 0)), "");
        assert_eq!(mmcif_ffi_column_count(&index, 0), 0);
        assert!(!mmcif_ffi_category_is_loop(&index, 0));
        let mut rows = 9;
        assert!(!mmcif_ffi_known_row_count(&index, 0, &mut rows));
        assert!(mmcif_ffi_row_count(&index, 0, &mut rows).is_none());
        assert_eq!(rows, 0);
    }

    #[test]
    fn errors_have_a_kind_and_a_message() {
        let error = open(TEXT.as_bytes(), Some("c")).unwrap_err();
        assert_eq!(
            mmcif_ffi_error_kind(&error),
            MmcifFfiErrorKind::InvalidInput
        );
        assert_eq!(
            text(mmcif_ffi_error_message(&error)),
            "data block 'c' not present in file"
        );
        mmcif_ffi_error_free(Some(error));

        let error = open(b"\x1f\x8b\x08", None).unwrap_err();
        assert_eq!(mmcif_ffi_error_kind(&error), MmcifFfiErrorKind::Io);
    }

    /// All rows of a category, read in chunks of `max_rows`.
    fn scan(
        index: &MmcifFfiIndex,
        category: usize,
        columns: &[usize],
        max_rows: usize,
    ) -> Vec<Vec<Option<String>>> {
        let mut scan = mmcif_ffi_scan_new(index, category);
        let mut all = Vec::new();
        loop {
            let mut cells = vec![MmcifFfiBytes::from(None); columns.len() * max_rows];
            let mut rows = 9;
            let error = unsafe {
                mmcif_ffi_scan_next(
                    index,
                    &mut scan,
                    columns.as_ptr(),
                    columns.len(),
                    cells.as_mut_ptr(),
                    max_rows,
                    &mut rows,
                )
            };
            assert!(error.is_none());
            all.extend((0..rows).map(|row| {
                let cells = cells.iter().skip(row).step_by(max_rows);
                cells
                    .map(|cell| (!cell.data.is_null()).then(|| text(*cell).to_owned()))
                    .collect()
            }));
            if rows < max_rows {
                return all;
            }
        }
    }

    #[test]
    fn scans_the_selected_columns_in_chunks() {
        let file = "data_a\nloop_\n_p.x\n_p.y\n1 'a b'\n? ''\n;c\nd\n;\n'.'\n4\n_s.z 5\n_s.w\n";
        let index = open(file.as_bytes(), None).unwrap();
        let row = |cells: [Option<&str>; 2]| cells.map(|cell| cell.map(str::to_owned)).to_vec();
        for max_rows in [1, 2, 3, 4, 100] {
            assert_eq!(
                scan(&index, 0, &[1, 0], max_rows),
                [
                    row([Some("a b"), Some("1")]),
                    row([Some(""), None]),
                    row([Some("."), Some("c\nd")]),
                    row([None, Some("4")]), // an incomplete last row
                ]
            );
            assert_eq!(scan(&index, 0, &[], max_rows).len(), 4);
            assert_eq!(scan(&index, 1, &[0, 1], max_rows), [row([Some("5"), None])]);
            assert!(scan(&index, 2, &[], max_rows).is_empty()); // no such category
        }
    }

    #[test]
    fn a_scan_of_a_column_that_does_not_exist_is_an_error() {
        let index = open(TEXT.as_bytes(), None).unwrap();
        let mut scan = mmcif_ffi_scan_new(&index, 0);
        let (mut cell, mut rows) = (MmcifFfiBytes::from(None), 0);
        let error =
            unsafe { mmcif_ffi_scan_next(&index, &mut scan, &2, 1, &mut cell, 1, &mut rows) };
        assert_eq!(
            mmcif_ffi_error_kind(&error.unwrap()),
            MmcifFfiErrorKind::Internal
        );
        mmcif_ffi_scan_free(Some(scan));
    }

    #[test]
    fn a_panic_becomes_an_error() {
        let error = guard(|| panic!("number {}", 7)).unwrap();
        assert_eq!(mmcif_ffi_error_kind(&error), MmcifFfiErrorKind::Internal);
        assert_eq!(text(mmcif_ffi_error_message(&error)), "number 7");
    }
}
