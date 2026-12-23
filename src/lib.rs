//! scarp: a Ruby type checker that gives the same diagnostics as Steep.

pub mod annotation;
pub mod check;
pub mod construction;
pub mod diagnostic;
pub mod exact_joins;
pub mod expectations;
pub mod expressions;
pub mod fixes;
pub mod interface;
pub mod jobs_option;
pub mod json_facts;
pub mod json_output;
mod json_results;
pub mod json_targets;
pub mod method_name;
pub mod project;
pub mod rbs;
pub mod ruby;
pub mod serve;
pub mod services;
pub mod signature;
pub mod source;
pub mod stats;
pub mod type_inference;
pub mod types;
pub mod typing;
pub mod yaml;
