//! `Steep::Interface::Shape`: the methods a type answers, each with its
//! overloads, as `Interface::Builder#shape` returns them; and the builder's
//! `Config`.
//!
//! The boundary: a shape is built by the `Hierarchy` (it needs definitions);
//! this module holds it and applies substitutions to it. The RBS method
//! definitions behind each overload (`method_defs`) are not carried: the
//! subtyping check never reads them, and the type checker that does is not
//! ported yet.

use std::fmt;

use super::method_type::MethodType;
use super::substitution::Substitution;
use super::ty::{FreeVar, Ty};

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

#[derive(Clone, Debug, PartialEq)]
pub struct MethodOverload {
    pub method_type: MethodType,
}

impl MethodOverload {
    pub fn subst(&self, s: &Substitution) -> MethodOverload {
        MethodOverload {
            method_type: self.method_type.subst(s),
        }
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

/// `Shape::Methods`: the entries as built, and the substitutions pushed on
/// them since, applied when an entry is read.
#[derive(Clone, Debug, Default)]
pub struct Methods {
    pub substs: Vec<Substitution>,
    /// In the order the builder inserted them.
    pub methods: Vec<(String, Entry)>,
}

impl Methods {
    pub fn key(&self, name: &str) -> bool {
        self.raw(name).is_some_and(|e| e.has_method_type())
    }

    fn raw(&self, name: &str) -> Option<&Entry> {
        self.methods.iter().find(|(n, _)| n == name).map(|(_, e)| e)
    }

    pub fn insert(&mut self, name: &str, entry: Entry) {
        match self.methods.iter_mut().find(|(n, _)| n == name) {
            Some(e) => e.1 = entry,
            None => self.methods.push((name.to_string(), entry)),
        }
    }

    /// `[]`: the entry with the substitutions applied.
    pub fn get(&self, name: &str) -> Option<Entry> {
        if !self.key(name) {
            return None;
        }
        let entry = self.raw(name)?;
        let s = self.subst();
        Some(Entry {
            method_name: name.to_string(),
            overloads: entry
                .overloads
                .as_ref()
                .map(|os| os.iter().map(|o| o.subst(&s)).collect()),
            private_method: entry.private_method,
        })
    }

    /// `each`: every entry that has a method type, in insertion order.
    pub fn each(&self) -> Vec<(String, Entry)> {
        self.methods
            .iter()
            .filter_map(|(n, _)| self.get(n).map(|e| (n.clone(), e)))
            .collect()
    }

    pub fn subst(&self) -> Substitution {
        let mut ss = Substitution::empty();
        for s in &self.substs {
            ss.merge_in(s, true);
        }
        ss
    }

    pub fn push_substitution(&self, s: Substitution) -> Methods {
        let mut substs = self.substs.clone();
        substs.push(s);
        Methods {
            substs,
            methods: self.methods.clone(),
        }
    }

    pub fn public_methods(&self) -> Methods {
        Methods {
            substs: self.substs.clone(),
            methods: self
                .methods
                .iter()
                .filter(|(_, e)| !e.private_method)
                .cloned()
                .collect(),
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
    pub fn subst(&self, s: &Substitution, ty: Option<Ty>) -> Shape {
        Shape {
            ty: ty.unwrap_or_else(|| self.ty.subst(s)),
            private: self.private,
            methods: self.methods.push_substitution(s.clone()),
        }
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
        let mut names: Vec<String> = self.methods.each().into_iter().map(|(n, _)| n).collect();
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
