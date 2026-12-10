//! Steep's own type layer, ported: the types Steep checks with
//! (`Steep::AST::Types`), the factory that builds them from RBS, method
//! types and their parts (`Steep::Interface`), and the subtyping relation
//! (`Steep::Subtyping`).
//!
//! The boundary: declarations come in only through `Hierarchy`, which the
//! environment implements. Each file follows one Ruby file of Steep 2.1.0,
//! so a disagreement with Steep points at one place.

pub mod block;
pub mod builtin;
pub mod debug;
pub mod declared;
pub mod factory;
pub mod function;
pub mod hierarchy;
pub mod inspect;
pub mod method_type;
pub mod shape;
pub mod substitution;
pub mod subtyping;
pub mod ty;
pub mod type_param;

pub use block::Block;
pub use factory::Factory;
pub use function::{Function, KeywordParams, Params, PositionalParam};
pub use hierarchy::{Ancestor, Hierarchy, OneAncestors};
pub use method_type::MethodType;
pub use shape::{BuilderConfig, Entry, MethodOverload, Methods, Shape};
pub use substitution::Substitution;
pub use ty::{FreeVar, FreeVars, Lit, Logic, NameKind, Proc, Record, Ty};
pub use type_param::TypeParam;
