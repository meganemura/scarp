
//! A rightward assignment to a single local always binds the whole value.
//! A nested pattern can instead bind only part of it, so it stays with Steep.
use std::sync::atomic::{AtomicBool, Ordering};

pub const FLAG: &str = "--pattern-writes";
static ENABLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed)
}

pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}
