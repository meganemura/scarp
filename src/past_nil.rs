//! What a call gives past the nil that it is refused for.
//!
//! Steep refuses `user.name` where `user` may be nil, and types the call as untyped, so nothing
//! that hangs on it is checked. The call can end in two ways, though: on nil it raises, and on the
//! other classes it gives what their method gives. With `FLAG` the refusal stays, and the call has
//! that second type.
//!
//! It holds where the method is missing on nil alone. Where another class of the receiver lacks the
//! method too, the call stays untyped, as without the flag.
//!
//! The call is typed as the ordinary rule types it on the other classes, so an argument that their
//! method does not take is reported beside the nil. The rest of the code then reads the type as it
//! reads any other: `(user.die if name.nil?; name.size)` is no longer refused for the nil of `name`
//! where `die` never returns. So the diagnostics with the flag do not hold all the ones without it.

use std::sync::atomic::{AtomicBool, Ordering};

/// The flag of `scarp check` that types such a call.
pub const FLAG: &str = "--past-nil";

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turns the flag on or off for one run.
pub(crate) fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed)
}

/// Whether the flag is on in this run.
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}
