//! `--narrow-ivars`: a test of an instance variable, or a write of one, narrows it, as it narrows a
//! local.
//!
//! Steep keeps an instance variable at its declared type at every read, so `@user.name` is refused
//! for the nil of `User?` right behind `return unless @user`. This is no fix of Steep
//! (`crate::fixes`), which chose it since another method may write the variable: it is an answer
//! of Scarp's own, and a run without `FLAG` reports what Steep reports.
//!
//! With the flag a variable is narrowed from a test or a write up to the first code that may write
//! it again. `writes` reads every Ruby file of the project for that: which variables a method may
//! write, itself or through the methods it calls. A narrowing only takes nil and false out of the
//! declared type, or leaves the class a test asked for. The branch where the variable is nil keeps
//! the declared type.
//!
//! What it takes for granted is in `docs/narrow-ivars.md`.
//!
//! The boundary: this file holds the flag and what the check of one file has seen of the writes so
//! far. The narrowed types are in `TypeEnv`.

pub mod flow;
pub mod writes;

use std::sync::atomic::{AtomicBool, Ordering};

/// The flag of `scarp check` that turns the narrowing on.
pub const FLAG: &str = "--narrow-ivars";

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turns the narrowing on or off for one run.
pub(crate) fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed)
}

/// Whether the narrowing is on in this run.
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}
