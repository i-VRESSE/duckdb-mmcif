// Helpers to call the Rust crate through its C interface (mmcif_ffi.h).

#pragma once

#include "duckdb/common/string.hpp"

#include <memory>

#include "mmcif_ffi.h"

namespace duckdb {

// The result points into `text`, so use it only while `text` lives.
inline MmcifFfiBytes MmcifToBytes(const string &text) {
	return MmcifFfiBytes {reinterpret_cast<const uint8_t *>(text.data()), text.size()};
}

inline string MmcifToString(MmcifFfiBytes bytes) {
	return bytes.data ? string(reinterpret_cast<const char *>(bytes.data), bytes.len) : string();
}

// Frees what Rust allocated.
struct MmcifRustDeleter {
	void operator()(MmcifFfiString *string) const {
		mmcif_ffi_string_free(string);
	}
	void operator()(MmcifFfiError *error) const {
		mmcif_ffi_error_free(error);
	}
	void operator()(MmcifFfiIndex *index) const {
		mmcif_ffi_index_free(index);
	}
	void operator()(MmcifFfiScan *scan) const {
		mmcif_ffi_scan_free(scan);
	}
};

template <class T>
using MmcifRustPtr = std::unique_ptr<T, MmcifRustDeleter>;

// Throws the DuckDB exception for an error from Rust, and frees it. Null is no
// error.
void MmcifCheck(MmcifFfiError *error);

} // namespace duckdb
