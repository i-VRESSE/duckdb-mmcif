// The bundled dictionary, which is in the Rust crate (crates/mmcif/dict). Upper
// and lower case are the same in all names given here.

#pragma once

#include "duckdb/common/string.hpp"
#include "duckdb/common/types.hpp"
#include "duckdb/common/vector.hpp"

namespace duckdb {

// The values of the child item refer to values of the parent item.
struct MmcifRelationship {
	string parent_category;
	string parent_item;
	string child_category;
	string child_item;
};

class DictionaryIndex {
public:
	// The DuckDB type of an item; unknown -> VARCHAR
	static LogicalType LookupType(const string &category, const string &column);
	// Documentation page in the defining bundled dictionary (base or extension).
	static string GetCategoryUrl(const string &category);
	// Documentation page for an item in its defining bundled dictionary.
	static string GetItemUrl(const string &category, const string &column);

	static vector<MmcifRelationship> GetRelationships();
	// Complete category item names, in stable dictionary-artifact order. Empty
	// if the category is unknown.
	static vector<string> GetColumns(const string &category);
};

} // namespace duckdb
