//! `Subtyping::Constraints`: the lower and upper bounds a check collects on
//! unknown type variables, and the substitution that solves them.
//!
//! The boundary: solving checks each pair of bounds with a fresh `Check`;
//! the bounds themselves are plain values.

use std::fmt;

use super::check::Check;
use super::relation::Relation;
use super::result::Res;
use super::variable_variance::VariableVariance;
use crate::types::{FreeVar, NameKind, Substitution, Ty};

/// `UnsatisfiableConstraint`: the bounds of `var` do not meet.
#[derive(Debug)]
pub struct UnsatisfiableConstraint {
    pub var: String,
    pub sub_type: Ty,
    pub super_type: Ty,
    pub result: Res,
}

/// A Ruby `Set` of types: insertion order, no duplicates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TypeSet(pub Vec<Ty>);

impl TypeSet {
    fn insert(&mut self, t: Ty) {
        if !self.0.contains(&t) {
            self.0.push(t);
        }
    }

    fn minus(&self, other: &TypeSet) -> TypeSet {
        TypeSet(
            self.0
                .iter()
                .filter(|t| !other.0.contains(t))
                .cloned()
                .collect(),
        )
    }
}

#[derive(Clone, Debug, Default)]
struct Bounds {
    subs: TypeSet,
    supers: TypeSet,
    skips: TypeSet,
}

#[derive(Clone, Debug, Default)]
pub struct Constraints {
    /// In the order the unknowns were added.
    dictionary: Vec<(String, Bounds)>,
    pub vars: Vec<String>,
}

impl Constraints {
    pub fn new(unknowns: &[String]) -> Constraints {
        let mut c = Constraints::default();
        for u in unknowns {
            c.unknown_mark(u);
        }
        c
    }

    pub fn empty() -> Constraints {
        Constraints::default()
    }

    fn bounds(&self, var: &str) -> &Bounds {
        &self
            .dictionary
            .iter()
            .find(|(v, _)| v == var)
            .unwrap_or_else(|| panic!("key not found: {var}"))
            .1
    }

    /// `add_var`. Panics when a variable is also an unknown, where Steep raises.
    pub fn add_var(&mut self, vars: &[String]) {
        for v in vars {
            if !self.vars.contains(v) {
                self.vars.push(v.clone());
            }
        }
        assert!(
            !vars.iter().any(|v| self.unknown(v)),
            "Variables and unknowns should be disjoint ({vars:?})"
        );
    }

    /// `add`: a lower bound, an upper bound, or both, on `var`. A logic type
    /// is recorded as `bool`. Panics where Steep raises on a bound that
    /// mentions an unknown.
    pub fn add(&mut self, var: &str, sub_type: Option<&Ty>, super_type: Option<&Ty>, skip: bool) {
        let bool_of = |t: Option<&Ty>| {
            t.map(|t| {
                if matches!(t, Ty::Logic(_)) {
                    Ty::Boolean
                } else {
                    t.clone()
                }
            })
        };
        let (sub_type, super_type) = (bool_of(sub_type), bool_of(super_type));
        let super_elim = super_type
            .as_ref()
            .filter(|t| !matches!(t, Ty::Top))
            .map(|t| self.eliminate_variable(t, &Ty::Top));
        let sub_elim = sub_type
            .as_ref()
            .filter(|t| !matches!(t, Ty::Bot))
            .map(|t| self.eliminate_variable(t, &Ty::Bot));
        let unknowns: Vec<String> = self.unknowns();
        let b = &mut self
            .dictionary
            .iter_mut()
            .find(|(v, _)| v == var)
            .unwrap_or_else(|| panic!("key not found: {var}"))
            .1;
        if let Some(t) = super_elim {
            b.supers.insert(t.clone());
            if skip {
                b.skips.insert(t);
            }
        }
        if let Some(t) = sub_elim {
            b.subs.insert(t.clone());
            if skip {
                b.skips.insert(t);
            }
        }
        let touches = |set: &TypeSet| {
            set.0.iter().any(|t| {
                t.free_variables()
                    .iter()
                    .any(|v| matches!(v, FreeVar::Var(n) if unknowns.contains(n)))
            })
        };
        assert!(
            !(touches(&b.supers) && touches(&b.subs)),
            "Unknowns and FV(constraints) should be disjoint ({var})"
        );
    }

    /// `eliminate_variable`: the bound with each variable of `vars`
    /// replaced, by `to` at the top and by `untyped` inside.
    pub fn eliminate_variable(&self, t: &Ty, to: &Ty) -> Ty {
        match t {
            Ty::Name { kind, name, args } if *kind != NameKind::Singleton => Ty::Name {
                kind: *kind,
                name: name.clone(),
                args: args
                    .iter()
                    .map(|a| self.eliminate_variable(a, &Ty::Any))
                    .collect(),
            },
            Ty::Union(ts) => Ty::union(
                ts.iter()
                    .map(|a| self.eliminate_variable(a, &Ty::Any))
                    .collect(),
            ),
            Ty::Intersection(ts) => Ty::intersection(
                ts.iter()
                    .map(|a| self.eliminate_variable(a, &Ty::Any))
                    .collect(),
            ),
            Ty::Var(n) => {
                if self.vars.contains(n) {
                    to.clone()
                } else {
                    t.clone()
                }
            }
            Ty::Tuple(ts) => Ty::Tuple(
                ts.iter()
                    .map(|a| self.eliminate_variable(a, &Ty::Any))
                    .collect(),
            ),
            Ty::Record(_) | Ty::Proc(_) => {
                t.map_type(&mut |a| self.eliminate_variable(a, &Ty::Any))
            }
            _ => t.clone(),
        }
    }

    pub fn unknown(&self, var: &str) -> bool {
        self.dictionary.iter().any(|(v, _)| v == var)
    }

    pub fn unknowns(&self) -> Vec<String> {
        self.dictionary.iter().map(|(v, _)| v.clone()).collect()
    }

    /// `unknown!`.
    pub fn unknown_mark(&mut self, var: &str) {
        if !self.unknown(var) {
            self.dictionary.push((var.to_string(), Bounds::default()));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.dictionary.is_empty()
    }

    pub fn upper_bound(&self, var: &str, skip: bool) -> Ty {
        let ub = if skip {
            self.upper_bound_types(var)
        } else {
            self.bounds(var).supers.clone()
        };
        match ub.0.len() {
            0 => Ty::Top,
            1 => ub.0[0].clone(),
            _ => Ty::intersection(ub.0),
        }
    }

    /// `lower_bound`. `skip` changes nothing, as in Steep.
    pub fn lower_bound(&self, var: &str, _skip: bool) -> Ty {
        let lb = self.lower_bound_types(var);
        match lb.0.len() {
            0 => Ty::Bot,
            1 => lb.0[0].clone(),
            _ => Ty::union(lb.0),
        }
    }

    pub fn has_constraint(&self, var: &str) -> bool {
        !self.upper_bound_types(var).0.is_empty() || !self.lower_bound_types(var).0.is_empty()
    }

    pub fn lower_bound_types(&self, var: &str) -> TypeSet {
        self.bounds(var).subs.clone()
    }

    pub fn upper_bound_types(&self, var: &str) -> TypeSet {
        let b = self.bounds(var);
        if b.supers.0.is_empty() {
            b.skips.clone()
        } else if b.skips.0.is_empty() {
            b.supers.clone()
        } else {
            b.supers.minus(&b.skips)
        }
    }

    /// `solution`: a type for each of `variables` that has bounds,
    /// `untyped` for each that has none.
    #[allow(clippy::too_many_arguments)]
    pub fn solution(
        &self,
        checker: &mut Check,
        variance: &VariableVariance,
        variables: &[String],
        self_type: Ty,
        instance_type: Option<Ty>,
        class_type: Option<Ty>,
    ) -> Result<Substitution, Box<UnsatisfiableConstraint>> {
        let mut vars = Vec::new();
        let mut types = Vec::new();
        for (var, _) in &self.dictionary {
            if !variables.contains(var) {
                continue;
            }
            let subs = self.lower_bound_types(var).0;
            if subs.iter().any(|t| matches!(t, Ty::Any)) {
                // Only `exact_joins::FLAG` adds untyped as a bound (`Check::check_type0`).
                vars.push(var.clone());
                types.push(Ty::Any);
            } else if self.has_constraint(var) {
                let (lower_bound, upper_bound) =
                    (self.lower_bound(var, false), self.upper_bound(var, false));
                let relation = Relation::new(lower_bound.clone(), upper_bound.clone());
                let mut empty = Constraints::empty();
                let result = checker.check(
                    relation,
                    &mut empty,
                    self_type.clone(),
                    instance_type.clone(),
                    class_type.clone(),
                );
                if result.success() {
                    vars.push(var.clone());
                    let upper = self.upper_bound(var, true);
                    let mut lower = self.lower_bound(var, true);
                    if crate::exact_joins::enabled() && subs.len() > 1 {
                        let checker = std::cell::RefCell::new(&mut *checker);
                        let holds = |a: &Ty, b: &Ty| {
                            checker
                                .borrow_mut()
                                .check(
                                    Relation::new(a.clone(), b.clone()),
                                    &mut Constraints::empty(),
                                    self_type.clone(),
                                    instance_type.clone(),
                                    class_type.clone(),
                                )
                                .success()
                        };
                        if let Some(joined) = crate::exact_joins::join(&subs, holds) {
                            lower = joined;
                        }
                    }
                    let join = |l: Vec<i64>| l.iter().map(|x| x.to_string()).collect::<String>();
                    let t = if variance.contravariant(var) {
                        upper
                    } else if variance.covariant(var) {
                        lower
                    } else if join(lower.level()) > join(upper.level()) {
                        // Steep compares the joined digits as strings.
                        upper
                    } else {
                        lower
                    };
                    types.push(t);
                } else {
                    return Err(Box::new(UnsatisfiableConstraint {
                        var: var.clone(),
                        sub_type: lower_bound,
                        super_type: upper_bound,
                        result,
                    }));
                }
            } else {
                vars.push(var.clone());
                types.push(Ty::Any);
            }
        }
        Ok(Substitution::build(&vars, Some(types), None, None, None))
    }
}

impl fmt::Display for Constraints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let strings: Vec<String> = self
            .dictionary
            .iter()
            .map(|(v, _)| {
                format!(
                    "{} <: {v} <: {}",
                    self.lower_bound(v, false),
                    self.upper_bound(v, false)
                )
            })
            .collect();
        write!(
            f,
            "{}/{} |- {{ {} }}",
            self.unknowns().join(","),
            self.vars.join(","),
            strings.join(", ")
        )
    }
}
