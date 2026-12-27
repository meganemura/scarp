//! `Steep::Interface::MethodType`: one overload of a method, with its type
//! parameters, and the combinations Steep builds from two overloads.
//!
//! The boundary: a value. `MethodType.union` and `.intersection`, which
//! run the subtyping check, live with the check.

use std::fmt;

use super::block::Block;
use super::function::Function;
use super::substitution::Substitution;
use super::ty::{FreeVar, FreeVars, Ty};
use super::type_param::TypeParam;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MethodType {
    pub type_params: Vec<TypeParam>,
    pub ty: Function,
    /// Boxed: most methods take no block, and a method type is kept for every overload a
    /// shape reads.
    pub block: Option<Box<Block>>,
}

impl MethodType {
    pub fn free_variables(&self) -> FreeVars {
        let mut set = self.ty.free_variables();
        if let Some(b) = &self.block {
            set.extend(b.free_variables());
        }
        for p in &self.type_params {
            set.remove(&FreeVar::Var(p.name.clone()));
        }
        set
    }

    /// `each_type`: the function's types, then the block's self type,
    /// parameters, and return type.
    pub fn each_type(&self) -> Vec<&Ty> {
        let mut v = self.ty.each_type();
        if let Some(b) = &self.block {
            v.extend(b.self_type.iter());
            if let Some(p) = &b.ty.params {
                v.extend(p.each_type());
            }
            v.push(&b.ty.return_type);
        }
        v
    }

    pub(super) fn affected_by(&self, s: &Substitution) -> bool {
        let affected = |f: &Function| {
            f.params.as_ref().is_some_and(|p| p.affected_by(s)) || s.applies_to(&f.return_type)
        };
        affected(&self.ty) || self.block.as_ref().is_some_and(|b| {
            b.self_type.as_ref().is_some_and(|t| s.applies_to(t)) || affected(&b.ty)
        })
    }

    /// `subst`: the method's own type parameters are bound, so they stay.
    pub fn subst(&self, s: &Substitution) -> MethodType {
        if s.is_empty() || !self.affected_by(s) {
            return self.clone();
        }
        let filtered;
        let s = if self.type_params.iter().any(|p| s.key(&p.name)) {
            let names: Vec<String> = self.type_params.iter().map(|p| p.name.clone()).collect();
            filtered = s.except(&names);
            &filtered
        } else {
            s
        };
        MethodType {
            type_params: self.type_params.clone(),
            ty: self.ty.subst(s),
            block: self.block.as_ref().map(|b| Box::new(b.subst(s))),
        }
    }

    /// `instantiate`: drops the type parameters and applies `s` to the rest.
    pub fn instantiate(&self, s: &Substitution) -> MethodType {
        MethodType {
            type_params: vec![],
            ty: self.ty.subst(s),
            block: self.block.as_ref().map(|b| Box::new(b.subst(s))),
        }
    }

    pub fn with_type_params(&self, type_params: Vec<TypeParam>) -> MethodType {
        MethodType {
            type_params,
            ..self.clone()
        }
    }

    pub fn map_type(&self, f: &mut dyn FnMut(&Ty) -> Ty) -> MethodType {
        MethodType {
            type_params: self.type_params.clone(),
            ty: self.ty.map_type(f),
            block: self.block.as_ref().map(|b| Box::new(b.map_type(f))),
        }
    }

    /// `unify_overload` (`+`): a method type that can implement both.
    pub fn unify_overload(&self, other: &MethodType) -> MethodType {
        let (tp1, s1) = TypeParam::rename(&self.type_params, None, None);
        let (tp2, s2) = TypeParam::rename(&other.type_params, None, None);
        let mut type_params = tp1;
        type_params.extend(tp2);
        let block = match (&self.block, &other.block) {
            (Some(b), Some(ob)) => Some(b.subst(&s1).overload(&ob.subst(&s2))),
            (Some(b), None) => Some(b.to_optional().subst(&s1)),
            (None, Some(ob)) => Some(ob.to_optional().subst(&s2)),
            (None, None) => None,
        };
        let params = match (&self.ty.params, &other.ty.params) {
            (Some(a), Some(b)) => Some(a.subst(&s1).overload(&b.subst(&s2))),
            _ => None,
        };
        MethodType {
            type_params,
            ty: Function::new(
                params,
                Ty::union(vec![
                    self.ty.return_type.subst(&s1),
                    other.ty.return_type.subst(&s2),
                ]),
            ),
            block: block.map(Box::new),
        }
    }

    pub fn equals_modulo_type_params(&self, other: &MethodType) -> bool {
        if self.type_params.is_empty() && other.type_params.is_empty() {
            self == other
        } else if self.type_params.len() == other.type_params.len() {
            let new_names: Vec<String> = self.type_params.iter().map(|p| p.name.clone()).collect();
            let self_names = new_names.clone();
            let other_names: Vec<String> =
                other.type_params.iter().map(|p| p.name.clone()).collect();
            let (sp, ss) =
                TypeParam::rename(&self.type_params, Some(&self_names), Some(&new_names));
            let (op, os) =
                TypeParam::rename(&other.type_params, Some(&other_names), Some(&new_names));
            sp == op && self.instantiate(&ss) == other.instantiate(&os)
        } else {
            false
        }
    }

    /// `|`: a method type both are subtypes of; `None` when Steep gives up.
    pub fn union(&self, other: &MethodType) -> Option<MethodType> {
        if other == self {
            return Some(self.clone());
        }
        let params = match (&self.ty.params, &other.ty.params) {
            (Some(a), Some(b)) => a.intersection(b)?,
            // `nil & x` is `false` in Ruby, so Steep gives up here.
            _ => return None,
        };
        let block = match (&self.block, &other.block) {
            (Some(b), Some(ob)) => {
                let self_type = match (&b.self_type, &ob.self_type) {
                    (Some(s), Some(o)) => Some(Ty::union(vec![s.clone(), o.clone()])),
                    (None, None) => None,
                    _ => Some(Ty::Bot),
                };
                let block_params = match (&b.ty.params, &ob.ty.params) {
                    (Some(p1), Some(p2)) => {
                        p1.intersection(p2)?;
                        Some(p1.union(p2)?)
                    }
                    (p1, p2) => p1.clone().or_else(|| p2.clone()),
                };
                Some(Block {
                    ty: Function::new(
                        block_params,
                        Ty::intersection(vec![b.ty.return_type.clone(), ob.ty.return_type.clone()]),
                    ),
                    optional: b.optional && ob.optional,
                    self_type,
                })
            }
            (Some(b), _) if b.optional => Some(Block::clone(b)),
            (_, Some(ob)) if ob.optional => Some(Block::clone(ob)),
            (None, None) => None,
            _ => return None,
        };
        Some(MethodType {
            type_params: vec![],
            ty: Function::new(
                Some(params),
                Ty::union(vec![
                    self.ty.return_type.clone(),
                    other.ty.return_type.clone(),
                ]),
            ),
            block: block.map(Box::new),
        })
    }

    /// `&`: a method type that is a subtype of both; `None` when Steep gives up.
    pub fn intersection(&self, other: &MethodType) -> Option<MethodType> {
        if self == other {
            return Some(self.clone());
        }
        let params = match (&self.ty.params, &other.ty.params) {
            (Some(a), Some(b)) => Some(a.union(b)?),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        let block = match (&self.block, &other.block) {
            (Some(b), Some(ob)) => {
                let self_type = match (&b.self_type, &ob.self_type) {
                    (Some(s), Some(o)) => Some(Ty::intersection(vec![s.clone(), o.clone()])),
                    (None, None) => None,
                    _ => Some(Ty::Top),
                };
                let block_params = match (&b.ty.params, &ob.ty.params) {
                    (Some(p1), Some(p2)) => Some(p1.intersection(p2)?),
                    // `nil & x` is `false` in Ruby, so Steep gives up here.
                    _ => return None,
                };
                Some(Block {
                    ty: Function::new(
                        block_params,
                        Ty::union(vec![b.ty.return_type.clone(), ob.ty.return_type.clone()]),
                    ),
                    optional: b.optional || ob.optional,
                    self_type,
                })
            }
            (b, ob) => b.as_deref().or(ob.as_deref()).cloned(),
        };
        Some(MethodType {
            type_params: vec![],
            ty: Function::new(
                params,
                Ty::intersection(vec![
                    self.ty.return_type.clone(),
                    other.ty.return_type.clone(),
                ]),
            ),
            block: block.map(Box::new),
        })
    }

    pub fn accept_one_arg(&self) -> bool {
        if self.block.as_ref().is_some_and(|b| b.required()) {
            return false;
        }
        self.ty.accept_one_arg()
    }
}

impl fmt::Display for MethodType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tps = if self.type_params.is_empty() {
            String::new()
        } else {
            let ps: Vec<String> = self.type_params.iter().map(|p| p.to_string()).collect();
            format!("[{}] ", ps.join(", "))
        };
        let params = self
            .ty
            .params
            .as_ref()
            .map(|p| p.to_string())
            .unwrap_or_default();
        let block = self
            .block
            .as_ref()
            .map(|b| format!(" {b}"))
            .unwrap_or_default();
        write!(f, "{tps}{params}{block} -> {}", self.ty.return_type)
    }
}
