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
/// (as given, `None` where Steep holds `nil`), and the upper bounds of the
/// relation's variables, by name.
pub type CacheKey = (
    Relation<Ty>,
    Option<Ty>,
    Option<Ty>,
    Option<Ty>,
    Vec<(String, Ty)>,
);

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
