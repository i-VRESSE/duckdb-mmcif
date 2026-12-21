/// Why a file cannot be read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The data starts like a gzip file, but it cannot be decompressed.
    #[error("cannot decompress the gzip data: {0}")]
    Gzip(#[source] std::io::Error),
    /// The file has no data block with this name.
    #[error("data block '{0}' not present in file")]
    BlockNotFound(String),
    /// More than one data block has this name.
    #[error("data block '{0}' is ambiguous")]
    AmbiguousBlock(String),
}
