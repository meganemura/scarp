//! Scarp's own fixes of places where Steep's answer is wrong, kept apart from the code that
//! follows Steep.
//!
//! Scarp follows Steep by default, even where Steep is wrong, because Steep is the specification.
//! One flag (`FLAG`) turns every fix on together, so a tool that wants the fixed answers asks for
//! them once and gets each fix as it is added. A fix that Steep makes itself later stays harmless
//! to ask for: the flag keeps being accepted, and the fix gives the answer Steep then gives. Each
//! fix lives in its own module here and names the Steep behavior it corrects.

use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) mod argument_shapes;
pub(crate) mod whole_overloads;

/// The flag of `scarp check` that turns the fixes on.
pub const FLAG: &str = "--with-fixes";

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turns the fixes on or off for one run.
pub(crate) fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed)
}

/// Whether the fixes are on in this run.
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}
