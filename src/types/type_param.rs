//! `Steep::Interface::TypeParam`: a type parameter of a method type.
//!
//! The boundary: a value, with the renaming Steep does to keep two method
//! types' parameters apart.

use std::fmt;
use std::hash::{Hash, Hasher};

use super::substitution::Substitution;
use super::ty::Ty;
use crate::rbs::ast::{Loc, Variance};

#[derive(Clone, Debug)]
pub struct TypeParam {
    pub name: String,
    pub upper_bound: Option<Ty>,
    pub variance: Variance,
    pub unchecked: bool,
    pub default_type: Option<Ty>,
    /// Not part of equality.
    pub location: Option<Loc>,
}

impl PartialEq for TypeParam {
    fn eq(&self, o: &Self) -> bool {
        self.name == o.name
            && self.upper_bound == o.upper_bound
            && self.variance == o.variance
            && self.unchecked == o.unchecked
            && self.default_type == o.default_type
    }
}

impl Eq for TypeParam {}

impl Hash for TypeParam {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name.hash(state);
        self.upper_bound.hash(state);
        (self.variance as u8).hash(state);
        self.unchecked.hash(state);
        self.default_type.hash(state);
    }
}

impl TypeParam {
    /// `TypeParam.rename`: new names for `conflicting` (fresh ones when
    /// `new_names` is `None`), and the substitution that applies them.
    pub fn rename(
        params: &[TypeParam],
        conflicting: Option<&[String]>,
        new_names: Option<&[String]>,
    ) -> (Vec<TypeParam>, Substitution) {
        let conflicting: Vec<String> = match conflicting {
            Some(c) => c.to_vec(),
            None => params.iter().map(|p| p.name.clone()).collect(),
        };
        if conflicting.is_empty() {
            return (params.to_vec(), Substitution::empty());
        }
        let new_names: Vec<String> = match new_names {
            Some(n) => n.to_vec(),
            None => conflicting.iter().map(|n| Ty::fresh_name(n)).collect(),
        };
        let subst = Substitution::build(
            &conflicting,
            Some(new_names.iter().map(|n| Ty::Var(n.clone())).collect()),
            None,
            None,
            None,
        );
        let renamed = params
            .iter()
            .map(|p| {
                let new = conflicting
                    .iter()
                    .position(|c| *c == p.name)
                    .map(|i| new_names[i].clone());
                if new.is_some() || p.upper_bound.is_some() {
                    TypeParam {
                        name: new.unwrap_or_else(|| p.name.clone()),
                        upper_bound: p.upper_bound.as_ref().map(|t| t.subst(&subst)),
                        variance: p.variance,
                        unchecked: p.unchecked,
                        location: p.location,
                        default_type: p.default_type.as_ref().map(|t| t.subst(&subst)),
                    }
                } else {
                    p.clone()
                }
            })
            .collect();
        (renamed, subst)
    }

    pub fn subst(&self, s: &Substitution) -> TypeParam {
        TypeParam {
            upper_bound: self.upper_bound.as_ref().map(|t| t.subst(s)),
            default_type: self.default_type.as_ref().map(|t| t.subst(s)),
            ..self.clone()
        }
    }
}

impl fmt::Display for TypeParam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.unchecked {
            f.write_str("unchecked ")?;
        }
        match self.variance {
            Variance::Covariant => f.write_str("out ")?,
            Variance::Contravariant => f.write_str("in ")?,
            Variance::Invariant => {}
        }
        f.write_str(&self.name)?;
        if let Some(u) = &self.upper_bound {
            write!(f, " < {u}")?;
        }
        Ok(())
    }
}
