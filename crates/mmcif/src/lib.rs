#![doc = include_str!("../README.md")]

mod dictionary;
mod error;
mod index;
mod tokenizer;

pub use dictionary::{CategoryInfo, Dictionary, ItemType, Relationship};
pub use error::Error;
pub use index::{Category, Index, Rows};
pub use tokenizer::{Token, Tokenizer};
