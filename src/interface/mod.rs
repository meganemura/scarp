//! Steep's interface layer (`Steep::Interface::Builder`), ported: the shape
//! of every Steep type, built from the RBS environment, and the
//! `Hierarchy` that answers Steep's factory and subtyping check from that
//! environment.
//!
//! The boundary: it reads declarations through `crate::rbs` and speaks in
//! the types of `crate::types`; it checks no program.

pub mod builder;
pub mod debug;
pub mod hierarchy;

pub use builder::Builder;
pub use hierarchy::EnvHierarchy;
