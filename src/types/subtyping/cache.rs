//! `Subtyping::Cache`: results of type relations, by the context they were
//! checked in.
//!
//! The boundary: storage only; the check decides when a cached result may
//! be used.

use std::collections::HashMap;

use super::relation::Relation;
use super::result::Res;
use crate::types::Ty;

/// The relation, the `self`, `instance`, and `class` types of the check
/// (as given, `None` where Steep holds `nil`) as their `context_id`, and the upper bounds of
/// the relation's variables, by name.
pub type CacheKey = (Relation<Ty>, ContextId, Vec<(String, Ty)>);

/// The `self`, `instance`, and `class` types of a check, as one number: a cache holds many
/// relations of each context, and a key that copied the three types took most of its size.
pub type ContextId = u32;

/// The context of no `with_context`, where all three are `nil`.
pub const NO_CONTEXT: ContextId = 0;

type Context = (Option<Ty>, Option<Ty>, Option<Ty>);

thread_local! {
    /// Every context this thread checked in, numbered from 1. One table per thread, so the
    /// caches of a thread, which `Builder#join_lazily` merges, number their contexts alike.
    static CONTEXTS: std::cell::RefCell<HashMap<Context, ContextId>> =
        std::cell::RefCell::default();
}

/// The number of the context of `self_type`, `instance_type`, and `class_type` on this thread.
pub fn context_id(
    self_type: Option<Ty>,
    instance_type: Option<Ty>,
    class_type: Option<Ty>,
) -> ContextId {
    if self_type.is_none() && instance_type.is_none() && class_type.is_none() {
        return NO_CONTEXT;
    }
    CONTEXTS.with(|c| {
        let mut c = c.borrow_mut();
        let next = c.len() as ContextId + 1;
        *c.entry((self_type, instance_type, class_type))
            .or_insert(next)
    })
}

#[derive(Default)]
pub struct Cache {
    pub subtypes: HashMap<CacheKey, Res>,
}

impl Cache {
    pub fn get(&self, key: &CacheKey) -> Option<&Res> {
        self.subtypes.get(key)
    }

    pub fn insert(&mut self, key: CacheKey, value: Res) {
        self.subtypes.insert(key, value);
    }

    pub fn no_subtype_cache(&self) -> bool {
        self.subtypes.is_empty()
    }
}
