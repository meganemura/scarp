//! `Steep::Interface::Shape`: the methods a type answers, each with its
//! overloads, as `Interface::Builder#shape` returns them; and the builder's
//! `Config`.
//!
//! The boundary: a shape is built by the `Hierarchy` (it needs definitions);
//! this module holds it and applies substitutions to it. Each overload
//! carries the RBS definitions it comes from (`method_defs`), which the
//! builder compares when it joins the overloads of a union.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use super::method_type::MethodType;
use super::substitution::Substitution;
use super::ty::{FreeVar, Ty};
use crate::rbs::definition::TypeDef;
use crate::rbs::env::OrderedMap;
/// `Interface::Builder::Config`.
#[derive(Clone, Debug)]
pub struct BuilderConfig {
    pub self_type: Option<Ty>,
    pub class_type: Option<Ty>,
    pub instance_type: Option<Ty>,
    /// A bound may be `None`: the variable is bound, without an upper bound.
    pub variable_bounds: Vec<(String, Option<Ty>)>,
}

impl BuilderConfig {
    pub fn empty() -> BuilderConfig {
        BuilderConfig {
            self_type: None,
            class_type: None,
            instance_type: None,
            variable_bounds: vec![],
        }
    }

    /// `subst`: replaces `self`, `class`, and `instance` with the config's.
    pub fn subst(&self) -> Option<Substitution> {
        if self.self_type.is_some() || self.class_type.is_some() || self.instance_type.is_some() {
            Some(Substitution::build(
                &[],
                Some(vec![]),
                self.instance_type.clone(),
                self.class_type.clone(),
                self.self_type.clone(),
            ))
        } else {
            None
        }
    }

    pub fn upper_bound(&self, a: &str) -> Option<&Ty> {
        self.variable_bounds
            .iter()
            .find(|(n, _)| n == a)
            .and_then(|(_, t)| t.as_ref())
    }

    /// `validate_fvs`: the name of the special type `ty` may not contain.
    pub fn invalid_free_variable(ty: &Ty) -> Option<&'static str> {
        let fvs = ty.free_variables();
        if fvs.contains(&FreeVar::SelfType) {
            Some("self")
        } else if fvs.contains(&FreeVar::Instance) {
            Some("instance")
        } else if fvs.contains(&FreeVar::Class) {
            Some("class")
        } else {
            None
        }
    }
}

/// `Shape::MethodOverload`.
#[derive(Clone, Debug)]
pub struct MethodOverload {
    pub method_type: MethodType,
    /// Sorted by location and without duplicates, as Steep's constructor
    /// leaves them; the builder does both, since it knows the file names.
    pub method_defs: Vec<Rc<TypeDef>>,
}

impl MethodOverload {
    pub fn subst(&self, s: &Substitution) -> MethodOverload {
        MethodOverload {
            method_type: self.method_type.subst(s),
            method_defs: self.method_defs.clone(),
        }
    }
}

/// Ruby's `Array#==` over `TypeDef#==`.
pub fn same_defs(a: &[Rc<TypeDef>], b: &[Rc<TypeDef>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| Rc::ptr_eq(x, y) || x.same(y))
}

impl PartialEq for MethodOverload {
    fn eq(&self, other: &MethodOverload) -> bool {
        self.method_type == other.method_type && same_defs(&self.method_defs, &other.method_defs)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub method_name: String,
    /// `None` when the builder found no method type (`has_method_type?` is false).
    pub overloads: Option<Vec<MethodOverload>>,
    pub private_method: bool,
}

impl Entry {
    pub fn method_types(&self) -> Vec<MethodType> {
        self.overloads
            .iter()
            .flatten()
            .map(|o| o.method_type.clone())
            .collect()
    }

    pub fn has_method_type(&self) -> bool {
        self.overloads.is_some()
    }

    pub fn public_method(&self) -> bool {
        !self.private_method
    }
}

impl fmt::Display for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ts: Vec<String> = self.method_types().iter().map(|t| t.to_string()).collect();
        write!(f, "{{ {} }}", ts.join(" || "))
    }
}

/// Picks between an entry already in a `Methods` and one merged in.
pub type ChooseEntry = dyn Fn(&Entry, &Entry) -> Entry;

/// What one `Methods` value has worked out from its entries: the merged
/// substitution and each entry with it applied (`@subst`,
/// `resolved_methods`). Shared by the clones of one value, which agree.
#[derive(Default, Debug)]
struct Resolved {
    subst: OnceCell<Substitution>,
    entries: RefCell<HashMap<String, Option<Entry>>>,
}

/// `Shape::Methods`: the entries as built, and the substitutions pushed on
/// them since, applied when an entry is read.
///
/// The entries are shared, not copied, between a shape and every shape
/// substituted from it: Steep's builder caches one shape per class and
/// pushes a substitution on it for every use, so a copy per use would cost
/// a copy of every method of the class.
#[derive(Clone, Default)]
pub struct Methods {
    pub substs: Vec<Substitution>,
    /// In the order the builder inserted them.
    methods: Rc<OrderedMap<String, Entry>>,
    resolved: Rc<Resolved>,
}

impl fmt::Debug for Methods {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Methods")
            .field("substs", &self.substs)
            .field("methods", &self.methods.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Methods {
    pub fn key(&self, name: &str) -> bool {
        self.raw(name).is_some_and(|e| e.has_method_type())
    }

    /// The entry as inserted, without the substitutions.
    pub fn raw(&self, name: &str) -> Option<&Entry> {
        self.methods.get(&name.to_string())
    }

    /// `[]=`.
    pub fn insert(&mut self, name: &str, entry: Entry) {
        Rc::make_mut(&mut self.methods).insert(name.to_string(), entry);
        // The clones that share the old cache keep their entries.
        self.resolved = Rc::default();
    }

    /// `[]`: the entry with the substitutions applied.
    pub fn get(&self, name: &str) -> Option<Entry> {
        if !self.key(name) {
            return None;
        }
        if let Some(e) = self.resolved.entries.borrow().get(name) {
            return e.clone();
        }
        let entry = self.raw(name)?;
        let s = self.subst();
        let resolved = Entry {
            method_name: name.to_string(),
            overloads: entry
                .overloads
                .as_ref()
                .map(|os| os.iter().map(|o| o.subst(s)).collect()),
            private_method: entry.private_method,
        };
        self.resolved
            .entries
            .borrow_mut()
            .insert(name.to_string(), Some(resolved.clone()));
        Some(resolved)
    }

    /// `each`: every entry that has a method type, in insertion order.
    pub fn each(&self) -> Vec<(String, Entry)> {
        self.methods
            .keys()
            .filter_map(|n| self.get(n).map(|e| (n.clone(), e)))
            .collect()
    }

    /// `each_name`.
    pub fn each_name(&self) -> Vec<String> {
        self.methods
            .iter()
            .filter(|(_, e)| e.has_method_type())
            .map(|(n, _)| n.clone())
            .collect()
    }

    pub fn subst(&self) -> &Substitution {
        self.resolved.subst.get_or_init(|| {
            let mut ss = Substitution::empty();
            for s in &self.substs {
                ss.merge_in(s, true);
            }
            ss
        })
    }

    pub fn push_substitution(&self, s: Substitution) -> Methods {
        let mut substs = self.substs.clone();
        substs.push(s);
        Methods {
            substs,
            methods: self.methods.clone(),
            resolved: Rc::default(),
        }
    }

    /// `merge!`: every entry of `other`, substituted, put in this one;
    /// `choose` picks between an entry already here and the new one.
    pub fn merge(&mut self, other: &Methods, choose: Option<&ChooseEntry>) {
        for (name, entry) in other.each() {
            let entry = match (choose, self.raw(&name)) {
                (Some(choose), Some(old)) => choose(old, &entry),
                _ => entry,
            };
            self.insert(&name, entry);
        }
    }

    pub fn public_methods(&self) -> Methods {
        let mut methods = OrderedMap::default();
        for (n, e) in self.methods.iter() {
            if !e.private_method {
                methods.insert(n.clone(), e.clone());
            }
        }
        Methods {
            substs: self.substs.clone(),
            methods: Rc::new(methods),
            resolved: Rc::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Shape {
    pub ty: Ty,
    pub private: bool,
    pub methods: Methods,
}

impl Shape {
    /// `Shape.new(type:, private:)`, with no methods.
    pub fn new(ty: Ty, private: bool) -> Shape {
        Shape {
            ty,
            private,
            methods: Methods::default(),
        }
    }

    pub fn subst(&self, s: &Substitution, ty: Option<Ty>) -> Shape {
        Shape {
            ty: ty.unwrap_or_else(|| self.ty.subst(s)),
            private: self.private,
            methods: self.methods.push_substitution(s.clone()),
        }
    }

    /// `update(type:)`.
    pub fn with_type(&self, ty: Ty) -> Shape {
        Shape { ty, ..self.clone() }
    }

    pub fn public_shape(&self) -> Shape {
        if !self.private {
            self.clone()
        } else {
            Shape {
                ty: self.ty.clone(),
                private: false,
                methods: self.methods.public_methods(),
            }
        }
    }
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names = self.methods.each_name();
        names.sort();
        // Steep's `to_s` has no closing `>`.
        write!(
            f,
            "#<Steep::Interface::Shape: type={}, private?={}, methods={{{}}}",
            self.ty,
            self.private,
            names.join(", ")
        )
    }
}
