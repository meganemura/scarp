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
pub mod env_cache;
pub mod errors;
mod gem_version;
pub mod gems;
pub mod loader;
pub mod methods;
mod newer_syntax;
pub mod resolver;
pub mod store;
pub mod subst;
pub mod tsort;
pub mod type_alias_dependency;
pub mod type_alias_regularity;
pub mod types;
pub mod validator;
pub mod variance;

pub use convert::{ParseError, parse_signature, parse_signature_in};
