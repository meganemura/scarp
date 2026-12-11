//! `Checker`: the type construction as the `RubyChecker` that `scarp check`
//! runs on each Ruby file of a target.
//!
//! The boundary: it builds what Steep builds once per target (the
//! subtyping and the constant resolver) and calls `type_check` per file. It
//! reads no file and filters no diagnostic; `services::type_check` does both.

use crate::interface::EnvHierarchy;
use crate::rbs::resolver::ConstantResolver;
use crate::ruby::source::Source;
use crate::services::type_check::{RubyChecker, TypeCheck};

use super::{Subtyping, type_check_with_cache};
use crate::types::subtyping::cache::Cache;

pub struct Checker;

impl RubyChecker for Checker {
    fn for_target<'a, 'e: 'a>(&'a self, hierarchy: &'a EnvHierarchy<'e>) -> TypeCheck<'a> {
        // A resolver that cannot be built is a definition error Steep raises
        // out of `type_check_file`, which rescues it and keeps no data.
        let constant_resolver = ConstantResolver::new(&hierarchy.definitions).ok();
        let sub = Subtyping::new(hierarchy);
        Box::new(move |source: &Source, cache: &mut Cache| {
            let constant_resolver = constant_resolver.as_ref()?;
            // An internal panic stands for a RuntimeError in Steep, which
            // `type_check_file` rescues into a file with no data; one bug
            // must not stop the other files.
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let counter = crate::types::Ty::swap_fresh_counter(0);
                crate::types::Ty::swap_fresh_counter(counter);
                let typing = type_check_with_cache(source, &sub, constant_resolver, None, cache);
                let mut errors = typing.errors().clone();
                if crate::json_output::recording() {
                    // The self type under a cursor comes from a second check with that cursor,
                    // as it does from Steep's. It starts from the counter this check started
                    // from and a cache of its own, and puts the counter back, so the files
                    // after it name their fresh variables as `steep check` does.
                    let mut self_type_at = |cursor: usize| {
                        let after = crate::types::Ty::swap_fresh_counter(counter);
                        let mut own = Cache::default();
                        let t = type_check_with_cache(
                            source,
                            &sub,
                            constant_resolver,
                            Some(cursor),
                            &mut own,
                        );
                        let self_type = t
                            .cursor_context()
                            .context()
                            .map(|c| c.self_type.to_string());
                        crate::types::Ty::swap_fresh_counter(after);
                        self_type
                    };
                    crate::json_output::attach_calls(
                        &mut errors,
                        source.node.as_deref(),
                        &typing,
                        &mut self_type_at,
                    );
                }
                errors
            }))
            .ok()
        })
    }
}
