//! RBS: the tree of a signature file, read through the official parser.

pub mod ast;
pub mod convert;
pub mod dump;

pub use convert::{ParseError, parse_signature, parse_signature_in};
