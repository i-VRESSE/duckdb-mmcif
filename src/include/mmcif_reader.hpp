// MmcifReader: one data block of an mmCIF file, read by the Rust crate. It
// gives names and counts; it does not change, so threads can share it.

#pragma once

#include "duckdb/common/optional_idx.hpp"
#include "duckdb/common/optional_ptr.hpp"
#include "duckdb/common/shared_ptr.hpp"
#include "duckdb/common/string.hpp"
#include "duckdb/common/vector.hpp"

#include "mmcif_rust.hpp"

namespace duckdb {

class ClientContext;

class MmcifReader {
public:
	// Load (or fetch from the process-level cache) a file. Without a data block
	// name, it is the first block.
	static shared_ptr<MmcifReader> Load(const string &path, optional_ptr<ClientContext> context,
	                                    optional_ptr<const string> data_block = nullptr);
	// Drop the cache entry for a path after the file on disk changes.
	static void InvalidateCache(const string &path);

	explicit MmcifReader(MmcifRustPtr<MmcifFfiIndex> index);

	// Empty if the file has no data block.
	string GetDataBlockName() const;
	vector<string> GetDataBlockNames() const;

	// Categories are numbers from 0, in file order.
	idx_t CategoryCount() const;
	string GetCategoryName(idx_t category) const;
	vector<string> GetCategoryNames() const;
	// The first category with this name (case-insensitive). Invalid if absent.
	optional_idx FindCategory(const string &name) const;
	idx_t ColumnCount(idx_t category) const;
	// The item names, in first-seen order.
	vector<string> GetColumns(idx_t category) const;

	// Exact row count. The first call for a loop reads all its values.
	idx_t GetRowCount(idx_t category) const;
	// The row count if it is known without reading the values.
	optional_idx GetKnownRowCount(idx_t category) const;

private:
	friend class MmcifReaderScan;
	MmcifRustPtr<MmcifFfiIndex> index;
};

// Reads the rows of one category in chunks. Each thread needs its own scan.
class MmcifReaderScan {
public:
	// Reads only `columns`, which can be empty, for example to count.
	MmcifReaderScan(shared_ptr<MmcifReader> reader, idx_t category, vector<size_t> columns);

	// Reads the next rows, at most STANDARD_VECTOR_SIZE. Returns their number: 0
	// after the last row.
	idx_t Next();
	// The cells of the rows that Next read, for the column at this position in
	// `columns`. A cell without data is NULL. The cells point into the text of the
	// reader, so they are valid while the reader lives.
	const MmcifFfiBytes *GetCells(idx_t position) const;

private:
	shared_ptr<MmcifReader> reader;
	vector<size_t> columns;
	// Rows for each read. Small if the category is known to be small.
	idx_t max_rows;
	vector<MmcifFfiBytes> cells;
	MmcifRustPtr<MmcifFfiScan> scan;
};

} // namespace duckdb
