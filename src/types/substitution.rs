//! `Steep::Interface::Substitution`: what each type variable, and `self`,
//! `instance`, and `class`, is replaced with.
//!
//! The boundary: a value. Each type applies it in its own `subst`.

use std::fmt;

use super::ty::{FreeVar, FreeVars, NameKind, Ty};

#[derive(Clone, Debug, PartialEq)]
pub struct Substitution {
    /// In insertion order, as the Ruby hash keeps it.
    pub dictionary: Vec<(String, Ty)>,
    pub instance_type: Option<Ty>,
    pub module_type: Option<Ty>,
    pub self_type: Option<Ty>,
}

impl Substitution {
    pub fn empty() -> Substitution {
        Substitution {
            dictionary: vec![],
            instance_type: Some(Ty::Instance),
            module_type: Some(Ty::Class),
            self_type: Some(Ty::SelfType),
        }
    }

    /// `Substitution.build`. Without `types`, each variable gets a fresh one.
    /// Panics when the counts differ, where Steep raises.
    pub fn build(
        vars: &[String],
        types: Option<Vec<Ty>>,
        instance_type: Option<Ty>,
        module_type: Option<Ty>,
        self_type: Option<Ty>,
    ) -> Substitution {
        let types = types.unwrap_or_else(|| vars.iter().map(|v| Ty::fresh(v)).collect());
        assert_eq!(
            vars.len(),
            types.len(),
            "Invalid substitution: vars.size={}, types.size={}",
            vars.len(),
            types.len()
        );
        let mut dictionary: Vec<(String, Ty)> = Vec::new();
        for (v, t) in vars.iter().zip(types) {
            match dictionary.iter_mut().find(|(k, _)| k == v) {
                Some(e) => e.1 = t,
                None => dictionary.push((v.clone(), t)),
            }
        }
        Substitution {
            dictionary,
            instance_type,
            module_type,
            self_type,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.dictionary.is_empty()
            && matches!(self.instance_type, Some(Ty::Instance))
            && matches!(self.module_type, Some(Ty::Class))
            && matches!(self.self_type, Some(Ty::SelfType))
    }

    pub fn domain(&self) -> FreeVars {
        let mut set: FreeVars = self
            .dictionary
            .iter()
            .map(|(k, _)| FreeVar::Var(k.clone()))
            .collect();
        if self.self_type.is_some() {
            set.insert(FreeVar::SelfType);
        }
        if self.module_type.is_some() {
            set.insert(FreeVar::Class);
        }
        if self.instance_type.is_some() {
            set.insert(FreeVar::Instance);
        }
        set
    }

    pub fn get(&self, key: &str) -> Option<&Ty> {
        self.dictionary
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, t)| t)
    }

    pub fn key(&self, var: &str) -> bool {
        self.get(var).is_some()
    }

    /// `apply?`: whether substituting changes `ty`.
    pub fn applies_to(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Var(n) => self.key(n),
            Ty::SelfType => !matches!(self.self_type, Some(Ty::SelfType)),
            Ty::Instance => !matches!(self.instance_type, Some(Ty::Instance)),
            Ty::Class => !matches!(self.module_type, Some(Ty::Class)),
            Ty::Name { kind, args, .. } if *kind != NameKind::Singleton => {
                args.iter().any(|t| self.applies_to(t))
            }
            _ => ty.each_child().into_iter().any(|t| self.applies_to(t)),
        }
    }

    pub fn except(&self, vars: &[String]) -> Substitution {
        let mut s = self.clone();
        s.dictionary.retain(|(k, _)| !vars.contains(k));
        s
    }

    /// `merge!`. Panics on a conflicting key without `overwrite`, where Steep raises.
    pub fn merge_in(&mut self, s: &Substitution, overwrite: bool) {
        for (_, t) in self.dictionary.iter_mut() {
            *t = t.subst(s);
        }
        for (k, b) in &s.dictionary {
            match self.dictionary.iter_mut().find(|(n, _)| n == k) {
                Some(e) => {
                    if e.1 != *b {
                        if overwrite {
                            e.1 = b.clone();
                        } else {
                            panic!("Duplicated key on merge!: {k}, {}, {b}", e.1);
                        }
                    }
                }
                None => self.dictionary.push((k.clone(), b.clone())),
            }
        }
        self.instance_type = self.instance_type.as_ref().map(|t| t.subst(s));
        self.module_type = self.module_type.as_ref().map(|t| t.subst(s));
        self.self_type = self.self_type.as_ref().map(|t| t.subst(s));
    }

    pub fn merge(&self, s: &Substitution) -> Substitution {
        let mut n = self.clone();
        n.merge_in(s, false);
        n
    }

    pub fn update(
        &self,
        self_type: Option<Ty>,
        instance_type: Option<Ty>,
        module_type: Option<Ty>,
    ) -> Substitution {
        Substitution {
            dictionary: self.dictionary.clone(),
            instance_type,
            module_type,
            self_type,
        }
    }

    pub fn add(&mut self, v: &str, ty: Ty) {
        let s = Substitution {
            dictionary: vec![(v.to_string(), ty)],
            instance_type: self.instance_type.clone(),
            module_type: self.module_type.clone(),
            self_type: self.self_type.clone(),
        };
        self.merge_in(&s, false);
    }
}

impl fmt::Display for Substitution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let opt = |t: &Option<Ty>| t.as_ref().map(|t| t.to_string()).unwrap_or_default();
        let mut a: Vec<String> = self
            .dictionary
            .iter()
            .map(|(x, t)| format!("{x} -> {t}"))
            .collect();
        a.push(format!("[instance_type] -> {}", opt(&self.instance_type)));
        a.push(format!("[module_type] -> {}", opt(&self.module_type)));
        a.push(format!("[self_type] -> {}", opt(&self.self_type)));
        write!(f, "{{ {} }}", a.join(", "))
    }
}
