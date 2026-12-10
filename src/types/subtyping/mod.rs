//! `Steep::Subtyping`: the subtyping relation between Steep's types, with
//! the constraints it collects on unknown type variables.
//!
//! The boundary: class hierarchies, alias bodies, and method sets come
//! through `Hierarchy`; nothing here reads an environment.

pub mod cache;
pub mod check;
pub mod constraints;
pub mod relation;
pub mod result;
pub mod variable_variance;

pub use check::Check;
pub use constraints::{Constraints, UnsatisfiableConstraint};
pub use relation::{Operand, Relation};
pub use result::{CheckResult, FailureError, Res};
pub use variable_variance::VariableVariance;
