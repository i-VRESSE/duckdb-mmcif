#include "mmcif_category_metadata.hpp"

#include "mmcif_rust.hpp"

namespace duckdb {

static Value MmcifAnswerValue(MmcifFfiAnswer answer) {
	return answer == MmcifFfiAnswer_Unknown ? Value(LogicalType::BOOLEAN)
	                                        : Value::BOOLEAN(answer == MmcifFfiAnswer_Yes);
			}

MmcifCategoryMetadata MmcifCategoryMetadata::Lookup(const string &category) {
	auto info = mmcif_ffi_dictionary_category_info(MmcifToBytes(category));
	MmcifCategoryMetadata result;
	result.is_single_row = MmcifAnswerValue(info.is_single_row);
	result.is_mandatory = MmcifAnswerValue(info.is_mandatory);
	if (info.description.data) {
		result.description = Value(MmcifToString(info.description));
		}
	if (info.group_count > 0) {
		vector<Value> groups;
		for (idx_t i = 0; i < info.group_count; i++) {
			groups.push_back(Value(MmcifToString(mmcif_ffi_dictionary_category_group(MmcifToBytes(category), i))));
		}
		result.category_groups = Value::LIST(LogicalType::VARCHAR, std::move(groups));
	}
	return result;
}

bool MmcifCategoryMetadata::IsSingleRow(const string &category) {
	return mmcif_ffi_dictionary_category_info(MmcifToBytes(category)).is_single_row == MmcifFfiAnswer_Yes;
}

} // namespace duckdb
