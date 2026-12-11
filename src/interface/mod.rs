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

/// What Steep's `synthesize` rescues: an exception raised while a node is
/// typed, which becomes an `UnexpectedError` on that node. The checker
/// raises it with `resume_unwind`, which skips the panic hook, so an
/// expected error prints nothing.
pub struct Unexpected {
    pub message: String,
    pub class: String,
}

impl Unexpected {
    /// An RBS error as Steep sees it: its message with the location's
    /// file as the environment loaded it, and its class.
    pub fn of_rbs(
        error: &crate::rbs::errors::RbsError,
        env: &crate::rbs::env::Environment,
    ) -> Unexpected {
        let mut message = error.message(env);
        if let Some(l) = error.location() {
            let short = crate::rbs::errors::location_to_s(&l, env);
            if let Some(rest) = message.strip_prefix(&short) {
                let f = env.file(l.file as crate::rbs::env::FileId);
                let idx = f.line_index();
                let (sl, sc) = idx.line_col(l.start);
                let (el, ec) = idx.line_col(l.end);
                message = format!("{}:{sl}:{sc}...{el}:{ec}{rest}", f.path.display());
            }
        }
        Unexpected {
            message,
            class: error.class_name().to_string(),
        }
    }

    pub fn raise(self) -> ! {
        std::panic::resume_unwind(Box::new(self))
    }
}
