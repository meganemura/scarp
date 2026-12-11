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

use super::{Subtyping, type_check_with_cache, type_check_with_cursors};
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
                    // The context under a cursor comes from a second check with the cursors,
                    // as it does from Steep, where each cursor is a check of its own. It starts
                    // from the counter this check started from and a cache of its own, and puts
                    // the counter back, so the files after it name their fresh variables as
                    // `steep check` does.
                    let mut contexts_at = |cursors: &[usize]| {
                        let after = crate::types::Ty::swap_fresh_counter(counter);
                        let mut own = Cache::default();
                        let t = type_check_with_cursors(
                            source,
                            &sub,
                            constant_resolver,
                            cursors.to_vec(),
                            &mut own,
                        );
                        let cursor = t.cursor_context();
                        let contexts = (0..cursors.len())
                            .map(|i| {
                                cursor
                                    .context_of(i)
                                    .map(|c| crate::json_output::ContextInfo::of(&c))
                            })
                            .collect();
                        crate::types::Ty::swap_fresh_counter(after);
                        contexts
                    };
                    crate::json_output::attach_facts(
                        &mut errors,
                        source.node.as_deref(),
                        &typing,
                        &mut contexts_at,
                    );
                }
                if crate::json_facts::recording() {
                    crate::json_facts::hand_over_typing(crate::json_facts::typing_facts(
                        source.node.as_deref(),
                        &typing,
                        crate::json_facts::call_sites(),
                    ));
                }
                errors
            }))
            .ok()
        })
    }
}
