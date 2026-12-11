//! What the ancestor, method, and definition builders of one environment have built, kept
//! where every worker thread reads it: `steep check`'s workers build the same definitions of
//! the same environment, and a definition does not change once built.
//!
//! A builder keeps its own table of what it read in front of a store (`Cache`), so a lookup
//! takes no lock once a thread has read a name, and it decides what goes into the store:
//! a definition that drew a fresh type variable name stays with its builder, since the
//! names it drew depend on the order that builder's work asked for definitions.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::ast::TypeName;
use super::definition::Definition;
use super::methods::Methods;

/// One kind of value by type name, shared by threads.
pub struct Shelf<V> {
    table: Mutex<HashMap<TypeName, Arc<V>>>,
}

impl<V> Default for Shelf<V> {
    fn default() -> Shelf<V> {
        Shelf {
            table: Mutex::default(),
        }
    }
}

impl<V> Shelf<V> {
    fn get(&self, name: &TypeName) -> Option<Arc<V>> {
        self.lock().get(name).cloned()
    }

    /// Keeps `value` unless another thread kept one first, and answers the one kept, so
    /// every thread reads the same value.
    fn put(&self, name: TypeName, value: Arc<V>) -> Arc<V> {
        self.lock().entry(name).or_insert(value).clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<TypeName, Arc<V>>> {
        self.table.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A builder's table of one kind of value, in front of a shelf when the builder has one.
pub struct Cache<'s, V> {
    /// Each value with whether it stays with this builder (`own`).
    local: RefCell<HashMap<TypeName, (Arc<V>, bool)>>,
    shelf: Option<&'s Shelf<V>>,
}

impl<'s, V> Cache<'s, V> {
    pub fn new(shelf: Option<&'s Shelf<V>>) -> Cache<'s, V> {
        Cache {
            local: RefCell::default(),
            shelf,
        }
    }

    /// The value of `name`, and whether it is one this builder keeps to itself.
    pub fn get_marked(&self, name: &TypeName) -> Option<(Arc<V>, bool)> {
        if let Some(found) = self.local.borrow().get(name) {
            return Some(found.clone());
        }
        let found = self.shelf?.get(name)?;
        self.local
            .borrow_mut()
            .insert(name.clone(), (found.clone(), false));
        Some((found, false))
    }

    pub fn get(&self, name: &TypeName) -> Option<Arc<V>> {
        self.get_marked(name).map(|(v, _)| v)
    }

    /// Keeps `value`, on the shelf too unless it is `own`, and answers the value kept.
    pub fn put_marked(&self, name: TypeName, value: Arc<V>, own: bool) -> Arc<V> {
        let value = match self.shelf {
            Some(shelf) if !own => shelf.put(name.clone(), value),
            _ => value,
        };
        self.local
            .borrow_mut()
            .insert(name, (value.clone(), own));
        value
    }

    pub fn put(&self, name: TypeName, value: Arc<V>) -> Arc<V> {
        self.put_marked(name, value, false)
    }
}

/// The shelves of one environment's `AncestorBuilder`.
#[derive(Default)]
pub struct AncestorShelves {
    pub one_instance: Shelf<super::ancestors::OneAncestors>,
    pub instance: Shelf<super::definition::InstanceAncestors>,
    pub one_singleton: Shelf<super::ancestors::OneAncestors>,
    pub singleton: Shelf<super::definition::SingletonAncestors>,
    pub one_interface: Shelf<super::ancestors::OneAncestors>,
    pub interface: Shelf<super::definition::InstanceAncestors>,
}

/// The shelves of one environment's `MethodBuilder`.
#[derive(Default)]
pub struct MethodShelves {
    pub instance: Shelf<Methods>,
    pub singleton: Shelf<Methods>,
    pub interface: Shelf<Methods>,
}

/// Everything the builders of one environment share: hand it to `DefinitionBuilder::shared`
/// with that environment only.
#[derive(Default)]
pub struct DefinitionStore {
    pub ancestors: AncestorShelves,
    pub methods: MethodShelves,
    pub instance: Shelf<Definition>,
    pub singleton: Shelf<Definition>,
    pub singleton0: Shelf<Definition>,
    pub interface: Shelf<Definition>,
}

const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<DefinitionStore>()
};
