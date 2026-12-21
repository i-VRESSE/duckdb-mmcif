// C interface of the Rust crate mmcif, for the DuckDB extension. The rules for
// the caller are at the top of src/lib.rs.

#pragma once

// Generated from src/lib.rs. Do not edit it. To write it again, run this in
// crates/mmcif-ffi:
//   cbindgen --output include/mmcif_ffi.h

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// What kind of error it is, so that the caller can select an exception.
typedef enum MmcifFfiErrorKind {
  // The caller asked for something that the file does not have.
  MmcifFfiErrorKind_InvalidInput,
  // The file cannot be read.
  MmcifFfiErrorKind_Io,
  // A defect in the Rust code.
  MmcifFfiErrorKind_Internal,
} MmcifFfiErrorKind;

// Why a function failed.
typedef struct MmcifFfiError MmcifFfiError;

// One data block of a file.
typedef struct MmcifFfiIndex MmcifFfiIndex;

// A place in the rows of one category.
typedef struct MmcifFfiScan MmcifFfiScan;

// Bytes that are not necessarily UTF-8, and that have no zero at the end.
typedef struct MmcifFfiBytes {
  // Can be null if `len` is 0.
  const uint8_t *data;
  // The number of bytes.
  size_t len;
} MmcifFfiBytes;

#ifdef __cplusplus
extern "C" {
#endif // __cplusplus

// The kind of an error.
enum MmcifFfiErrorKind mmcif_ffi_error_kind(const struct MmcifFfiError *error);

// The message of an error, as UTF-8.
struct MmcifFfiBytes mmcif_ffi_error_message(const struct MmcifFfiError *error);

// Frees an error. Null is allowed.
void mmcif_ffi_error_free(struct MmcifFfiError *error);

// Reads the contents of a file, which can be gzip-compressed. `block` is the name
// of the data block, or null for the first one.
//
// Returns null and sets `index`, or returns an error. The bytes are copied, so
// the caller can free `data` after the call.
//
// # Safety
//
// `data` and `block` must point to valid bytes.
struct MmcifFfiError *mmcif_ffi_index_open(struct MmcifFfiBytes data,
                                           const struct MmcifFfiBytes *block,
                                           struct MmcifFfiIndex **index);

// Frees an index. Null is allowed.
void mmcif_ffi_index_free(struct MmcifFfiIndex *index);

// The number of data blocks in the file.
size_t mmcif_ffi_block_count(const struct MmcifFfiIndex *index);

// The name of a data block, without `data_`.
struct MmcifFfiBytes mmcif_ffi_block_name(const struct MmcifFfiIndex *index, size_t block);

// The name of the data block of this index. Empty if the file has no block.
struct MmcifFfiBytes mmcif_ffi_selected_block_name(const struct MmcifFfiIndex *index);

// The number of categories.
size_t mmcif_ffi_category_count(const struct MmcifFfiIndex *index);

// Finds the first category with this name. Upper and lower case are the same.
// Returns false if there is none, and does not change `category` then.
//
// # Safety
//
// `name` must point to valid bytes.
bool mmcif_ffi_category_find(const struct MmcifFfiIndex *index,
                             struct MmcifFfiBytes name,
                             size_t *category);

// The name of a category, without the `_` at the start.
struct MmcifFfiBytes mmcif_ffi_category_name(const struct MmcifFfiIndex *index, size_t category);

// Whether the file has the category as a `loop_`.
bool mmcif_ffi_category_is_loop(const struct MmcifFfiIndex *index, size_t category);

// The number of columns of a category.
size_t mmcif_ffi_column_count(const struct MmcifFfiIndex *index, size_t category);

// The item name of a column.
struct MmcifFfiBytes mmcif_ffi_column_name(const struct MmcifFfiIndex *index,
                                           size_t category,
                                           size_t column);

// Sets `rows` to the number of rows. The first call for a loop reads all its
// values. Returns null, or an error.
struct MmcifFfiError *mmcif_ffi_row_count(const struct MmcifFfiIndex *index,
                                          size_t category,
                                          size_t *rows);

// Sets `rows` to the number of rows if it is known without reading the values.
// Returns false if it is not, and does not change `rows` then.
bool mmcif_ffi_known_row_count(const struct MmcifFfiIndex *index, size_t category, size_t *rows);

// Starts a scan before the first row of a category. It does not read anything.
struct MmcifFfiScan *mmcif_ffi_scan_new(const struct MmcifFfiIndex *index, size_t category);

// Frees a scan. Null is allowed.
void mmcif_ffi_scan_free(struct MmcifFfiScan *scan);

// Reads the next rows, and sets `rows` to their number. It is less than `max_rows`
// only at the end of the category. Returns null, or an error.
//
// `columns` has the columns to read, in any order. The cell of row `r` and of the
// column at `columns[c]` goes to `cells[c * max_rows + r]`. It has the value
// without quotes, as a part of the text of the index. Its `data` is null if the
// value is null or not there. An empty value has a `data` that is not null.
//
// # Safety
//
// `columns` must point to `column_count` numbers, and `cells` to space for
// `column_count * max_rows` cells. `index` must be the one that the scan started
// with.
struct MmcifFfiError *mmcif_ffi_scan_next(const struct MmcifFfiIndex *index,
                                          struct MmcifFfiScan *scan,
                                          const size_t *columns,
                                          size_t column_count,
                                          struct MmcifFfiBytes *cells,
                                          size_t max_rows,
                                          size_t *rows);

#ifdef __cplusplus
}  // extern "C"
#endif  // __cplusplus
