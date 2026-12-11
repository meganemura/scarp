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

use super::hierarchy::Hierarchy;
use super::method_type::MethodType;
use super::substitution::Substitution;
use super::ty::{FreeVar, Ty};
use crate::rbs::definition::TypeDef;
use crate::rbs::env::OrderedMap;
/// `Interface::Builder::Config`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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
    /// Shared, because an entry is read far more often than it is built.
    pub overloads: Option<Rc<Vec<MethodOverload>>>,
    pub private_method: bool,
}

impl Entry {
    pub fn method_types(&self) -> Vec<MethodType> {
        self.overloads
            .iter()
            .flat_map(|os| os.iter())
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

/// The overloads of a union's entry, which `Interface::Builder#union_shape` joins in the
/// entry's block: only when the entry is first read, and once for every shape that shares it.
/// Joining draws fresh type variables, so joining every common method of a union up front,
/// as an eager entry would, numbers the variables of later diagnostics differently.
///
/// An entry of a class's shape is lazy too, for another reason: converting every method of a
/// class to Steep's types costs far more than the few methods a program calls. Converting
/// draws no fresh variable and raises nothing, so converting on the first read answers the
/// same.
struct LazyOverloads {
    value: OnceCell<Option<Rc<Vec<MethodOverload>>>>,
    pending: RefCell<Option<Pending>>,
}

/// What a lazy entry does when it is first read.
enum Pending {
    /// Joins the entry of the method, the `String`, of each member of a union.
    Join(String, Vec<Methods>),
    /// Builds the overloads of a method of a definition, which always has some.
    Convert(Convert),
}

/// The overloads of one method of a definition, built when the entry is first read.
pub type Convert = Box<dyn Fn(&dyn Hierarchy) -> Vec<MethodOverload>>;

impl LazyOverloads {
    /// Whether this is a class's entry still to be converted.
    fn converts(&self) -> bool {
        matches!(*self.pending.borrow(), Some(Pending::Convert(_)))
    }

    /// `Entry#force`.
    fn force(&self, h: &dyn Hierarchy) -> &Option<Rc<Vec<MethodOverload>>> {
        if self.value.get().is_none() {
            let pending = self.pending.borrow_mut().take();
            let (name, members) = match pending {
                Some(Pending::Join(name, members)) => (name, members),
                Some(Pending::Convert(convert)) => {
                    let _ = self.value.set(Some(Rc::new(convert(h))));
                    return self.value.get().expect("set above");
                }
                // Being forced already; the first value stays.
                None => return self.value.get_or_init(|| None),
            };
            // Steep reads each member's entry when it builds the union; reading it here
            // instead answers the same, since a member's joined entries were forced when the
            // union listed its methods, and converting a class's entry or applying a
            // substitution draws no fresh variable.
            let overloadss: Vec<Vec<MethodOverload>> = members
                .iter()
                .map(|m| {
                    m.get(&name, h)
                        .and_then(|e| e.overloads)
                        .map(|o| o.to_vec())
                        .unwrap_or_default()
                })
                .collect();
            let joined = h.join_overloads(overloadss);
            // A join that reads this entry again has set it already; the first value stays,
            // as Steep's `@overloads` does once set.
            let _ = self.value.set(joined.map(Rc::new));
        }
        self.value.get().expect("set above")
    }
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
    /// The entries of `methods` that are a union's lazy entries; each holds `overloads: None`
    /// in `methods` until it is forced.
    lazy: Rc<HashMap<String, Rc<LazyOverloads>>>,
    resolved: Rc<Resolved>,
    /// The public entries of `methods` and `lazy`, worked out once for every shape that shares
    /// them: a public shape is asked for on nearly every method call.
    public: Rc<OnceCell<PublicMethods>>,
}

/// The entries a `Methods` keeps when its private methods are left out.
type PublicMethods = (
    Rc<OrderedMap<String, Entry>>,
    Rc<HashMap<String, Rc<LazyOverloads>>>,
);

impl fmt::Debug for Methods {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Methods")
            .field("substs", &self.substs)
            .field("methods", &self.methods.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Methods {
    /// `key?`: forces a lazy union entry, as `has_method_type?` does. A class's entry always
    /// has a method type, so it waits.
    pub fn key(&self, name: &str, h: &dyn Hierarchy) -> bool {
        match self.lazy.get(name) {
            Some(lazy) if lazy.converts() => true,
            Some(lazy) => lazy.force(h).is_some(),
            None => self.raw(name).is_some_and(|e| e.has_method_type()),
        }
    }

    /// The entry as inserted, without the substitutions. A lazy entry is
    /// read with no overloads.
    pub fn raw(&self, name: &str) -> Option<&Entry> {
        self.methods.get(&name.to_string())
    }

    /// `[]=`.
    pub fn insert(&mut self, name: &str, entry: Entry) {
        Rc::make_mut(&mut self.methods).insert(name.to_string(), entry);
        if self.lazy.contains_key(name) {
            Rc::make_mut(&mut self.lazy).remove(name);
        }
        // The clones that share the old cache keep their entries.
        self.resolved = Rc::default();
        self.public = Rc::default();
    }

    /// `[]=` with an entry whose overloads are those of the entry of each of `members`
    /// joined, which `Hierarchy::join_overloads` does when the entry is first read.
    pub fn insert_lazy(&mut self, name: &str, private_method: bool, members: Vec<Methods>) {
        self.insert(
            name,
            Entry {
                method_name: name.to_string(),
                overloads: None,
                private_method,
            },
        );
        let lazy = LazyOverloads {
            value: OnceCell::new(),
            pending: RefCell::new(Some(Pending::Join(name.to_string(), members))),
        };
        Rc::make_mut(&mut self.lazy).insert(name.to_string(), Rc::new(lazy));
        self.public = Rc::default();
    }

    /// `[]=` with an entry whose overloads `convert` builds when the entry is first read.
    pub fn insert_converted(&mut self, name: &str, private_method: bool, convert: Convert) {
        self.insert(
            name,
            Entry {
                method_name: name.to_string(),
                overloads: None,
                private_method,
            },
        );
        let lazy = LazyOverloads {
            value: OnceCell::new(),
            pending: RefCell::new(Some(Pending::Convert(convert))),
        };
        Rc::make_mut(&mut self.lazy).insert(name.to_string(), Rc::new(lazy));
        self.public = Rc::default();
    }

    /// `[]`: the entry with the substitutions applied.
    pub fn get(&self, name: &str, h: &dyn Hierarchy) -> Option<Entry> {
        if !self.key(name, h) {
            return None;
        }
        if let Some(e) = self.resolved.entries.borrow().get(name) {
            return e.clone();
        }
        let entry = self.raw(name)?;
        let overloads = match self.lazy.get(name) {
            Some(lazy) => lazy.force(h).as_ref(),
            None => entry.overloads.as_ref(),
        };
        let s = self.subst();
        let resolved = Entry {
            method_name: name.to_string(),
            overloads: overloads.map(|os| {
                if s.is_empty() {
                    os.clone()
                } else {
                    Rc::new(os.iter().map(|o| o.subst(s)).collect())
                }
            }),
            private_method: entry.private_method,
        };
        self.resolved
            .entries
            .borrow_mut()
            .insert(name.to_string(), Some(resolved.clone()));
        Some(resolved)
    }

    /// `each`: every entry that has a method type, in insertion order.
    pub fn each(&self, h: &dyn Hierarchy) -> Vec<(String, Entry)> {
        self.methods
            .keys()
            .filter_map(|n| self.get(n, h).map(|e| (n.clone(), e)))
            .collect()
    }

    /// `each_name`: forces every lazy entry, as `each` does.
    pub fn each_name(&self, h: &dyn Hierarchy) -> Vec<String> {
        self.methods
            .keys()
            .filter(|n| self.key(n, h))
            .cloned()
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
            lazy: self.lazy.clone(),
            resolved: Rc::default(),
            public: self.public.clone(),
        }
    }

    /// `merge!`: every entry of `other`, substituted, put in this one;
    /// `choose` picks between an entry already here and the new one.
    pub fn merge(&mut self, other: &Methods, choose: Option<&ChooseEntry>, h: &dyn Hierarchy) {
        for (name, entry) in other.each(h) {
            let entry = match (choose, self.raw(&name)) {
                (Some(choose), Some(old)) => choose(old, &entry),
                _ => entry,
            };
            self.insert(&name, entry);
        }
    }

    pub fn public_methods(&self) -> Methods {
        let (methods, lazy) = self
            .public
            .get_or_init(|| {
                let mut methods = OrderedMap::default();
                let mut lazy = HashMap::new();
                for (n, e) in self.methods.iter() {
                    if !e.private_method {
                        methods.insert(n.clone(), e.clone());
                        if let Some(l) = self.lazy.get(n) {
                            lazy.insert(n.clone(), l.clone());
                        }
                    }
                }
                (Rc::new(methods), Rc::new(lazy))
            })
            .clone();
        let public = OnceCell::new();
        let _ = public.set((methods.clone(), lazy.clone()));
        Methods {
            substs: self.substs.clone(),
            methods,
            lazy,
            resolved: Rc::default(),
            public: Rc::new(public),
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
        // `to_s` forces every entry; with no hierarchy to join with, a lazy entry not yet
        // forced is listed as a method, which it is unless its join turns out empty.
        let mut names: Vec<String> = self
            .methods
            .methods
            .iter()
            .filter(|(n, e)| match self.methods.lazy.get(*n) {
                Some(l) => l.value.get().is_none_or(|v| v.is_some()),
                None => e.has_method_type(),
            })
            .map(|(n, _)| n.clone())
            .collect();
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
