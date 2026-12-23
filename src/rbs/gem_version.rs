//! Which release of the rbs gem scarp follows, where 4.3 and 4.4 answer differently.
//!
//! Steep 2.2 runs on either, and the two disagree on a few errors and on what `Class.new` in the
//! core signatures means. The gem whose signatures scarp reads is the one Steep would run on, so
//! its version decides.
//!
//! The boundary: one process reads the signatures of one rbs gem, so the answer is one value.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

static IS_4_4: AtomicBool = AtomicBool::new(false);

/// Follows the gem in `rbs_dir`. A directory with signatures alone names no version, and is read
/// as 4.3.
pub(super) fn follow(rbs_dir: &Path) {
    let text = std::fs::read_to_string(rbs_dir.join("lib/rbs/version.rb")).unwrap_or_default();
    IS_4_4.store(text.contains("VERSION = \"4.4."), Ordering::Relaxed);
}

/// Whether the gem is 4.4.
pub(super) fn is_4_4() -> bool {
    IS_4_4.load(Ordering::Relaxed)
}
