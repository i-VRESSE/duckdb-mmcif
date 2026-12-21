#pragma once

#include "duckdb/common/string.hpp"
#include "duckdb/common/types/value.hpp"

namespace duckdb {

// Offline dictionary metadata; independent of the categories/rows in a file.
// A field is NULL if the dictionary does not have it.
struct MmcifCategoryMetadata {
	Value is_single_row = Value(LogicalType::BOOLEAN);
	Value description = Value(LogicalType::VARCHAR);
	Value category_groups = Value(LogicalType::LIST(LogicalType::VARCHAR));
	Value is_mandatory = Value(LogicalType::BOOLEAN);

	static MmcifCategoryMetadata Lookup(const string &category);
	// Only is_single_row, for the planner. False if it is unknown.
	static bool IsSingleRow(const string &category);
};

} // namespace duckdb
