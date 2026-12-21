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

// The type of the values of an item.
typedef enum MmcifFfiItemType {
  // Text. Also the type of unknown items.
  MmcifFfiItemType_Text,
  // Whole numbers.
  MmcifFfiItemType_Integer,
  // Numbers with a decimal point.
  MmcifFfiItemType_Float,
} MmcifFfiItemType;

// An answer that the dictionary does not always have.
typedef enum MmcifFfiAnswer {
  // The dictionary does not say it.
  MmcifFfiAnswer_Unknown,
  // No.
  MmcifFfiAnswer_No,
  // Yes.
  MmcifFfiAnswer_Yes,
} MmcifFfiAnswer;

// Why a function failed.
typedef struct MmcifFfiError MmcifFfiError;

// One data block of a file.
typedef struct MmcifFfiIndex MmcifFfiIndex;

// A place in the rows of one category.
typedef struct MmcifFfiScan MmcifFfiScan;

// Text that the caller must free with `mmcif_ffi_string_free`.
typedef struct MmcifFfiString MmcifFfiString;

// Bytes that are not necessarily UTF-8, and that have no zero at the end.
typedef struct MmcifFfiBytes {
  // Can be null if `len` is 0.
  const uint8_t *data;
  // The number of bytes.
  size_t len;
} MmcifFfiBytes;

// What the dictionary says about a category.
typedef struct MmcifFfiCategoryInfo {
  // What the category is for. Its `data` is null if the dictionary has no
  // description.
  struct MmcifFfiBytes description;
  // The number of category groups that it is in.
  size_t group_count;
  // Whether each data block must have the category.
  enum MmcifFfiAnswer is_mandatory;
  // Whether the category can have only one row in a data block.
  enum MmcifFfiAnswer is_single_row;
} MmcifFfiCategoryInfo;

// A link between two items: the values of the child item refer to values of the
// parent item.
typedef struct MmcifFfiRelationship {
  // The category of the parent item.
  struct MmcifFfiBytes parent_category;
  // The parent item, without its category.
  struct MmcifFfiBytes parent_item;
  // The category of the child item.
  struct MmcifFfiBytes child_category;
  // The child item, without its category.
  struct MmcifFfiBytes child_item;
} MmcifFfiRelationship;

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

// The bytes of a string, as UTF-8.
struct MmcifFfiBytes mmcif_ffi_string_bytes(const struct MmcifFfiString *string);

// Frees a string. Null is allowed.
void mmcif_ffi_string_free(struct MmcifFfiString *string);

// The type of an item. Upper and lower case are the same in all names here.
//
// # Safety
//
// `category` and `item` must point to valid bytes.
enum MmcifFfiItemType mmcif_ffi_dictionary_item_type(struct MmcifFfiBytes category,
                                                     struct MmcifFfiBytes item);

// The number of items that a category has. 0 if the category is unknown.
//
// # Safety
//
// `category` must point to valid bytes.
size_t mmcif_ffi_dictionary_item_count(struct MmcifFfiBytes category);

// The name of an item of a category, in the order of the dictionary.
//
// # Safety
//
// `category` must point to valid bytes.
struct MmcifFfiBytes mmcif_ffi_dictionary_item_name(struct MmcifFfiBytes category, size_t item);

// What the dictionary says about a category. All is unknown if the category is.
//
// # Safety
//
// `category` must point to valid bytes.
struct MmcifFfiCategoryInfo mmcif_ffi_dictionary_category_info(struct MmcifFfiBytes category);

// The name of a group that a category is in.
//
// # Safety
//
// `category` must point to valid bytes.
struct MmcifFfiBytes mmcif_ffi_dictionary_category_group(struct MmcifFfiBytes category,
                                                         size_t group);

// The web page of a category. The caller must free it.
//
// # Safety
//
// `category` must point to valid bytes.
struct MmcifFfiString *mmcif_ffi_dictionary_category_url(struct MmcifFfiBytes category);

// The web page of an item. The caller must free it.
//
// # Safety
//
// `category` and `item` must point to valid bytes.
struct MmcifFfiString *mmcif_ffi_dictionary_item_url(struct MmcifFfiBytes category,
                                                     struct MmcifFfiBytes item);

// The number of links between items.
size_t mmcif_ffi_dictionary_relationship_count(void);

// A link between two items. Its names are empty if there is no such link.
struct MmcifFfiRelationship mmcif_ffi_dictionary_relationship(size_t relationship);

#ifdef __cplusplus
}  // extern "C"
#endif  // __cplusplus
