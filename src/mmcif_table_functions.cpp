// Per-category scan + metadata table functions module.
//
// Global scans discover columns from files or use dictionary definitions.
// Dictionary scans process files in parallel, using one reader per worker.
// Attached scans use the same reader or a transaction's write store, with
// their bind data pre-filled by GetScanFunction.

#include "mmcif_table_functions.hpp"

#include "duckdb/common/case_insensitive_map.hpp"
#include "duckdb/common/constants.hpp"
#include "duckdb/common/exception.hpp"
#include "duckdb/common/exception/binder_exception.hpp"
#include "duckdb/common/numeric_utils.hpp"
#include "duckdb/common/multi_file/multi_file_reader.hpp"
#include "duckdb/common/operator/numeric_cast.hpp"
#include "duckdb/common/optional_idx.hpp"
#include "duckdb/common/string.hpp"
#include "duckdb/common/typedefs.hpp"
#include "duckdb/common/vector_operations/vector_operations.hpp"
#include "duckdb/main/client_context.hpp"
#include "duckdb/main/extension/extension_loader.hpp"
#include "duckdb/parallel/task_scheduler.hpp"
#include "duckdb/parser/parsed_data/create_table_function_info.hpp"
#include "duckdb/storage/statistics/node_statistics.hpp"

#include <atomic>
#include <utility>

#include "mmcif_dictionary.hpp"
#include "mmcif_category_metadata.hpp"

namespace duckdb {

// ---------------------------------------------------------------------------
// MmcifBindData
// ---------------------------------------------------------------------------

unique_ptr<FunctionData> MmcifBindData::Copy() const {
	return make_uniq<MmcifBindData>(*this);
}

bool MmcifBindData::Equals(const FunctionData &other) const {
	return false;
}

struct MmcifGlobalState : public GlobalTableFunctionState {
	MmcifGlobalState(const MmcifBindData &bind_p, const vector<column_t> &column_ids_p, idx_t max_threads_p)
	    : bind(bind_p), column_ids(column_ids_p), max_threads(max_threads_p),
	      write_end(bind_p.write_category ? bind_p.write_category->rows.size() : 0) {
		if (bind.dictionary_schema) {
			for (idx_t c = 0; c < bind.column_names.size(); c++) {
				if (c != bind.filename_column) {
					dictionary_columns[bind.column_names[c]] = c;
				}
			}
		}
	}

	idx_t MaxThreads() const override {
		return max_threads;
	}

	const MmcifBindData &bind;
	const vector<column_t> column_ids;
	const idx_t max_threads;
	const idx_t write_end;
	case_insensitive_map_t<idx_t> dictionary_columns;
	std::atomic<idx_t> next_path {0};
	std::atomic<idx_t> completed_files {0};
};

struct MmcifLocalState : public LocalTableFunctionState {
	explicit MmcifLocalState(MmcifGlobalState &global_p)
	    : global(global_p), bind(global_p.bind), column_ids(global_p.column_ids), position(0) {
		// Dictionary readers open their first file only when execution asks for
		// a chunk, never during local-state initialization.
		if (!bind.dictionary_schema) {
			if (!bind.files.empty()) {
				StartFile(0);
			} else if (bind.reader) {
				StartCategory(bind.reader, bind.category, nullptr);
			}
		}
		if (bind.write_category) {
			write_end = global.write_end;
		}
	}
	void StartCategory(shared_ptr<MmcifReader> reader, idx_t category, const vector<idx_t> *mapping) {
		position = 0;
		out_to_scan.assign(column_ids.size(), DConstants::INVALID_INDEX);
		vector<size_t> columns;
		auto column_count = mapping ? mapping->size() : bind.column_names.size();
		for (idx_t local = 0; local < column_count; local++) {
			auto union_id = mapping ? (*mapping)[local] : local;
			for (idx_t c = 0; c < column_ids.size(); c++) {
				if (column_ids[c] == union_id) {
					out_to_scan[c] = columns.size();
					columns.push_back(local);
				}
			}
		}
		scan = make_uniq<MmcifReaderScan>(std::move(reader), category, std::move(columns));
	}

	void StartFile(idx_t file_idx) {
		file_position = file_idx;
		auto &file = bind.files[file_idx];
		StartCategory(file.reader, file.category, &file.local_to_union);
	}

	bool NextDictionaryFile(ClientContext &context) {
		// Publish completed files before opening the next one. Progress is polled
		// from another thread, which must not inspect the mutable reader state.
		if (scan) {
			global.completed_files.fetch_add(1);
		}
		// The output owns projected VARCHAR cells, so the previous reader can die.
		scan.reset();
		while (true) {
			// Claim a path without holding a lock during I/O or parsing. A worker
			// releases its previous reader before claiming another file.
			if (context.IsInterrupted()) {
				throw InterruptException();
			}
			auto claimed = global.next_path.fetch_add(1);
			if (claimed >= bind.paths.size()) {
				return false;
			}
			file_position = claimed;
			auto reader = MmcifReader::Load(bind.paths[file_position], &context,
			                                bind.has_data_block ? &bind.data_block : nullptr);
			auto category = reader->FindCategory(bind.table_name);
			if (!category.IsValid()) {
				global.completed_files.fetch_add(1);
				continue;
			}
			vector<idx_t> mapping;
			for (auto &name : reader->GetColumns(category.GetIndex())) {
				auto found = global.dictionary_columns.find(name);
				if (found == global.dictionary_columns.end()) {
					throw InvalidInputException("mmcif: item '%s.%s' in '%s' is not in the bundled dictionary; use "
					                            "column_source := 'files' for custom items",
					                            bind.table_name, name, bind.paths[file_position]);
				}
				mapping.push_back(found->second);
			}
			StartCategory(std::move(reader), category.GetIndex(), &mapping);
			return true;
		}
	}

	MmcifGlobalState &global;

	// The rows of the current file. Null in write mode, and before the first
	// file of a dictionary scan.
	unique_ptr<MmcifReaderScan> scan;
	idx_t file_position = 0;
	// output position -> column of `scan`; invalid if the file does not have it
	vector<idx_t> out_to_scan;
	const MmcifBindData &bind;
	vector<column_t> column_ids;
	idx_t position;
	// Write mode: rows past this one were added after the scan started (an
	// INSERT ... SELECT from the same table) and are not scanned.
	idx_t write_end = 0;
};

void MmcifBindReader(MmcifBindData &result, shared_ptr<MmcifReader> reader, const string &table_name) {
	auto category = reader->FindCategory(table_name);
	if (!category.IsValid()) {
		throw BinderException("mmcif: category '%s' not present in block '%s'", table_name.c_str(),
		                      reader->GetDataBlockName().c_str());
	}
	result.category = category.GetIndex();
	auto columns = reader->GetColumns(result.category);
	result.column_names.assign(columns.begin(), columns.end());
	for (auto &col : result.column_names) {
		result.column_types.push_back(DictionaryIndex::LookupType(table_name, col));
	}
	result.reader = std::move(reader);
}

vector<string> MmcifExpandFiles(ClientContext &context, const Value &input) {
	auto reader = MultiFileReader::CreateDefault("mmcif");
	vector<string> paths;
	for (auto &file : reader->CreateFileList(context, input)->GetAllFiles()) {
		paths.push_back(file.path);
	}
	return paths;
}

void MmcifBindFiles(MmcifBindData &result, const vector<string> &paths, const vector<shared_ptr<MmcifReader>> &readers,
                    const string &table_name) {
	case_insensitive_map_t<idx_t> columns;
	for (idx_t i = 0; i < paths.size(); i++) {
		auto category = readers[i]->FindCategory(table_name);
		if (!category.IsValid()) {
			continue;
		}
		MmcifScanFile file;
		file.path = paths[i];
		file.reader = readers[i];
		file.category = category.GetIndex();
		for (auto &name : readers[i]->GetColumns(file.category)) {
			auto entry = columns.find(name);
			if (entry == columns.end()) {
				auto id = result.column_names.size();
				columns[name] = id;
				result.column_names.push_back(name);
				result.column_types.push_back(DictionaryIndex::LookupType(table_name, name));
				file.local_to_union.push_back(id);
			} else {
				file.local_to_union.push_back(entry->second);
			}
		}
		result.files.push_back(std::move(file));
	}
	if (result.files.empty()) {
		if (readers.size() == 1) {
			// Preserve the single-file error, including the selected block name.
			MmcifBindReader(result, readers[0], table_name);
		}
		throw BinderException("mmcif: category '%s' not present in any matched file", table_name);
	}
	if (paths.size() > 1) {
		if (columns.find("filename") != columns.end()) {
			throw BinderException("mmcif: category '%s' already contains a filename column", table_name);
		}
		result.filename_column = result.column_names.size();
		result.column_names.push_back("filename");
		result.column_types.push_back(LogicalType::VARCHAR);
	}
}

static unique_ptr<string> MmcifDataBlock(TableFunctionBindInput &input) {
	auto it = input.named_parameters.find("data_block");
	if (it == input.named_parameters.end()) {
		return nullptr;
	}
	if (it->second.IsNull()) {
		throw BinderException("mmcif: data_block must be a non-NULL string");
	}
	return make_uniq<string>(it->second.GetValue<string>());
}

static unique_ptr<FunctionData> MmcifBind(ClientContext &context, TableFunctionBindInput &input,
                                          vector<LogicalType> &return_types, vector<Identifier> &names) {
	auto paths = MmcifExpandFiles(context, input.inputs[0]);
	auto table_name = input.inputs[1].GetValue<string>();
	auto result = make_uniq<MmcifBindData>();

	auto data_block = MmcifDataBlock(input);
	auto column_source = input.named_parameters.find("column_source");
	string column_source_mode = "dictionary";
	if (column_source != input.named_parameters.end()) {
		if (column_source->second.IsNull()) {
			throw BinderException("mmcif: column_source must be 'files' or 'dictionary', not NULL");
		}
		column_source_mode = StringUtil::Lower(column_source->second.GetValue<string>());
	}
	if (column_source_mode == "dictionary") {
		auto columns = DictionaryIndex::GetColumns(table_name);
		if (columns.empty()) {
			throw BinderException("mmcif: category '%s' is not in the bundled dictionary; use column_source := 'files' "
			                      "for custom categories",
			                      table_name);
		}
		result->dictionary_schema = true;
		result->paths = std::move(paths);
		result->table_name = table_name;
		result->has_data_block = bool(data_block);
		if (data_block) {
			result->data_block = *data_block;
		}
		result->column_names.assign(columns.begin(), columns.end());
		for (auto &name : columns) {
			result->column_types.push_back(DictionaryIndex::LookupType(table_name, name));
		}
		if (result->paths.size() > 1) {
			for (auto &name : columns) {
				if (StringUtil::CIEquals(name, "filename")) {
					throw BinderException("mmcif: category '%s' already contains a filename column", table_name);
				}
			}
			result->filename_column = result->column_names.size();
			result->column_names.push_back("filename");
			result->column_types.push_back(LogicalType::VARCHAR);
		}
	} else if (column_source_mode == "files") {
		vector<shared_ptr<MmcifReader>> readers;
		for (auto &path : paths) {
			readers.push_back(MmcifReader::Load(path, &context, data_block.get()));
		}
		MmcifBindFiles(*result, paths, readers, table_name);
	} else {
		throw BinderException("mmcif: column_source must be 'files' or 'dictionary'");
	}
	for (auto &name : result->column_names) {
		names.push_back(Identifier(name));
	}
	return_types.assign(result->column_types.begin(), result->column_types.end());
	return std::move(result);
}

static unique_ptr<GlobalTableFunctionState> MmcifInitGlobal(ClientContext &context, TableFunctionInitInput &input) {
	auto &bind = input.bind_data->Cast<MmcifBindData>();
	auto max_threads = bind.dictionary_schema
	                       ? MinValue<idx_t>(bind.paths.size(), TaskScheduler::GetScheduler(context).NumberOfThreads())
	                       : idx_t(1);
	return make_uniq<MmcifGlobalState>(bind, input.column_ids, MaxValue<idx_t>(1, max_threads));
}

static unique_ptr<LocalTableFunctionState> MmcifInitLocal(ExecutionContext &context, TableFunctionInitInput &input,
                                                          GlobalTableFunctionState *global_state) {
	return make_uniq<MmcifLocalState>(global_state->Cast<MmcifGlobalState>());
}

// Read-only scan: the reader fills one chunk of cells for the projected columns.
// They go into per-column VARCHAR vectors, which are then vectorized-cast to
// their dictionary types. LIMIT pushdown falls out naturally: a chunk is read
// only when it is requested.
static idx_t MmcifScanReader(DataChunk &output, MmcifLocalState &lstate, vector<unique_ptr<Vector>> &tmp,
                             vector<string_t *> &ptrs) {
	auto count = lstate.scan->Next();
	for (idx_t c = 0; c < output.ColumnCount(); c++) {
		auto col_id = lstate.column_ids[c];
		if (col_id == COLUMN_IDENTIFIER_ROW_ID) {
			for (idx_t row = 0; row < count; row++) {
				output.data[c].SetValue(row, Value::Numeric(LogicalType::BIGINT, lstate.position + row));
			}
		} else if (col_id == COLUMN_IDENTIFIER_EMPTY) {
			for (idx_t row = 0; row < count; row++) {
				output.data[c].SetValue(row, Value(true));
			}
		} else if (lstate.out_to_scan[c] != DConstants::INVALID_INDEX) {
			auto cells = lstate.scan->GetCells(lstate.out_to_scan[c]);
			// A VARCHAR cell of a dictionary scan is copied, because its reader does
			// not live as long as the output.
			bool copy = lstate.bind.dictionary_schema && output.data[c].GetType() == LogicalType::VARCHAR;
			for (idx_t row = 0; row < count; row++) {
				auto &cell = cells[row];
				if (!cell.data) {
					FlatVector::SetNull(*tmp[c], row, true);
					continue;
				}
				auto text = const_char_ptr_cast(cell.data);
				ptrs[c][row] = copy ? StringVector::AddString(*tmp[c], text, cell.len)
				                    : string_t(text, UnsafeNumericCast<uint32_t>(cell.len));
			}
		}
	}
	lstate.position += count;
	return count;
}

// Write-mode scan: the store's rows, by index (an INSERT sink may grow the row
// vector between chunks). Cells are copied into the vector because an UPDATE
// sink overwrites store cells while this chunk's values are still in use.
static idx_t MmcifScanStore(DataChunk &output, MmcifLocalState &lstate, vector<unique_ptr<Vector>> &tmp,
                            vector<string_t *> &ptrs) {
	auto &rows = lstate.bind.write_category->rows;
	idx_t count = 0;
	for (; lstate.position < lstate.write_end && count < STANDARD_VECTOR_SIZE; lstate.position++, count++) {
		auto &row = rows[lstate.position];
		for (idx_t c = 0; c < output.ColumnCount(); c++) {
			auto col_id = lstate.column_ids[c];
			if (col_id == COLUMN_IDENTIFIER_ROW_ID) {
				output.data[c].SetValue(count, Value::Numeric(LogicalType::BIGINT, lstate.position));
			} else if (col_id == COLUMN_IDENTIFIER_EMPTY) {
				output.data[c].SetValue(count, Value(true));
			} else if (MmcifBindData::IsNullCell(row[col_id])) {
				FlatVector::SetNull(*tmp[c], count, true);
			} else {
				ptrs[c][count] = StringVector::AddString(*tmp[c], row[col_id]);
			}
		}
	}
	return count;
}

// Both modes fill per-column VARCHAR vectors, then cast each column to its
// dictionary type in one vectorized pass.
static void MmcifScan(ClientContext &context, TableFunctionInput &data, DataChunk &output) {
	auto &lstate = data.local_state->Cast<MmcifLocalState>();
	if (lstate.bind.dictionary_schema && !lstate.scan && !lstate.NextDictionaryFile(context)) {
		output.SetCardinality(0);
		return;
	}
	idx_t out_cols = output.ColumnCount();
	vector<unique_ptr<Vector>> tmp(out_cols);
	vector<string_t *> ptrs(out_cols);
	for (idx_t c = 0; c < out_cols; c++) {
		tmp[c] = make_uniq<Vector>(LogicalType::VARCHAR);
		ptrs[c] = FlatVector::GetDataMutable<string_t>(*tmp[c]);
	}
	idx_t count;
	while (true) {
		// Missing union columns start as NULL for each file/chunk.
		for (idx_t c = 0; c < out_cols; c++) {
			FlatVector::ValidityMutable(*tmp[c]).SetAllValid(STANDARD_VECTOR_SIZE);
			if (!lstate.bind.write_category && lstate.out_to_scan[c] == DConstants::INVALID_INDEX) {
				FlatVector::ValidityMutable(*tmp[c]).SetAllInvalid(STANDARD_VECTOR_SIZE);
			}
		}
		count = lstate.bind.write_category ? MmcifScanStore(output, lstate, tmp, ptrs)
		                                   : MmcifScanReader(output, lstate, tmp, ptrs);
		if (count) {
			break;
		}
		if (lstate.bind.dictionary_schema) {
			if (!lstate.NextDictionaryFile(context)) {
				break;
			}
		} else {
			lstate.global.completed_files.store(lstate.file_position + 1);
			if (lstate.bind.files.empty() || lstate.file_position + 1 == lstate.bind.files.size()) {
				break;
			}
			lstate.StartFile(lstate.file_position + 1);
		}
	}
	if (lstate.bind.filename_column != DConstants::INVALID_INDEX) {
		for (idx_t c = 0; c < out_cols; c++) {
			if (lstate.column_ids[c] == lstate.bind.filename_column) {
				// The missing-column mask must not survive into a filename
				// constant, especially when downstream storage flattens it.
				FlatVector::ValidityMutable(*tmp[c]).SetAllValid(STANDARD_VECTOR_SIZE);
				tmp[c]->Reference(Value(lstate.bind.dictionary_schema ? lstate.bind.paths[lstate.file_position]
				                                                      : lstate.bind.files[lstate.file_position].path),
				                  count_t(count));
			}
		}
	}
	for (idx_t c = 0; c < out_cols; c++) {
		auto col_id = lstate.column_ids[c];
		if (col_id == COLUMN_IDENTIFIER_ROW_ID || col_id == COLUMN_IDENTIFIER_EMPTY) {
			continue;
		}
		VectorOperations::Cast(context, *tmp[c], output.data[c], count);
	}
	output.SetCardinality(count);
}

// File-based progress avoids an extra row-count pass and any read-ahead.
// Immutable bind data and the atomic counter are safe for concurrent polling.
static double MmcifScanProgress(ClientContext &context, const FunctionData *bind_data,
                                const GlobalTableFunctionState *global_state) {
	if (!global_state) {
		return 0.0;
	}
	auto &bind = bind_data->Cast<MmcifBindData>();
	auto &state = global_state->Cast<MmcifGlobalState>();
	auto total = bind.dictionary_schema ? bind.paths.size() : (bind.files.empty() ? idx_t(1) : bind.files.size());
	return total ? 100.0 * static_cast<double>(state.completed_files.load()) / static_cast<double>(total) : 100.0;
}

// Only singleton metadata supplies a numeric row estimate. Multi-row-allowed
// and unknown categories have no dictionary-derived count.
static optional_idx MmcifDictionaryRowEstimate(const string &category) {
	return MmcifCategoryMetadata::IsSingleRow(category) ? optional_idx(1) : optional_idx();
}

static optional_idx MmcifCategoryRowEstimate(const MmcifReader &reader, idx_t category) {
	auto known = reader.GetKnownRowCount(category);
	return known.IsValid() ? known : MmcifDictionaryRowEstimate(reader.GetCategoryName(category));
}

// Prefer already-known counts, then dictionary estimates. Retain the existing
// one-row-per-file fallback when neither is available. Never open a file or
// count an uncached loop for planning, and never assert a maximum cardinality:
// permissive scans and writable attachments can exceed dictionary row limits.
static unique_ptr<NodeStatistics> MmcifScanCardinality(ClientContext &context, const FunctionData *bind_data) {
	auto &bind = bind_data->Cast<MmcifBindData>();
	idx_t rows = 0;
	if (bind.write_category) {
		rows = bind.write_category->rows.size();
	} else if (bind.dictionary_schema) {
		auto estimate = MmcifDictionaryRowEstimate(bind.table_name);
		rows = bind.paths.size() * (estimate.IsValid() ? estimate.GetIndex() : idx_t(1));
	} else if (!bind.files.empty()) {
		for (auto &file : bind.files) {
			auto estimate = MmcifCategoryRowEstimate(*file.reader, file.category);
			rows += estimate.IsValid() ? estimate.GetIndex() : idx_t(1);
		}
	} else if (bind.reader) {
		auto estimate = MmcifCategoryRowEstimate(*bind.reader, bind.category);
		rows = estimate.IsValid() ? estimate.GetIndex() : idx_t(1);
	} else {
		rows = 1;
	}
	return make_uniq<NodeStatistics>(rows);
}

// A file is a monotonically increasing batch for each worker. DuckDB can
// merge batches in input order when insertion-order preservation is requested.
static OperatorPartitionData MmcifScanPartition(ClientContext &context, TableFunctionGetPartitionInput &input) {
	return OperatorPartitionData(input.local_state->Cast<MmcifLocalState>().file_position);
}

TableFunction MmcifScanFunction() {
	TableFunction result("mmcif_scan", {LogicalType::VARCHAR, LogicalType::VARCHAR}, MmcifScan, MmcifBind,
	                     MmcifInitGlobal, MmcifInitLocal);
	result.get_partition_data = MmcifScanPartition;
	result.projection_pushdown = true;
	result.table_scan_progress = MmcifScanProgress;
	result.cardinality = MmcifScanCardinality;
	result.GetSignature().WithTypedKwargs("options", [](TypedKwargs &options) {
		options.Add("data_block", LogicalType::VARCHAR).Add("column_source", LogicalType::VARCHAR);
	});
	return result;
}

// ---------------------------------------------------------------------------
// Metadata table functions (global): mmcif_tables(file),
// mmcif_columns(file), and mmcif_relationships(file), filtered to categories
// present in the file.
// ---------------------------------------------------------------------------

struct MmcifMetaBindData : public FunctionData {
	std::vector<std::vector<Value>> rows;

	unique_ptr<FunctionData> Copy() const override {
		return make_uniq<MmcifMetaBindData>(*this);
	}
	bool Equals(const FunctionData &other) const override {
		return false;
	}
};

struct MmcifMetaGlobalState : public GlobalTableFunctionState {
	explicit MmcifMetaGlobalState(const vector<column_t> &column_ids_p) : column_ids(column_ids_p) {
	}
	vector<column_t> column_ids;
	idx_t position = 0;

	idx_t MaxThreads() const override {
		return 1;
	}
};

static unique_ptr<GlobalTableFunctionState> MmcifMetaInitGlobal(ClientContext &context, TableFunctionInitInput &input) {
	return make_uniq<MmcifMetaGlobalState>(input.column_ids);
}

static void MmcifMetaScan(ClientContext &context, TableFunctionInput &data, DataChunk &output) {
	auto &gstate = data.global_state->Cast<MmcifMetaGlobalState>();
	auto &rows = data.bind_data->Cast<MmcifMetaBindData>().rows;
	idx_t count = 0;
	for (; gstate.position < rows.size() && count < STANDARD_VECTOR_SIZE; gstate.position++, count++) {
		for (idx_t c = 0; c < output.ColumnCount(); c++) {
			output.data[c].SetValue(count, rows[gstate.position][gstate.column_ids[c]]);
		}
	}
	output.SetCardinality(count);
}

// mmcif_blocks(file): names in file order, without the data_ prefix.
static unique_ptr<FunctionData> MmcifBlocksBind(ClientContext &context, TableFunctionBindInput &input,
                                                vector<LogicalType> &return_types, vector<Identifier> &names) {
	auto result = make_uniq<MmcifMetaBindData>();
	auto reader = MmcifReader::Load(input.inputs[0].GetValue<string>(), &context);
	for (auto &name : reader->GetDataBlockNames()) {
		result->rows.push_back({Value(name)});
	}
	names = {"block_name"};
	return_types = {LogicalType::VARCHAR};
	return std::move(result);
}

// mmcif_tables(file): present categories with offline dictionary metadata
static unique_ptr<FunctionData> MmcifTablesBind(ClientContext &context, TableFunctionBindInput &input,
                                                vector<LogicalType> &return_types, vector<Identifier> &names) {
	auto file_name = input.inputs[0].GetValue<string>();
	auto result = make_uniq<MmcifMetaBindData>();
	auto reader = MmcifReader::Load(file_name, &context, MmcifDataBlock(input).get());
	for (idx_t i = 0; i < reader->CategoryCount(); i++) {
		auto category = reader->GetCategoryName(i);
		auto metadata = MmcifCategoryMetadata::Lookup(category);
		result->rows.push_back({Value(category), Value(DictionaryIndex::GetCategoryUrl(category)),
		                        Value::BIGINT(NumericCast<int64_t>(reader->GetColumns(i).size())),
		                        metadata.is_single_row, metadata.description, metadata.category_groups,
		                        metadata.is_mandatory});
	}
	names = {"table_name",  "comment",         "column_count", "is_single_row",
	         "description", "category_groups", "is_mandatory"};
	return_types = {LogicalType::VARCHAR, LogicalType::VARCHAR, LogicalType::BIGINT,
	                LogicalType::BOOLEAN, LogicalType::VARCHAR, LogicalType::LIST(LogicalType::VARCHAR),
	                LogicalType::BOOLEAN};
	return std::move(result);
}

// mmcif_columns(file): table_name, column_name, column_index, comment, data_type
static unique_ptr<FunctionData> MmcifColumnsBind(ClientContext &context, TableFunctionBindInput &input,
                                                 vector<LogicalType> &return_types, vector<Identifier> &names) {
	auto file_name = input.inputs[0].GetValue<string>();
	auto result = make_uniq<MmcifMetaBindData>();
	auto reader = MmcifReader::Load(file_name, &context, MmcifDataBlock(input).get());
	for (idx_t i = 0; i < reader->CategoryCount(); i++) {
		auto category = reader->GetCategoryName(i);
		auto columns = reader->GetColumns(i);
		for (idx_t column_index = 0; column_index < columns.size(); column_index++) {
			auto &col = columns[column_index];
			auto type = DictionaryIndex::LookupType(category, col);
			vector<Value> row = {Value(category), Value(col), Value::INTEGER(NumericCast<int32_t>(column_index + 1)),
			                     Value(DictionaryIndex::GetItemUrl(category, col)), Value(type.ToString())};
			result->rows.push_back(std::move(row));
		}
	}
	names = {"table_name", "column_name", "column_index", "comment", "data_type"};
	return_types = {LogicalType::VARCHAR, LogicalType::VARCHAR, LogicalType::INTEGER, LogicalType::VARCHAR,
	                LogicalType::VARCHAR};
	return std::move(result);
}

// mmcif_relationships(file): parent_table, parent_column, child_table, child_column
static unique_ptr<FunctionData> MmcifRelationshipsBind(ClientContext &context, TableFunctionBindInput &input,
                                                       vector<LogicalType> &return_types, vector<Identifier> &names) {
	auto file_name = input.inputs[0].GetValue<string>();
	auto result = make_uniq<MmcifMetaBindData>();
	auto categories = MmcifReader::Load(file_name, &context, MmcifDataBlock(input).get())->GetCategoryNames();
	case_insensitive_set_t present(categories.begin(), categories.end());
	for (auto &rel : DictionaryIndex::GetRelationships()) {
		if (present.find(rel.parent_category) != present.end() && present.find(rel.child_category) != present.end()) {
			vector<Value> row = {Value(rel.parent_category), Value(rel.parent_item), Value(rel.child_category),
			                     Value(rel.child_item)};
			result->rows.push_back(std::move(row));
		}
	}
	names = {"parent_table", "parent_column", "child_table", "child_column"};
	return_types = vector<LogicalType>(4, LogicalType::VARCHAR);
	return std::move(result);
}

// Attach a FunctionDescription to a table function so its purpose, parameter
// names, examples and category are discoverable through duckdb_functions().
static void MmcifRegisterDescribed(ExtensionLoader &loader, TableFunction function, vector<string> parameter_names,
                                   string description, vector<string> examples) {
	if (function.name != "mmcif_blocks") {
		if (function.name != "mmcif_scan") {
			function.GetSignature().WithTypedKwargs(
			    "options", [](TypedKwargs &options) { options.Add("data_block", LogicalType::VARCHAR); });
		}
		parameter_names.push_back("data_block");
		description += " Select a block with data_block := 'name'; defaults to the first block.";
	}
	if (function.name == "mmcif_scan") {
		parameter_names.push_back("column_source");
		description += " Use column_source := 'dictionary' (default) for all bundled category columns and lazy "
		               "parallel readers capped by threads. Missing items are typed NULLs and absent known categories "
		               "yield no rows. Unknown categories or items in the requested category error; use column_source "
		               ":= 'files' to discover the column union from input files and include custom items.";
	}
	for (idx_t i = 0; i < function.GetSignature().GetPositionalParameterCount(); i++) {
		function.GetSignature().GetParameter(i).SetName(Identifier(parameter_names[i]));
	}
	FunctionDescription desc;
	desc.parameter_names = std::move(parameter_names);
	desc.description = std::move(description);
	desc.examples = std::move(examples);
	desc.categories = {"mmcif"};
	CreateTableFunctionInfo info(function.name == "mmcif_scan" ? MultiFileReader::CreateFunctionSet(std::move(function))
	                                                           : TableFunctionSet(std::move(function)));
	info.on_conflict = OnCreateConflict::ALTER_ON_CONFLICT;
	for (auto &overload : info.functions.functions) {
		desc.parameter_types.clear();
		for (auto &parameter : overload->GetSignature().GetParameters()) {
			if (!parameter.IsVariadic()) {
				desc.parameter_types.push_back(parameter.GetType());
			}
		}
		info.descriptions.push_back(desc);
	}
	loader.RegisterFunction(std::move(info));
}

void MmcifRegisterTableFunctions(ExtensionLoader &loader) {
	TableFunction mmcif_blocks("mmcif_blocks", {LogicalType::VARCHAR}, MmcifMetaScan, MmcifBlocksBind,
	                           MmcifMetaInitGlobal);
	mmcif_blocks.projection_pushdown = true;
	MmcifRegisterDescribed(loader, std::move(mmcif_blocks), {"file"},
	                       "List data block names in file order, without the data_ prefix.",
	                       {"SELECT * FROM mmcif_blocks('structures.cif');"});

	// mmcif_scan(files, category): scan one category across files as a table.
	MmcifRegisterDescribed(
	    loader, MmcifScanFunction(), {"files", "category"},
	    "Scan one mmCIF category from a file path, glob, or list of paths/globs. Plain CIF and gzip inputs are "
	    "supported. Multiple matched files add a filename column containing the concrete source path.",
	    {"SELECT * FROM mmcif_scan('https://files.rcsb.org/download/1AMB.cif.gz', 'atom_site');",
	     "SELECT count(*) FROM mmcif_scan('structures/**/*.cif.gz', 'atom_site');"});

	// mmcif_tables(file): one row per category with its dictionary page and column count.
	TableFunction mmcif_tables("mmcif_tables", {LogicalType::VARCHAR}, MmcifMetaScan, MmcifTablesBind,
	                           MmcifMetaInitGlobal);
	mmcif_tables.projection_pushdown = true;
	MmcifRegisterDescribed(loader, std::move(mmcif_tables), {"file"},
	                       "List the categories in an mmCIF file with their dictionary documentation links and "
	                       "column counts, single-row constraints, descriptions, category groups and mandatory flags. "
	                       "Dictionary metadata is independent of observed rows; unavailable metadata is NULL.",
	                       {"SELECT * FROM mmcif_tables('https://files.rcsb.org/download/1AMB.cif.gz');"});

	// mmcif_columns(file): one row per (category, column) with its inferred type.
	TableFunction mmcif_columns("mmcif_columns", {LogicalType::VARCHAR}, MmcifMetaScan, MmcifColumnsBind,
	                            MmcifMetaInitGlobal);
	mmcif_columns.projection_pushdown = true;
	MmcifRegisterDescribed(loader, std::move(mmcif_columns), {"file"},
	                       "List the categories and columns in an mmCIF file, with their dictionary documentation "
	                       "links and inferred types.",
	                       {"SELECT * FROM mmcif_columns('https://files.rcsb.org/download/1AMB.cif.gz');"});

	// mmcif_relationships(file): parent/child (table, column) key pairs.
	TableFunction mmcif_relationships("mmcif_relationships", {LogicalType::VARCHAR}, MmcifMetaScan,
	                                  MmcifRelationshipsBind, MmcifMetaInitGlobal);
	mmcif_relationships.projection_pushdown = true;
	MmcifRegisterDescribed(loader, std::move(mmcif_relationships), {"file"},
	                       "List the parent/child key relationships between the categories in an mmCIF file, each side "
	                       "as a (table, column) pair.",
	                       {"SELECT * FROM mmcif_relationships('https://files.rcsb.org/download/1AMB.cif.gz');"});
}

} // namespace duckdb
