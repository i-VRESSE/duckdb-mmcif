#![doc = include_str!("../README.md")]

mod error;
mod index;
mod tokenizer;

pub use error::Error;
pub use index::{Category, Index, Rows};
pub use tokenizer::{Token, Tokenizer};
