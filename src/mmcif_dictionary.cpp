#include "mmcif_dictionary.hpp"

#include "mmcif_rust.hpp"

namespace duckdb {

LogicalType DictionaryIndex::LookupType(const string &category, const string &column) {
	switch (mmcif_ffi_dictionary_item_type(MmcifToBytes(category), MmcifToBytes(column))) {
	case MmcifFfiItemType_Float:
		return LogicalType::DOUBLE;
	case MmcifFfiItemType_Integer:
		return LogicalType::BIGINT;
	default:
		return LogicalType::VARCHAR;
	}
}

string DictionaryIndex::GetCategoryUrl(const string &category) {
	MmcifRustPtr<MmcifFfiString> url(mmcif_ffi_dictionary_category_url(MmcifToBytes(category)));
	return MmcifToString(mmcif_ffi_string_bytes(url.get()));
}

string DictionaryIndex::GetItemUrl(const string &category, const string &column) {
	MmcifRustPtr<MmcifFfiString> url(mmcif_ffi_dictionary_item_url(MmcifToBytes(category), MmcifToBytes(column)));
	return MmcifToString(mmcif_ffi_string_bytes(url.get()));
}

vector<string> DictionaryIndex::GetColumns(const string &category) {
	vector<string> columns;
	auto count = mmcif_ffi_dictionary_item_count(MmcifToBytes(category));
	for (idx_t i = 0; i < count; i++) {
		columns.push_back(MmcifToString(mmcif_ffi_dictionary_item_name(MmcifToBytes(category), i)));
	}
	return columns;
}

vector<MmcifRelationship> DictionaryIndex::GetRelationships() {
	vector<MmcifRelationship> relationships;
	auto count = mmcif_ffi_dictionary_relationship_count();
	for (idx_t i = 0; i < count; i++) {
		auto link = mmcif_ffi_dictionary_relationship(i);
		relationships.push_back({MmcifToString(link.parent_category), MmcifToString(link.parent_item),
		                         MmcifToString(link.child_category), MmcifToString(link.child_item)});
	}
	return relationships;
}

} // namespace duckdb
