// C interface of the Rust crate mmcif. The functions are in ../src/lib.rs.

#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Keep the same as ABI_VERSION in ../src/lib.rs.
#define MMCIF_FFI_ABI_VERSION 1

uint32_t mmcif_ffi_abi_version(void);

#ifdef __cplusplus
}
#endif
