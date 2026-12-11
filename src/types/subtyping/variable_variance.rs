//! `Subtyping::VariableVariance`: where each type variable of a type or a
//! method type appears, which picks the bound a constraint resolves to.
//!
//! The boundary: reads types only.

use std::collections::BTreeSet;

use crate::types::{MethodType, Params, Ty};

#[derive(Clone, Debug, Default)]
pub struct VariableVariance {
    pub covariants: BTreeSet<String>,
    pub contravariants: BTreeSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum V {
    Covariant,
    Contravariant,
    Invariant,
}

impl VariableVariance {
    pub fn covariant(&self, var: &str) -> bool {
        self.covariants.contains(var) && !self.contravariants.contains(var)
    }

    pub fn contravariant(&self, var: &str) -> bool {
        self.contravariants.contains(var) && !self.covariants.contains(var)
    }

    pub fn invariant(&self, var: &str) -> bool {
        self.covariants.contains(var) && self.contravariants.contains(var)
    }

    pub fn from_type(t: &Ty) -> VariableVariance {
        let mut v = VariableVariance::default();
        add_type(t, V::Covariant, &mut v.covariants, &mut v.contravariants);
        v
    }

    pub fn from_method_type(m: &MethodType) -> VariableVariance {
        let mut v = VariableVariance::default();
        add_params(
            m.ty.params.as_ref(),
            false,
            &mut v.covariants,
            &mut v.contravariants,
        );
        add_type(
            &m.ty.return_type,
            V::Covariant,
            &mut v.covariants,
            &mut v.contravariants,
        );
        if let Some(b) = &m.block {
            add_params(
                b.ty.params.as_ref(),
                true,
                &mut v.covariants,
                &mut v.contravariants,
            );
            add_type(
                &b.ty.return_type,
                V::Contravariant,
                &mut v.covariants,
                &mut v.contravariants,
            );
        }
        v
    }
}

/// Steep's `add_params`: method parameters count as covariant, block
/// parameters as contravariant.
fn add_params(
    params: Option<&Params>,
    block: bool,
    co: &mut BTreeSet<String>,
    contra: &mut BTreeSet<String>,
) {
    if let Some(ps) = params {
        for t in ps.each_type() {
            add_type(
                t,
                if block {
                    V::Contravariant
                } else {
                    V::Covariant
                },
                co,
                contra,
            );
        }
    }
}

fn add_type(t: &Ty, variance: V, co: &mut BTreeSet<String>, contra: &mut BTreeSet<String>) {
    match t {
        Ty::Var(name) => match variance {
            V::Covariant => {
                co.insert(name.clone());
            }
            V::Contravariant => {
                contra.insert(name.clone());
            }
            V::Invariant => {
                co.insert(name.clone());
                contra.insert(name.clone());
            }
        },
        Ty::Proc(p) => {
            if let Some(ps) = &p.ty.params {
                for t in ps.each_type() {
                    add_type(t, variance, contra, co);
                }
            }
            add_type(&p.ty.return_type, variance, co, contra);
            if let Some(b) = &p.block {
                if let Some(ps) = &b.ty.params {
                    for t in ps.each_type() {
                        add_type(t, variance, co, contra);
                    }
                }
                // Steep adds the proc's return type again here, swapped,
                // where the block's return type would be expected.
                add_type(&p.ty.return_type, variance, contra, co);
            }
        }
        Ty::Union(ts) | Ty::Intersection(ts) | Ty::Tuple(ts) => {
            for t in ts.iter() {
                add_type(t, variance, co, contra);
            }
        }
        Ty::Name { kind, args, .. } if *kind != crate::types::NameKind::Singleton => {
            for a in args.iter() {
                add_type(a, V::Invariant, co, contra);
            }
        }
        _ => {}
    }
}
