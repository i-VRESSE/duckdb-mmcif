/// Why a file cannot be read or changed.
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
    /// No CIF file can hold a value: it needs a text field, and one of its lines
    /// starts with `;`, which ends a text field.
    #[error("cannot write value of '{0}' - a text field cannot contain a line starting with ';'")]
    InvalidValue(String),
    /// The file has no place for a value, for example in an incomplete last row.
    #[error("cannot change '{0}' - the item has no position in the source file")]
    NoPosition(String),
    /// Two changes are at the same place in the file.
    #[error("the changes overlap in the source file")]
    OverlappingChanges,
}
