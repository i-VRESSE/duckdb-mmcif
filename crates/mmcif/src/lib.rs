#![doc = include_str!("../README.md")]

mod dictionary;
mod document;
mod error;
mod index;
mod tokenizer;

pub use dictionary::{CategoryInfo, Dictionary, ItemType, Relationship};
pub use document::{Document, Table, TableMut};
pub use error::Error;
pub use index::{Category, Cursor, Index, Rows};
pub use tokenizer::{Token, Tokenizer};
