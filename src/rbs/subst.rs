//! `RBS::Substitution`: a map from type variables to types, plus the type
//! that `instance` stands for. Applying it to a type is `types::sub`.

use std::collections::HashMap;

use super::ast::{Type, TypeKind};

#[derive(Clone, Debug, Default)]
pub struct Subst {
    pub mapping: HashMap<String, Type>,
    pub instance_type: Option<Type>,
}

impl Subst {
    pub fn new() -> Subst {
        Subst::default()
    }

    pub fn is_empty(&self) -> bool {
        self.mapping.is_empty() && self.instance_type.is_none()
    }

    pub fn add(&mut self, from: &str, to: Type) {
        self.mapping.insert(from.to_string(), to);
    }

    /// `Substitution.build`. The gem raises on a size mismatch; every
    /// caller here passes lists of one length.
    pub fn build(vars: &[String], types: &[Type]) -> Subst {
        assert_eq!(vars.len(), types.len(), "Broken substitution");
        let mut s = Subst::new();
        for (v, t) in vars.iter().zip(types) {
            s.add(v, t.clone());
        }
        s
    }

    /// `Substitution#apply`: only a variable and `instance` change.
    pub fn apply(&self, t: &Type) -> Type {
        match &t.kind {
            TypeKind::Variable(v) => self.mapping.get(v).cloned().unwrap_or_else(|| t.clone()),
            TypeKind::Instance => self.instance_type.clone().unwrap_or_else(|| t.clone()),
            _ => t.clone(),
        }
    }

    pub fn without(&self, vars: &[&str]) -> Subst {
        let mut s = self.clone();
        for v in vars {
            s.mapping.remove(*v);
        }
        s
    }

    /// `Substitution#+`: `other`'s types go through `self` when `self` maps
    /// the same variable. Like the gem, the result has no instance type
    /// unless one side is empty.
    pub fn plus(&self, other: &Subst) -> Subst {
        if other.is_empty() {
            return self.clone();
        }
        if self.is_empty() {
            return other.clone();
        }
        let mut s = Subst::new();
        s.mapping = self.mapping.clone();
        for (v, t) in &other.mapping {
            if self.mapping.contains_key(v) {
                s.add(v, self.apply(t));
            } else {
                s.add(v, t.clone());
            }
        }
        s
    }
}
