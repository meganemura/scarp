//! `RBS::Substitution`: a map from type variables to types, plus the types
//! that `instance` and `class` stand for. Applying it to a type is `types::sub`.

use std::collections::HashMap;

use super::ast::{Type, TypeKind};

#[derive(Clone, Debug, Default)]
pub struct Subst {
    pub mapping: HashMap<String, Type>,
    pub instance_type: Option<Type>,
    pub class_type: Option<Type>,
}

impl Subst {
    pub fn new() -> Subst {
        Subst::default()
    }

    pub fn is_empty(&self) -> bool {
        self.mapping.is_empty() && self.instance_type.is_none() && self.class_type.is_none()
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

    /// `Substitution#apply`: only a variable, `instance`, and `class` change.
    pub fn apply(&self, t: &Type) -> Type {
        match &t.kind {
            TypeKind::Variable(v) => self.mapping.get(v).cloned().unwrap_or_else(|| t.clone()),
            TypeKind::Instance => self.instance_type.clone().unwrap_or_else(|| t.clone()),
            TypeKind::Class => self.class_type.clone().unwrap_or_else(|| t.clone()),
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

    /// `Substitution#+`: `other` first, then `self`.
    pub fn plus(&self, other: &Subst) -> Subst {
        if other.is_empty() {
            return self.clone();
        }
        if self.is_empty() {
            return other.clone();
        }
        let after = |t: &Type| super::types::sub(t, self);
        let either = |theirs: &Option<Type>, ours: &Option<Type>| match theirs {
            Some(t) => Some(after(t)),
            None => ours.clone(),
        };
        let mut s = Subst {
            mapping: self.mapping.clone(),
            instance_type: either(&other.instance_type, &self.instance_type),
            class_type: either(&other.class_type, &self.class_type),
        };
        for (v, t) in &other.mapping {
            s.add(v, after(t));
        }
        s
    }
}
