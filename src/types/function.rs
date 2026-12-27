//! `Steep::Interface::Function` and its `Params`: the parameters and the
//! return type of a method, a block, or a proc, with the merges Steep uses
//! for overloads (`+`), unions (`|`), and intersections (`&`).
//!
//! The boundary: these are values. Checking one function against another
//! is the subtyping check's.

use std::fmt;
use std::hash::{Hash, Hasher};

use super::substitution::Substitution;
use super::ty::{FreeVars, Ty, same_map, unordered_hash};
use crate::rbs::ast::Loc;

/// One node of Steep's `PositionalParams` list. The list itself is a `Vec`:
/// Steep's `nil` tail is the empty list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PositionalParam {
    Required(Ty),
    Optional(Ty),
    Rest(Ty),
}

impl PositionalParam {
    pub fn ty(&self) -> &Ty {
        match self {
            PositionalParam::Required(t)
            | PositionalParam::Optional(t)
            | PositionalParam::Rest(t) => t,
        }
    }

    fn map_type(&self, f: &mut dyn FnMut(&Ty) -> Ty) -> PositionalParam {
        match self {
            PositionalParam::Required(t) => PositionalParam::Required(f(t)),
            PositionalParam::Optional(t) => PositionalParam::Optional(f(t)),
            PositionalParam::Rest(t) => PositionalParam::Rest(f(t)),
        }
    }
}

/// A keyword map in the order the keys were written; compared as a Ruby hash.
pub type KeywordMap = Vec<(String, Ty)>;

fn kw_get<'a>(m: &'a KeywordMap, k: &str) -> Option<&'a Ty> {
    m.iter().find(|(n, _)| n == k).map(|(_, t)| t)
}

#[derive(Clone, Debug, Default)]
pub struct KeywordParams {
    pub requireds: KeywordMap,
    pub optionals: KeywordMap,
    pub rest: Option<Ty>,
}

impl PartialEq for KeywordParams {
    fn eq(&self, o: &Self) -> bool {
        same_map(&self.requireds, &o.requireds)
            && same_map(&self.optionals, &o.optionals)
            && self.rest == o.rest
    }
}

impl Eq for KeywordParams {}

impl Hash for KeywordParams {
    fn hash<H: Hasher>(&self, state: &mut H) {
        unordered_hash(self.requireds.iter()).hash(state);
        unordered_hash(self.optionals.iter()).hash(state);
        self.rest.hash(state);
    }
}

fn union(mut types: Vec<Ty>, null: bool) -> Ty {
    if null {
        types.push(Ty::Nil);
    }
    Ty::union(types)
}

fn intersection(types: Vec<Ty>) -> Ty {
    Ty::intersection(types)
}

impl KeywordParams {
    pub fn is_empty(&self) -> bool {
        self.requireds.is_empty() && self.optionals.is_empty() && self.rest.is_none()
    }

    pub fn each_type(&self) -> Vec<&Ty> {
        let mut v: Vec<&Ty> = self.requireds.iter().map(|(_, t)| t).collect();
        v.extend(self.optionals.iter().map(|(_, t)| t));
        v.extend(self.rest.iter());
        v
    }

    pub fn map_type(&self, f: &mut dyn FnMut(&Ty) -> Ty) -> KeywordParams {
        KeywordParams {
            requireds: self
                .requireds
                .iter()
                .map(|(k, t)| (k.clone(), f(t)))
                .collect(),
            optionals: self
                .optionals
                .iter()
                .map(|(k, t)| (k.clone(), f(t)))
                .collect(),
            rest: self.rest.as_ref().map(&mut *f),
        }
    }

    pub fn subst(&self, s: &Substitution) -> KeywordParams {
        self.map_type(&mut |t| t.subst(s))
    }

    pub fn size(&self) -> usize {
        self.requireds.len() + self.optionals.len() + usize::from(self.rest.is_some())
    }

    /// `Set[] + requireds.keys + optionals.keys + ...` of both sides, in
    /// insertion order, which decides the order of the merged hash.
    fn all_keys(&self, other: &KeywordParams) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for (k, _) in self
            .requireds
            .iter()
            .chain(&self.optionals)
            .chain(&other.requireds)
            .chain(&other.optionals)
        {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
        keys
    }

    /// `+`: the keywords of an overload that accepts what either accepts.
    pub fn overload(&self, other: &KeywordParams) -> KeywordParams {
        let mut requireds = KeywordMap::new();
        let mut optionals = KeywordMap::new();
        for key in self.all_keys(other) {
            let (or, oo, orest) = (
                kw_get(&other.requireds, &key),
                kw_get(&other.optionals, &key),
                other.rest.as_ref(),
            );
            if let Some(t) = kw_get(&self.requireds, &key) {
                if let Some(s) = or {
                    requireds.push((key, union(vec![t.clone(), s.clone()], false)));
                } else if let Some(s) = oo.or(orest) {
                    optionals.push((key, union(vec![t.clone(), s.clone()], true)));
                } else {
                    optionals.push((key, union(vec![t.clone()], true)));
                }
            } else if let Some(t) = kw_get(&self.optionals, &key) {
                if let Some(s) = or {
                    optionals.push((key, union(vec![t.clone(), s.clone()], true)));
                } else if let Some(s) = oo.or(orest) {
                    optionals.push((key, union(vec![t.clone(), s.clone()], false)));
                } else {
                    optionals.push((key, t.clone()));
                }
            } else if let Some(t) = &self.rest {
                if let Some(s) = or {
                    optionals.push((key, union(vec![t.clone(), s.clone()], true)));
                } else if let Some(s) = oo {
                    optionals.push((key, union(vec![t.clone(), s.clone()], false)));
                }
            } else if let Some(s) = or {
                optionals.push((key, union(vec![s.clone()], true)));
            } else if let Some(s) = oo {
                optionals.push((key, s.clone()));
            }
        }
        let rest = match (&self.rest, &other.rest) {
            (Some(a), Some(b)) => Some(union(vec![a.clone(), b.clone()], false)),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        KeywordParams {
            requireds,
            optionals,
            rest,
        }
    }

    /// `|`.
    pub fn union(&self, other: &KeywordParams) -> KeywordParams {
        let mut requireds = KeywordMap::new();
        let mut optionals = KeywordMap::new();
        for key in self.all_keys(other) {
            let (or, oo, orest) = (
                kw_get(&other.requireds, &key),
                kw_get(&other.optionals, &key),
                other.rest.as_ref(),
            );
            if let Some(t) = kw_get(&self.requireds, &key) {
                if let Some(s) = or {
                    requireds.push((key, union(vec![t.clone(), s.clone()], false)));
                } else if let Some(s) = oo.or(orest) {
                    optionals.push((key, union(vec![t.clone(), s.clone()], false)));
                } else {
                    optionals.push((key, t.clone()));
                }
            } else if let Some(t) = kw_get(&self.optionals, &key) {
                if let Some(s) = or.or(oo).or(orest) {
                    optionals.push((key, union(vec![t.clone(), s.clone()], false)));
                } else {
                    optionals.push((key, t.clone()));
                }
            } else if let Some(t) = &self.rest {
                if let Some(s) = or.or(oo) {
                    optionals.push((key, union(vec![t.clone(), s.clone()], false)));
                }
            } else if let Some(s) = or.or(oo) {
                optionals.push((key, s.clone()));
            }
        }
        let rest = match (&self.rest, &other.rest) {
            (Some(a), Some(b)) => Some(union(vec![a.clone(), b.clone()], false)),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        KeywordParams {
            requireds,
            optionals,
            rest,
        }
    }

    /// `&`. `None` when one side requires a key the other cannot take.
    pub fn intersection(&self, other: &KeywordParams) -> Option<KeywordParams> {
        let mut requireds = KeywordMap::new();
        let mut optionals = KeywordMap::new();
        for key in self.all_keys(other) {
            let (or, oo, orest) = (
                kw_get(&other.requireds, &key),
                kw_get(&other.optionals, &key),
                other.rest.as_ref(),
            );
            if let Some(t) = kw_get(&self.requireds, &key) {
                let s = or.or(oo).or(orest)?;
                requireds.push((key, intersection(vec![t.clone(), s.clone()])));
            } else if let Some(t) = kw_get(&self.optionals, &key) {
                if let Some(s) = or {
                    requireds.push((key, intersection(vec![t.clone(), s.clone()])));
                } else if let Some(s) = oo.or(orest) {
                    optionals.push((key, intersection(vec![t.clone(), s.clone()])));
                }
            } else if let Some(t) = &self.rest {
                if let Some(s) = or {
                    requireds.push((key, intersection(vec![t.clone(), s.clone()])));
                } else if let Some(s) = oo {
                    optionals.push((key, intersection(vec![t.clone(), s.clone()])));
                }
            } else if or.is_some() {
                return None;
            }
        }
        let rest = match (&self.rest, &other.rest) {
            (Some(a), Some(b)) => Some(intersection(vec![a.clone(), b.clone()])),
            _ => None,
        };
        Some(KeywordParams {
            requireds,
            optionals,
            rest,
        })
    }
}

use PositionalParam::{Optional as Opt, Required as Req, Rest};

fn cons(head: PositionalParam, tail: Vec<PositionalParam>) -> Vec<PositionalParam> {
    let mut v = vec![head];
    v.extend(tail);
    v
}

/// `PositionalParams.merge_for_overload`: `xs + ys`. Never fails.
pub fn merge_for_overload(xs: &[PositionalParam], ys: &[PositionalParam]) -> Vec<PositionalParam> {
    let u = |a: &Ty, b: &Ty, null| union(vec![a.clone(), b.clone()], null);
    match (xs.first(), ys.first()) {
        (Some(Req(x)), Some(Req(y))) => {
            cons(Req(u(x, y, false)), merge_for_overload(&xs[1..], &ys[1..]))
        }
        (Some(Req(x)), Some(Opt(y))) => {
            cons(Opt(u(x, y, true)), merge_for_overload(&xs[1..], &ys[1..]))
        }
        (Some(Req(x)), Some(Rest(y))) => cons(Opt(u(x, y, true)), merge_for_overload(&xs[1..], ys)),
        (Some(Req(x)), None) => cons(
            Opt(union(vec![x.clone()], true)),
            merge_for_overload(&xs[1..], &[]),
        ),
        (Some(Opt(x)), Some(Req(y))) => {
            cons(Opt(u(x, y, true)), merge_for_overload(&xs[1..], &ys[1..]))
        }
        (Some(Opt(x)), Some(Opt(y))) => {
            cons(Opt(u(x, y, false)), merge_for_overload(&xs[1..], &ys[1..]))
        }
        (Some(Opt(x)), Some(Rest(y))) => {
            cons(Opt(u(x, y, false)), merge_for_overload(&xs[1..], ys))
        }
        (Some(Opt(x)), None) => cons(Opt(x.clone()), merge_for_overload(&xs[1..], &[])),
        (Some(Rest(x)), Some(Req(y))) => cons(Opt(u(x, y, true)), merge_for_overload(xs, &ys[1..])),
        (Some(Rest(x)), Some(Opt(y))) => {
            cons(Opt(u(x, y, false)), merge_for_overload(xs, &ys[1..]))
        }
        (Some(Rest(x)), Some(Rest(y))) => vec![Rest(u(x, y, false))],
        (Some(Rest(_)), None) => xs.to_vec(),
        (None, Some(Req(y))) => cons(
            Opt(union(vec![y.clone()], true)),
            merge_for_overload(&[], &ys[1..]),
        ),
        (None, Some(Opt(y))) => cons(Opt(y.clone()), merge_for_overload(&[], &ys[1..])),
        (None, Some(Rest(_))) => ys.to_vec(),
        (None, None) => vec![],
    }
}

/// `PositionalParams.merge_for_union`: `xs | ys`.
pub fn merge_for_union(xs: &[PositionalParam], ys: &[PositionalParam]) -> Vec<PositionalParam> {
    let u = |a: &Ty, b: &Ty| union(vec![a.clone(), b.clone()], false);
    match (xs.first(), ys.first()) {
        (Some(Req(x)), Some(Req(y))) => cons(Req(u(x, y)), merge_for_union(&xs[1..], &ys[1..])),
        (Some(Req(x)), None) => cons(Opt(x.clone()), merge_for_union(&xs[1..], &[])),
        (Some(Req(x)), Some(Opt(y))) => cons(Opt(u(x, y)), merge_for_union(&xs[1..], &ys[1..])),
        (Some(Req(x)), Some(Rest(y))) => cons(Opt(u(x, y)), merge_for_union(&xs[1..], ys)),
        (None, Some(Req(y))) => cons(Opt(y.clone()), merge_for_union(&[], &ys[1..])),
        (None, None) => vec![],
        (None, Some(y @ Opt(_))) => cons(y.clone(), merge_for_union(&[], &ys[1..])),
        (None, Some(Rest(_))) => ys.to_vec(),
        (Some(Opt(x)), Some(Req(y))) => cons(Opt(u(x, y)), merge_for_union(&xs[1..], &ys[1..])),
        (Some(x @ Opt(_)), None) => cons(x.clone(), merge_for_union(&xs[1..], &[])),
        (Some(Opt(x)), Some(Opt(y))) => cons(Opt(u(x, y)), merge_for_union(&xs[1..], &ys[1..])),
        // Steep drops the rest of `ys` here, not the head of `xs` alone.
        (Some(Opt(x)), Some(Rest(y))) => cons(Opt(u(x, y)), merge_for_union(&xs[1..], &ys[1..])),
        (Some(Rest(x)), Some(Req(y))) => cons(Opt(u(x, y)), merge_for_union(xs, &ys[1..])),
        (Some(Rest(_)), None) => xs.to_vec(),
        (Some(Rest(x)), Some(Opt(y))) => cons(Opt(u(x, y)), merge_for_union(xs, &ys[1..])),
        (Some(Rest(x)), Some(Rest(y))) => vec![Rest(u(x, y))],
    }
}

/// `PositionalParams.merge_for_intersection`: `xs & ys`, `None` where Steep raises.
pub fn merge_for_intersection(
    xs: &[PositionalParam],
    ys: &[PositionalParam],
) -> Option<Vec<PositionalParam>> {
    let i = |a: &Ty, b: &Ty| intersection(vec![a.clone(), b.clone()]);
    Some(match (xs.first(), ys.first()) {
        (Some(Req(x)), Some(Req(y))) => {
            cons(Req(i(x, y)), merge_for_intersection(&xs[1..], &ys[1..])?)
        }
        (Some(Req(_)), None) => return None,
        (Some(Req(x)), Some(Opt(y))) => {
            cons(Req(i(x, y)), merge_for_intersection(&xs[1..], &ys[1..])?)
        }
        (Some(Req(x)), Some(Rest(y))) => cons(Req(i(x, y)), merge_for_intersection(&xs[1..], ys)?),
        (None, Some(Req(_))) => return None,
        (None, _) => vec![],
        (Some(Opt(x)), Some(Req(y))) => {
            cons(Req(i(x, y)), merge_for_intersection(&xs[1..], &ys[1..])?)
        }
        (Some(Opt(_)), None) => vec![],
        (Some(Opt(x)), Some(Opt(y))) => {
            cons(Opt(i(x, y)), merge_for_intersection(&xs[1..], &ys[1..])?)
        }
        (Some(Opt(x)), Some(Rest(y))) => cons(Opt(i(x, y)), merge_for_intersection(&xs[1..], ys)?),
        (Some(Rest(x)), Some(Req(y))) => cons(Req(i(x, y)), merge_for_intersection(xs, &ys[1..])?),
        (Some(Rest(_)), None) => vec![],
        (Some(Rest(x)), Some(Opt(y))) => cons(Opt(i(x, y)), merge_for_intersection(xs, &ys[1..])?),
        (Some(Rest(x)), Some(Rest(y))) => vec![Rest(i(x, y))],
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Params {
    pub positional: Vec<PositionalParam>,
    pub keywords: KeywordParams,
}

impl Params {
    /// `Params.build`.
    pub fn build(
        required: Vec<Ty>,
        optional: Vec<Ty>,
        rest: Option<Ty>,
        required_keywords: KeywordMap,
        optional_keywords: KeywordMap,
        rest_keywords: Option<Ty>,
    ) -> Params {
        let mut positional: Vec<PositionalParam> = required.into_iter().map(Req).collect();
        positional.extend(optional.into_iter().map(Opt));
        positional.extend(rest.map(Rest));
        Params {
            positional,
            keywords: KeywordParams {
                requireds: required_keywords,
                optionals: optional_keywords,
                rest: rest_keywords,
            },
        }
    }

    /// The leading required parameters.
    pub fn required(&self) -> Vec<&Ty> {
        self.positional
            .iter()
            .map_while(|p| match p {
                Req(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    /// The optional parameters after the leading required ones.
    pub fn optional(&self) -> Vec<&Ty> {
        let mut v = Vec::new();
        for p in &self.positional {
            match p {
                Req(_) => {}
                Opt(t) => v.push(t),
                Rest(_) => break,
            }
        }
        v
    }

    pub fn rest(&self) -> Option<&Ty> {
        self.positional.iter().find_map(|p| match p {
            Rest(t) => Some(t),
            _ => None,
        })
    }

    pub fn required_keywords(&self) -> &KeywordMap {
        &self.keywords.requireds
    }

    pub fn optional_keywords(&self) -> &KeywordMap {
        &self.keywords.optionals
    }

    pub fn rest_keywords(&self) -> Option<&Ty> {
        self.keywords.rest.as_ref()
    }

    pub fn has_positional(&self) -> bool {
        !self.positional.is_empty()
    }

    pub fn has_keywords(&self) -> bool {
        !self.keywords.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        !self.has_positional() && !self.has_keywords()
    }

    /// `optional?`: every argument may be left out.
    pub fn all_optional(&self) -> bool {
        self.required().is_empty() && self.keywords.requireds.is_empty()
    }

    /// `flat_unnamed_params`: the required and optional positionals, rest left out.
    pub fn flat_unnamed_params(&self) -> Vec<(bool, &Ty)> {
        self.positional
            .iter()
            .filter_map(|p| match p {
                Req(t) => Some((true, t)),
                Opt(t) => Some((false, t)),
                Rest(_) => None,
            })
            .collect()
    }

    /// `flat_keywords`: required then optional, a later key overwriting.
    pub fn flat_keywords(&self) -> KeywordMap {
        let mut m = self.keywords.requireds.clone();
        for (k, t) in &self.keywords.optionals {
            match m.iter_mut().find(|(n, _)| n == k) {
                Some(e) => e.1 = t.clone(),
                None => m.push((k.clone(), t.clone())),
            }
        }
        m
    }

    pub fn each_type(&self) -> Vec<&Ty> {
        let mut v: Vec<&Ty> = self.positional.iter().map(|p| p.ty()).collect();
        v.extend(self.keywords.each_type());
        v
    }

    pub fn free_variables(&self) -> FreeVars {
        let mut set = FreeVars::new();
        for t in self.each_type() {
            t.collect_free_variables(&mut set);
        }
        set
    }

    pub fn closed(&self) -> bool {
        self.each_type()
            .iter()
            .all(|t| t.free_variables().is_empty())
    }

    pub fn size(&self) -> usize {
        self.positional.len() + self.keywords.size()
    }

    pub(super) fn affected_by(&self, s: &Substitution) -> bool {
        self.positional.iter().any(|p| s.applies_to(p.ty()))
            || self.keywords.requireds.iter().any(|(_, t)| s.applies_to(t))
            || self.keywords.optionals.iter().any(|(_, t)| s.applies_to(t))
            || self.keywords.rest.iter().any(|t| s.applies_to(t))
    }

    pub fn subst(&self, s: &Substitution) -> Params {
        if s.is_empty() || self.is_empty() {
            return self.clone();
        }
        let positional = if self.positional.iter().any(|p| s.applies_to(p.ty())) {
            self.positional.iter().map(|p| p.map_type(&mut |t| t.subst(s))).collect()
        } else {
            self.positional.clone()
        };
        let keywords = if self.keywords.each_type().iter().any(|t| s.applies_to(t)) {
            self.keywords.subst(s)
        } else {
            self.keywords.clone()
        };
        Params { positional, keywords }
    }

    pub fn map_type(&self, f: &mut dyn FnMut(&Ty) -> Ty) -> Params {
        Params {
            positional: self.positional.iter().map(|p| p.map_type(f)).collect(),
            keywords: self.keywords.map_type(f),
        }
    }

    pub fn without_keywords(&self) -> Params {
        Params {
            positional: self.positional.clone(),
            keywords: KeywordParams::default(),
        }
    }

    /// `drop_first`. `None` where Steep raises on empty params.
    pub fn drop_first(&self) -> Option<Params> {
        if self.has_positional() {
            Some(Params {
                positional: self.positional[1..].to_vec(),
                keywords: self.keywords.clone(),
            })
        } else if self.has_keywords() {
            Some(self.without_keywords())
        } else {
            None
        }
    }

    /// `+`: the parameters of an overload that accepts what either accepts.
    pub fn overload(&self, other: &Params) -> Params {
        Params {
            positional: merge_for_overload(&self.positional, &other.positional),
            keywords: self.keywords.overload(&other.keywords),
        }
    }

    /// `&`: accepts what both accept; `None` when Steep cannot compute it.
    pub fn intersection(&self, other: &Params) -> Option<Params> {
        let positional = merge_for_intersection(&self.positional, &other.positional)?;
        let keywords = self.keywords.intersection(&other.keywords)?;
        Some(Params {
            positional,
            keywords,
        })
    }

    /// `|`: accepts what either accepts.
    pub fn union(&self, other: &Params) -> Option<Params> {
        Some(Params {
            positional: merge_for_union(&self.positional, &other.positional),
            keywords: self.keywords.union(&other.keywords),
        })
    }
}

impl fmt::Display for Params {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<String> = self.required().iter().map(|t| t.to_string()).collect();
        parts.extend(self.optional().iter().map(|t| format!("?{t}")));
        parts.extend(self.rest().map(|t| format!("*{t}")));
        parts.extend(
            self.keywords
                .requireds
                .iter()
                .map(|(n, t)| format!("{n}: {t}")),
        );
        parts.extend(
            self.keywords
                .optionals
                .iter()
                .map(|(n, t)| format!("?{n}: {t}")),
        );
        parts.extend(self.keywords.rest.iter().map(|t| format!("**{t}")));
        write!(f, "({})", parts.join(", "))
    }
}

#[derive(Clone, Debug)]
pub struct Function {
    /// `None` for an untyped function, `(?)`.
    pub params: Option<Params>,
    pub return_type: Ty,
    /// Where the method type was written. Not part of equality.
    pub location: Option<Loc>,
}

impl PartialEq for Function {
    fn eq(&self, o: &Self) -> bool {
        self.params == o.params && self.return_type == o.return_type
    }
}

impl Eq for Function {}

impl Hash for Function {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.params.hash(state);
        self.return_type.hash(state);
    }
}

impl Function {
    pub fn new(params: Option<Params>, return_type: Ty) -> Function {
        Function {
            params,
            return_type,
            location: None,
        }
    }

    pub fn free_variables(&self) -> FreeVars {
        let mut set = self
            .params
            .as_ref()
            .map(|p| p.free_variables())
            .unwrap_or_default();
        self.return_type.collect_free_variables(&mut set);
        set
    }

    pub fn subst(&self, s: &Substitution) -> Function {
        if s.is_empty() {
            return self.clone();
        }
        Function {
            params: self.params.as_ref().map(|p| p.subst(s)),
            return_type: self.return_type.subst(s),
            location: self.location,
        }
    }

    /// `each_type` (also `each_child`): parameters, then the return type.
    pub fn each_type(&self) -> Vec<&Ty> {
        let mut v = self
            .params
            .as_ref()
            .map(|p| p.each_type())
            .unwrap_or_default();
        v.push(&self.return_type);
        v
    }

    pub fn map_type(&self, f: &mut dyn FnMut(&Ty) -> Ty) -> Function {
        Function {
            params: self.params.as_ref().map(|p| p.map_type(f)),
            return_type: f(&self.return_type),
            location: self.location,
        }
    }

    /// `accept_one_arg?`. Steep tests whether the tail list is a `Required`
    /// node, which it never is, so any positional head accepts one argument.
    pub fn accept_one_arg(&self) -> bool {
        match &self.params {
            Some(p) => p.keywords.requireds.is_empty() && p.has_positional(),
            None => false,
        }
    }

    pub fn closed(&self) -> bool {
        match &self.params {
            Some(p) => p.closed() && self.return_type.free_variables().is_empty(),
            None => self.return_type.free_variables().is_empty(),
        }
    }
}

impl fmt::Display for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.params {
            Some(p) => write!(f, "{p} -> {}", self.return_type),
            None => write!(f, "(?) -> {}", self.return_type),
        }
    }
}
