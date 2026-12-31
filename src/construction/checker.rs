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
use crate::types::Ty;
use crate::types::subtyping::Constraints;
use crate::types::subtyping::cache::Cache;
use crate::types::subtyping::relation::Relation;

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
                crate::narrow_values::read(source.node.as_deref(), &source.text);
                let mut typing =
                    type_check_with_cache(source, &sub, constant_resolver, None, cache);
                let mut errors = typing.errors().clone();
                let root = source.node.as_deref();
                let mut settled = std::rc::Rc::new(crate::every_overload::Settled::default());
                if crate::every_overload::enabled()
                    && let Some(root) = root
                {
                    // As with the cursors below: a cache and a counter of its own.
                    let after = crate::types::Ty::swap_fresh_counter(counter);
                    let mut own = Cache::default();
                    let mut check = crate::types::subtyping::check::Check::new(hierarchy);
                    settled = std::rc::Rc::new(crate::every_overload::leave_out(
                        &mut errors,
                        root,
                        &source.text,
                        &mut || {
                            type_check_with_cache(source, &sub, constant_resolver, None, &mut own)
                                .errors()
                                .clone()
                        },
                        &mut |a, b| one_value_fits(&mut check, a, b),
                    ));
                    // What the document says of the calls goes with the refusals it lists.
                    if !settled.is_empty() {
                        crate::types::Ty::swap_fresh_counter(counter);
                        let mut own = Cache::default();
                        typing = settled.typing(|| {
                            type_check_with_cache(source, &sub, constant_resolver, None, &mut own)
                        });
                        crate::every_overload::Settled::reword(&mut errors, &typing.errors());
                    }
                    crate::types::Ty::swap_fresh_counter(after);
                }
                let mut facts = crate::json_facts::recording().then(|| {
                    crate::json_facts::typing_facts(root, &typing, crate::json_facts::call_sites())
                });
                if crate::json_output::recording() {
                    let nodes = crate::json_output::NodeIndex::new(root, &errors);
                    let mut cursors = crate::json_output::diagnostic_cursors(&errors, &nodes);
                    if let Some(f) = &facts {
                        cursors.extend(f.cursors());
                    }
                    cursors.sort_unstable();
                    cursors.dedup();
                    // The context under a cursor comes from a second check with the cursors,
                    // as it does from Steep, where each cursor is a check of its own. Every
                    // cursor of the file goes into one check. It starts from the counter this
                    // check started from and a cache of its own, and puts the counter back, so
                    // the files after it name their fresh variables as `steep check` does.
                    let mut contexts = Vec::new();
                    if !cursors.is_empty() {
                        let after = crate::types::Ty::swap_fresh_counter(counter);
                        let mut own = Cache::default();
                        let t = settled.typing(|| {
                            type_check_with_cursors(
                                source,
                                &sub,
                                constant_resolver,
                                cursors.clone(),
                                &mut own,
                            )
                        });
                        let cursor = t.cursor_context();
                        contexts = (0..cursors.len()).map(|i| cursor.context_of(i)).collect();
                        crate::types::Ty::swap_fresh_counter(after);
                    }
                    let context_at = |pos: usize| {
                        let i = cursors.binary_search(&pos).ok()?;
                        contexts.get(i).cloned().flatten()
                    };
                    crate::json_output::attach_facts(&mut errors, &nodes, &typing, &|pos| {
                        context_at(pos).map(|c| crate::json_output::ContextInfo::of(&c))
                    });
                    if let Some(f) = &mut facts {
                        f.answer(&context_at, hierarchy.env);
                    }
                }
                if let Some(f) = facts {
                    crate::json_facts::hand_over_typing(f);
                }
                errors
            }))
            .ok()
        })
    }
}

/// Whether some member of one type is of some member of the other, so one value can have both.
fn one_value_fits(check: &mut crate::types::subtyping::check::Check<'_>, a: &Ty, b: &Ty) -> bool {
    let members = |ty: &Ty| match ty {
        Ty::Union(arms) => arms.to_vec(),
        _ => vec![ty.clone()],
    };
    let mut below = |sub: &Ty, sup: &Ty| {
        check
            .check(
                Relation::new(sub.clone(), sup.clone()),
                &mut Constraints::empty(),
                Ty::SelfType,
                None,
                None,
            )
            .success()
    };
    let others = members(b);
    members(a)
        .iter()
        .any(|x| others.iter().any(|y| below(x, y) || below(y, x)))
}
