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
                let typing = type_check_with_cache(source, &sub, constant_resolver, None, cache);
                let errors = typing.errors().clone();
                errors
            }))
            .ok()
        })
    }
}
