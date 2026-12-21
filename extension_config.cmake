# This file is included by DuckDB's build system. It specifies which extension to load

# Extension from this repo
duckdb_extension_load(mmcif
    SOURCE_DIR ${CMAKE_CURRENT_LIST_DIR}
    # WASM extensions have their own link step, which needs the Rust library
    LINKED_LIBS "$<TARGET_FILE:mmcif_ffi-static>"
)

# Any extra extensions that should be built
# e.g.: duckdb_extension_load(json)