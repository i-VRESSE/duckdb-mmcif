#include "mmcif_reader.hpp"

#include "duckdb/common/exception.hpp"
#include "duckdb/common/helper.hpp"
#include "duckdb/common/vector_size.hpp"

#include "mmcif_file.hpp"
#include "mmcif_file_cache.hpp"

namespace duckdb {

void MmcifCheck(MmcifFfiError *error_p) {
	if (!error_p) {
		return;
	}
	MmcifRustPtr<MmcifFfiError> error(error_p);
	auto message = "mmcif: " + MmcifToString(mmcif_ffi_error_message(error.get()));
	switch (mmcif_ffi_error_kind(error.get())) {
	case MmcifFfiErrorKind_InvalidInput:
		throw InvalidInputException(message);
	case MmcifFfiErrorKind_Io:
		throw IOException(message);
	default:
		throw InternalException(message);
	}
}

static MmcifFileCache<MmcifReader> g_reader_cache;

shared_ptr<MmcifReader> MmcifReader::Load(const string &path, optional_ptr<ClientContext> context,
                                          optional_ptr<const string> data_block) {
	return g_reader_cache.Load(path, data_block, [&]() {
		auto data = MmcifFile::Read(path, context);
		MmcifFfiBytes block;
		if (data_block) {
			block = MmcifToBytes(*data_block);
		}
		MmcifFfiIndex *index = nullptr;
		MmcifCheck(mmcif_ffi_index_open(MmcifToBytes(data), data_block ? &block : nullptr, &index));
		return make_shared_ptr<MmcifReader>(MmcifRustPtr<MmcifFfiIndex>(index));
	});
}

void MmcifReader::InvalidateCache(const string &path) {
	g_reader_cache.Invalidate(path);
}

MmcifReader::MmcifReader(MmcifRustPtr<MmcifFfiIndex> index_p) : index(std::move(index_p)) {
}

string MmcifReader::GetDataBlockName() const {
	return MmcifToString(mmcif_ffi_selected_block_name(index.get()));
}

vector<string> MmcifReader::GetDataBlockNames() const {
	vector<string> names;
	auto count = mmcif_ffi_block_count(index.get());
	for (size_t block = 0; block < count; block++) {
		names.push_back(MmcifToString(mmcif_ffi_block_name(index.get(), block)));
	}
	return names;
}

idx_t MmcifReader::CategoryCount() const {
	return mmcif_ffi_category_count(index.get());
}

string MmcifReader::GetCategoryName(idx_t category) const {
	return MmcifToString(mmcif_ffi_category_name(index.get(), category));
}

vector<string> MmcifReader::GetCategoryNames() const {
	vector<string> names;
	for (idx_t category = 0; category < CategoryCount(); category++) {
		names.push_back(GetCategoryName(category));
	}
	return names;
}

optional_idx MmcifReader::FindCategory(const string &name) const {
	size_t category;
	bool found = mmcif_ffi_category_find(index.get(), MmcifToBytes(name), &category);
	return found ? optional_idx(category) : optional_idx();
}

idx_t MmcifReader::ColumnCount(idx_t category) const {
	return mmcif_ffi_column_count(index.get(), category);
}

vector<string> MmcifReader::GetColumns(idx_t category) const {
	vector<string> columns;
	auto count = ColumnCount(category);
	for (size_t column = 0; column < count; column++) {
		columns.push_back(MmcifToString(mmcif_ffi_column_name(index.get(), category, column)));
	}
	return columns;
}

idx_t MmcifReader::GetRowCount(idx_t category) const {
	size_t rows = 0;
	MmcifCheck(mmcif_ffi_row_count(index.get(), category, &rows));
	return rows;
}

optional_idx MmcifReader::GetKnownRowCount(idx_t category) const {
	size_t rows;
	bool known = mmcif_ffi_known_row_count(index.get(), category, &rows);
	return known ? optional_idx(rows) : optional_idx();
}

static idx_t MmcifRowsPerRead(const MmcifReader &reader, idx_t category) {
	auto known = reader.GetKnownRowCount(category);
	// At least one, because Rust does not accept a null cell buffer.
	return known.IsValid() ? MaxValue<idx_t>(1, MinValue<idx_t>(known.GetIndex(), STANDARD_VECTOR_SIZE))
	                       : STANDARD_VECTOR_SIZE;
}

MmcifReaderScan::MmcifReaderScan(shared_ptr<MmcifReader> reader_p, idx_t category, vector<size_t> columns_p)
    : reader(std::move(reader_p)), columns(std::move(columns_p)), max_rows(MmcifRowsPerRead(*reader, category)),
      cells(columns.size() * max_rows), scan(mmcif_ffi_scan_new(reader->index.get(), category)) {
}

idx_t MmcifReaderScan::Next() {
	size_t rows = 0;
	MmcifCheck(mmcif_ffi_scan_next(reader->index.get(), scan.get(), columns.data(), columns.size(), cells.data(),
	                               max_rows, &rows));
	return rows;
}

const MmcifFfiBytes *MmcifReaderScan::GetCells(idx_t position) const {
	return cells.data() + position * max_rows;
}

} // namespace duckdb
