//! C interface of the `mmcif` crate, for the DuckDB extension. The declarations
//! are in `include/mmcif_ffi.h`.

// The next step uses it. This keeps it in the library now, so that the build of
// each platform is tested with it.
use mmcif as _;

/// Changes when a function in the header changes.
const ABI_VERSION: u32 = 1;

/// Returns the version of the interface that this library has.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_abi_version() -> u32 {
    ABI_VERSION
}
