//! The pieces Steep's TypeConstruction stands on (`type_inference/`): the
//! context of a node, variable and constant environments, method and block
//! parameters, call arguments, multiple assignment, `case`/`when`, the
//! logic that narrows types on a test, and call records.
//!
//! The boundary: each file follows one Ruby file of Steep 2.2.0. What
//! needs TypeConstruction itself (typing a node, a branch) is reached
//! through the `Construction` trait in `logic_type_interpreter`, so these
//! files do not depend on the port of TypeConstruction.

pub mod block_params;
pub mod case_when;
pub mod constant_env;
pub mod context;
pub mod logic_type_interpreter;
pub mod method_call;
pub mod method_params;
pub mod multiple_assignment;
pub mod node_arena;
pub mod node_key;
pub mod send_args;
pub mod type_env;
pub mod type_env_builder;
