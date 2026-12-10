//! The signature pipeline of Steep: loading a target's signatures
//! (`service`), validating them (`validator`), and the declarations the
//! validator's subtyping checks read (`hierarchy`).

mod hierarchy;
pub mod service;
pub mod validator;
