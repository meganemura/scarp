//! RBS: the tree of a signature file, read through the official parser,
//! and the rbs gem's environment and definition layers built on it.

pub mod ancestors;
pub mod ast;
pub mod builder;
pub mod convert;
pub mod definition;
pub mod definitions_dump;
pub mod dump;
pub mod env;
pub mod errors;
pub mod loader;
pub mod methods;
pub mod resolver;
pub mod subst;
pub mod types;
pub mod variance;

pub use convert::{ParseError, parse_signature, parse_signature_in};
