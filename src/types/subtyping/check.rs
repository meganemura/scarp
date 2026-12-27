//! `Subtyping::Check`: whether one type is a subtype of another, as a
//! result tree, collecting constraints on unknown variables on the way.
//! Each case follows `check_type0` of Steep 2.2.0, in its order: the first
//! case that matches decides, which is what makes Steep's answers.
//!
//! The boundary: ancestors, type parameter variances, alias bodies, and
//! shapes come from the `Hierarchy`; the logger calls are left out.

use crate::hashed::HashSet;
use std::rc::Rc;
use std::sync::OnceLock;

use super::cache::{Cache, CacheKey, ContextId, NO_CONTEXT, context_id};
use super::constraints::Constraints;
use super::relation::{IntoOperand, Operand, Relation};
use super::result::{AllBuilder, AnyBuilder, AnyRelation, CheckResult, FailureError, Res};
use super::variable_variance::VariableVariance;
use crate::rbs::ast::{Type as RbsType, Variance};
use crate::types::builtin;
use crate::types::factory::{name_kind, rbs_sub};
use crate::types::{
    Ancestor, Block, BuilderConfig, Entry, Factory, FreeVar, Function, Hierarchy, Lit, MethodType,
    NameKind, Params, Shape, Substitution, Ty, TypeParam,
};

/// `ABORT_LIMIT`: how many relations may be under check at once before the
/// check gives up on a loop.
pub fn abort_limit() -> usize {
    static LIMIT: OnceLock<usize> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        std::env::var("STEEP_SUBTYPING_ABORT_LIMIT")
            .ok()
            .map(|s| ruby_to_i(&s))
            .unwrap_or(50)
    })
}

/// `String#to_i`: the leading digits, 0 when there are none.
fn ruby_to_i(s: &str) -> usize {
    s.trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

/// What `expand_block_given` answers: `true`, a block relation, or a failure.
enum BlockGiven {
    Neither,
    Pair(Box<Relation<Block>>),
    Fail(Res),
}

pub struct Check<'h> {
    pub factory: Factory<'h>,
    pub cache: Cache,
    bounds: Vec<Vec<(String, Option<Ty>)>>,
    self_type: Option<Ty>,
    instance_type: Option<Ty>,
    class_type: Option<Ty>,
    /// `context_id` of the three types above.
    context: ContextId,
    constraints: Option<Constraints>,
    assumptions: Option<HashSet<Relation<Ty>>>,
}

fn rel<T: Clone>(sub: T, sup: T) -> Relation<T> {
    Relation::new(sub, sup)
}

fn success(r: AnyRelation) -> Res {
    CheckResult::success_of(r)
}

fn failure(r: AnyRelation, e: FailureError) -> Res {
    CheckResult::failure_of(r, e)
}

fn unknown_pair(r: AnyRelation) -> Res {
    let relation = r.clone();
    failure(r, FailureError::UnknownPair { relation })
}

impl<'h> Check<'h> {
    pub fn new(hierarchy: &'h dyn Hierarchy) -> Check<'h> {
        Check {
            factory: Factory::new(hierarchy),
            cache: Cache::default(),
            bounds: vec![],
            self_type: None,
            instance_type: None,
            class_type: None,
            context: NO_CONTEXT,
            constraints: None,
            assumptions: None,
        }
    }

    fn hierarchy(&self) -> &'h dyn Hierarchy {
        self.factory.hierarchy
    }

    /// `with_context`: runs `f` with the given `self`, `instance`, and
    /// `class` types and constraints, which `f` may add to.
    pub fn with_context<R>(
        &mut self,
        self_type: Ty,
        instance_type: Option<Ty>,
        class_type: Option<Ty>,
        constraints: &mut Constraints,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.context = context_id(
            Some(self_type.clone()),
            instance_type.clone(),
            class_type.clone(),
        );
        self.self_type = Some(self_type);
        self.instance_type = instance_type;
        self.class_type = class_type;
        self.constraints = Some(std::mem::take(constraints));
        self.assumptions = Some(HashSet::default());
        let r = f(self);
        *constraints = self.constraints.take().unwrap_or_default();
        self.self_type = None;
        self.instance_type = None;
        self.class_type = None;
        self.context = NO_CONTEXT;
        self.assumptions = None;
        r
    }

    /// `push_variable_bounds`: the upper bound of each variable while `f`
    /// runs. A variable may be bound without an upper bound.
    pub fn push_variable_bounds<R>(
        &mut self,
        bounds: Vec<(String, Option<Ty>)>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.bounds.push(bounds);
        let r = f(self);
        self.bounds.pop();
        r
    }

    /// `push_variable_bounds` for a caller that runs more than a closure of
    /// the check between the push and the pop; `pop_variable_bounds` ends it.
    pub fn push_bounds(&mut self, bounds: Vec<(String, Option<Ty>)>) {
        self.bounds.push(bounds);
    }

    pub fn pop_bounds(&mut self) {
        self.bounds.pop();
    }

    pub fn bounds_len(&self) -> usize {
        self.bounds.len()
    }

    /// Leaves a check that an RBS error ended by unwinding, with the first `bounds` frames of
    /// `push_bounds` the caller still stands in. What the check found so far stays cached.
    pub fn leave_unfinished(&mut self, bounds: usize) {
        let mut frames = std::mem::take(&mut self.bounds);
        frames.truncate(bounds);
        let cache = std::mem::take(&mut self.cache);
        *self = Check {
            cache,
            bounds: frames,
            ..Check::new(self.factory.hierarchy)
        };
    }

    pub fn type_param_bounds(params: &[TypeParam]) -> Vec<(String, Option<Ty>)> {
        params
            .iter()
            .map(|p| (p.name.clone(), p.upper_bound.clone()))
            .collect()
    }

    /// `variable_upper_bound`: the innermost binding of `name` decides,
    /// even when it has no bound.
    pub fn variable_upper_bound(&self, name: &str) -> Option<Ty> {
        for frame in self.bounds.iter().rev() {
            if let Some((_, b)) = frame.iter().find(|(n, _)| n == name) {
                return b.clone();
            }
        }
        None
    }

    pub fn variable_upper_bounds(&self) -> Vec<(String, Option<Ty>)> {
        let mut out: Vec<(String, Option<Ty>)> = Vec::new();
        for frame in &self.bounds {
            for (n, b) in frame {
                match out.iter_mut().find(|(m, _)| m == n) {
                    Some(e) => e.1 = b.clone(),
                    None => out.push((n.clone(), b.clone())),
                }
            }
        }
        out
    }

    fn self_type(&self) -> Ty {
        self.self_type
            .clone()
            .expect("self_type is set by with_context")
    }

    fn instance_type(&self) -> Ty {
        self.instance_type.clone().unwrap_or(Ty::Instance)
    }

    fn class_type(&self) -> Ty {
        self.class_type.clone().unwrap_or(Ty::Class)
    }

    fn constraints(&mut self) -> &mut Constraints {
        self.constraints
            .as_mut()
            .expect("constraints are set by with_context")
    }

    fn unknown(&self, var: &str) -> bool {
        self.constraints.as_ref().is_some_and(|c| c.unknown(var))
    }

    /// `instance_super_types`: the direct ancestors of an instance type,
    /// with its arguments applied.
    pub fn instance_super_types(&self, name: &crate::rbs::ast::TypeName, args: &[Ty]) -> Vec<Ty> {
        let ancestors = self.hierarchy().one_instance_ancestors(name);
        let subst: Option<Vec<(String, RbsType)>> = if args.is_empty() {
            None
        } else {
            let params = ancestors.params.clone().unwrap_or_default();
            Some(
                params
                    .into_iter()
                    .zip(args.iter().map(|t| self.factory.type_1(t)))
                    .collect(),
            )
        };
        let mut list: Vec<&Ancestor> = Vec::new();
        list.extend(ancestors.super_class.iter());
        list.extend(ancestors.included_modules.iter());
        list.extend(ancestors.included_interfaces.iter());
        list.extend(ancestors.prepended_modules.iter());
        list.extend(ancestors.extended_modules.iter());
        list.extend(ancestors.extended_interfaces.iter());
        list.into_iter()
            .map(|a| self.ancestor_type(a, subst.as_deref()))
            .collect()
    }

    /// `singleton_super_types`: the direct ancestors of a singleton type.
    pub fn singleton_super_types(&self, name: &crate::rbs::ast::TypeName) -> Vec<Ty> {
        let ancestors = self.hierarchy().one_singleton_ancestors(name);
        let mut list: Vec<&Ancestor> = Vec::new();
        list.extend(ancestors.super_class.iter());
        list.extend(ancestors.self_types.iter());
        list.extend(ancestors.included_modules.iter());
        list.extend(ancestors.included_interfaces.iter());
        list.extend(ancestors.prepended_modules.iter());
        list.extend(ancestors.extended_modules.iter());
        list.extend(ancestors.extended_interfaces.iter());
        list.into_iter()
            .map(|a| self.ancestor_type(a, None))
            .collect()
    }

    fn ancestor_type(&self, a: &Ancestor, subst: Option<&[(String, RbsType)]>) -> Ty {
        match a {
            Ancestor::Instance { name, args } => {
                let args: Vec<Ty> = args
                    .iter()
                    .map(|t| match subst {
                        Some(s) => self.factory.ty(&rbs_sub(t, s)),
                        None => self.factory.ty(t),
                    })
                    .collect();
                if name_kind(name) == NameKind::Interface {
                    Ty::interface(name.clone(), args)
                } else {
                    Ty::instance(name.clone(), args)
                }
            }
            Ancestor::Singleton { name } => Ty::singleton(name.clone()),
        }
    }

    /// `check`: whether `relation` holds in the given context. Constraints
    /// on the unknowns of `constraints` are added to it.
    pub fn check(
        &mut self,
        relation: Relation<Ty>,
        constraints: &mut Constraints,
        self_type: Ty,
        instance_type: Option<Ty>,
        class_type: Option<Ty>,
    ) -> Res {
        self.with_context(self_type, instance_type, class_type, constraints, |c| {
            c.check_type(relation)
        })
    }

    pub fn check_type(&mut self, relation: Relation<Ty>) -> Res {
        if self.assumptions.as_ref().map_or(0, |a| a.len()) > abort_limit() {
            return failure(relation.any(), FailureError::LoopAbort);
        }
        // Steep answers these without a cache or an assumption, so none of them counts towards
        // the abort limit.
        let (sub, sup) = (&relation.sub_type, &relation.super_type);
        if sub == sup {
            return success(relation.any());
        }
        if matches!(sub, Ty::Any) || matches!(sup, Ty::Any) {
            // Steep adds no bound for untyped, so `both: [A] (A, A) -> A` gives `both(1, x)` the
            // type `Integer`. That is a join that leaves an untyped arm out.
            if crate::exact_joins::enabled()
                && let Ty::Var(name) = sup
                && self.unknown(name)
            {
                let any = sub.clone();
                let name = name.clone();
                self.constraints().add(&name, Some(&any), None, false);
            }
            return success(relation.any());
        }
        if matches!(sup, Ty::Void | Ty::Top) || matches!(sub, Ty::Bot) {
            return success(relation.any());
        }
        let mut fvs = relation.sub_type.free_variables();
        fvs.extend(relation.super_type.free_variables());
        // A relation with no free variables, `self`, `instance`, and `class` among them, has
        // one answer in every context.
        let key: CacheKey = if fvs.is_empty() {
            (relation.clone(), NO_CONTEXT, Vec::new())
        } else {
            (relation.clone(), self.context, self.cache_bounds(&relation))
        };
        if let Some(cached) = self.cache.get(&key)
            && !fvs
                .iter()
                .any(|v| matches!(v, FreeVar::Var(n) if self.unknown(n)))
        {
            return cached.clone();
        }
        if self
            .assumptions
            .as_ref()
            .is_some_and(|a| a.contains(&relation))
        {
            return success(relation.any());
        }
        self.assumptions
            .as_mut()
            .expect("assumptions are set by with_context")
            .insert(relation.clone());
        let result = self.check_type0(&relation);
        let kept = if result.success() {
            success(relation.any())
        } else {
            result.clone()
        };
        self.cache.insert(key, kept);
        if let Some(a) = self.assumptions.as_mut() {
            a.remove(&relation);
        }
        result
    }

    fn cache_bounds(&self, relation: &Relation<Ty>) -> Vec<(String, Ty)> {
        let mut vars = relation.sub_type.free_variables();
        vars.extend(relation.super_type.free_variables());
        vars.iter()
            .filter_map(|v| match v {
                FreeVar::Var(n) => self.variable_upper_bound(n).map(|b| (n.clone(), b)),
                _ => None,
            })
            .collect()
    }

    fn sort_by_hole_path<'a>(&self, types: &'a [Ty]) -> Vec<&'a Ty> {
        let mut v: Vec<(f64, &Ty)> = types
            .iter()
            .map(|t| {
                (
                    self.hole_path(t)
                        .map_or(f64::NEG_INFINITY, |p| -(p.len() as f64)),
                    t,
                )
            })
            .collect();
        v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        v.into_iter().map(|(_, t)| t).collect()
    }

    fn shape_of(&self, t: &Ty) -> Option<Shape> {
        let config = BuilderConfig {
            self_type: Some(t.clone()),
            class_type: None,
            instance_type: None,
            variable_bounds: self.variable_upper_bounds(),
        };
        self.hierarchy().shape(t, &config).map(|s| s.public_shape())
    }

    fn check_type0(&mut self, relation: &Relation<Ty>) -> Res {
        let sub = &relation.sub_type;
        let sup = &relation.super_type;
        let any_rel = relation.any();
        let true_false = || Ty::union(vec![builtin::true_type(), builtin::false_type()]);

        if self.same_type(relation) {
            return success(any_rel);
        }
        if matches!(sup, Ty::Boolean) {
            let child = self.check_type(rel(sub.clone(), true_false()));
            return CheckResult::expand(any_rel, child);
        }
        if matches!(sub, Ty::Boolean | Ty::Logic(_)) {
            let child = self.check_type(rel(true_false(), sup.clone()));
            return CheckResult::expand(any_rel, child);
        }
        let instance_type = self.instance_type();
        if matches!(sub, Ty::Instance) && !matches!(instance_type, Ty::Instance) {
            let child = self.check_type(rel(instance_type, sup.clone()));
            return CheckResult::expand(any_rel, child);
        }
        if matches!(sup, Ty::Instance) && !matches!(instance_type, Ty::Instance) {
            let r = rel(sub.clone(), instance_type);
            let mut all = AllBuilder::new(any_rel);
            all.add_each(vec![r.any(), r.flip().any()], |x| {
                Some(self.check_type(type_relation(x)))
            });
            return all.finish();
        }
        // Steep tests the instance type, not the class type, in both of these.
        if matches!(sub, Ty::Class) && !matches!(instance_type, Ty::Class) {
            let child = self.check_type(rel(self.class_type(), sup.clone()));
            return CheckResult::expand(any_rel, child);
        }
        if matches!(sup, Ty::Class) && !matches!(instance_type, Ty::Class) {
            let r = rel(sub.clone(), self.class_type());
            let mut all = AllBuilder::new(any_rel);
            all.add_each(vec![r.any(), r.flip().any()], |x| {
                Some(self.check_type(type_relation(x)))
            });
            return all.finish();
        }
        if sub.is_alias() {
            let child = self.check_type(rel(self.factory.expand_alias(sub), sup.clone()));
            return CheckResult::expand(any_rel, child);
        }
        if sup.is_alias() {
            let child = self.check_type(rel(sub.clone(), self.factory.expand_alias(sup)));
            return CheckResult::expand(any_rel, child);
        }
        if let Ty::Var(name) = sup
            && self.unknown(name)
        {
            if let Some(ub) = self.variable_upper_bound(name) {
                let child = self.check_type(rel(sub.clone(), ub));
                let result = CheckResult::expand(any_rel, child);
                if result.success() {
                    self.constraints().add(name, Some(sub), None, false);
                }
                return result;
            }
            self.constraints().add(name, Some(sub), None, false);
            return success(any_rel);
        }
        if let Ty::Var(name) = sub {
            if self.unknown(name) {
                self.constraints().add(name, None, Some(sup), false);
                return success(any_rel);
            }
            if let Some(ub) = self.variable_upper_bound(name) {
                let child = self.check_type(rel(ub, sup.clone()));
                return CheckResult::expand(any_rel, child);
            }
        }
        if let (Ty::Intersection(subs), Ty::Union(sups)) = (sub, sup) {
            let mut base = AnyBuilder::new(any_rel.clone());
            // The supertype is expanded first, the subtype if that fails.
            base.add(any_rel.clone(), |_| {
                let mut any = AnyBuilder::new(any_rel.clone());
                for s in self.sort_by_hole_path(sups) {
                    let r = rel(sub.clone(), s.clone());
                    any.add(r.any(), |_| self.check_type(r.clone()));
                }
                any.finish()
            });
            base.add(any_rel.clone(), |_| {
                let mut any = AnyBuilder::new(any_rel.clone());
                for s in self.sort_by_hole_path(subs) {
                    let r = rel(s.clone(), sup.clone());
                    any.add(r.any(), |_| self.check_type(r.clone()));
                }
                any.finish()
            });
            return base.finish();
        }
        if let Ty::Intersection(sups) = sup {
            let mut all = AllBuilder::new(any_rel);
            for s in sups.iter() {
                let r = rel(sub.clone(), s.clone());
                all.check_or_skip(|| r.any(), || self.check_type(r.clone()));
            }
            return all.finish();
        }
        if let Ty::Union(subs) = sub {
            let mut all = AllBuilder::new(any_rel);
            for s in subs.iter() {
                let r = rel(s.clone(), sup.clone());
                all.check_or_skip(|| r.any(), || self.check_type(r.clone()));
            }
            return all.finish();
        }
        if let Ty::Intersection(subs) = sub {
            let mut any = AnyBuilder::new(any_rel);
            for s in self.sort_by_hole_path(subs) {
                let r = rel(s.clone(), sup.clone());
                any.add(r.any(), |_| self.check_type(r.clone()));
            }
            return any.finish();
        }
        if let Ty::Union(sups) = sup {
            // A literal is a member of a union of literals without a test of the branches,
            // unless a free variable of the union could take a bound from one.
            if matches!(sub, Ty::Literal(_))
                && sup.free_variables().is_empty()
                && sups.contains(sub)
            {
                return success(any_rel);
            }
            let mut any = AnyBuilder::new(any_rel);
            for s in self.sort_by_hole_path(sups) {
                let r = rel(sub.clone(), s.clone());
                any.add(r.any(), |_| self.check_type(r.clone()));
            }
            return any.finish();
        }
        if matches!(sub, Ty::SelfType) && !matches!(self.self_type(), Ty::SelfType) {
            let child = self.check_type(rel(self.self_type(), sup.clone()));
            return CheckResult::expand(any_rel, child);
        }
        if matches!(
            sup,
            Ty::Name {
                kind: NameKind::Interface,
                ..
            }
        ) {
            let Some(sub_shape) = self.shape_of(sub) else {
                return unknown_pair(any_rel);
            };
            let Some(sup_shape) = self.shape_of(sup) else {
                return unknown_pair(any_rel);
            };
            let child = self.check_interface(&rel(sub_shape, sup_shape));
            return CheckResult::expand(any_rel, child);
        }
        if let (
            Ty::Name {
                kind: k1,
                name: n1,
                args: a1,
            },
            Ty::Name {
                kind: k2, name: n2, ..
            },
        ) = (sub, sup)
        {
            if n1 == n2 && k1 == k2 {
                if arg_type(sub) && arg_type(sup) {
                    return self.check_type_arg(relation);
                }
                return success(any_rel);
            }
            let possible = match k1 {
                NameKind::Instance => self.instance_super_types(n1, a1),
                NameKind::Singleton => self.singleton_super_types(n1),
                _ => vec![],
            };
            if possible.is_empty() {
                return unknown_pair(any_rel);
            }
            let mut any = AnyBuilder::new(any_rel);
            for t in possible {
                let r = rel(t, sup.clone());
                any.add(r.any(), |_| self.check_type(r.clone()));
            }
            return any.finish();
        }
        if let (Ty::Proc(sp), Ty::Proc(pp)) = (sub, sup) {
            let name = "__proc__";
            let mut all = AllBuilder::new(any_rel.clone());
            let fr = rel(sp.ty.clone(), pp.ty.clone());
            all.add(fr.any(), |_| Some(self.check_function(name, &fr)));
            let binding = self.check_self_type_binding(
                &any_rel,
                sp.self_type.as_ref(),
                pp.self_type.as_ref(),
            );
            all.add_result(binding);
            let br = rel(sp.block.clone(), pp.block.clone());
            all.add(br.any(), |_| match self.expand_block_given(name, &br) {
                BlockGiven::Pair(ret) => {
                    let mut inner = AllBuilder::new(ret.any());
                    let b = self.check_self_type_binding(
                        &ret.any(),
                        ret.super_type.self_type.as_ref(),
                        ret.sub_type.self_type.as_ref(),
                    );
                    inner.add_result(b);
                    let fr = ret.map(|b| b.ty.clone());
                    inner.add(fr.any(), |_| Some(self.check_function(name, &fr.flip())));
                    Some(inner.finish())
                }
                BlockGiven::Fail(r) => Some(r),
                BlockGiven::Neither => None,
            });
            return all.finish();
        }
        if let (Ty::Tuple(t1), Ty::Tuple(t2)) = (sub, sup) {
            if t1.len() == t2.len() {
                let mut all = AllBuilder::new(any_rel);
                for (a, b) in t1.iter().zip(t2.iter()) {
                    let r = rel(a.clone(), b.clone());
                    all.check_or_skip(|| r.any(), || self.check_type(r.clone()));
                }
                return all.finish();
            }
            return unknown_pair(any_rel);
        }
        if let Ty::Tuple(ts) = sub {
            if let Some(Ty::Name { args, .. }) = builtin::ARRAY.instance_type_of(sup) {
                let element = Ty::union(ts.to_vec());
                let child = self.check_type(rel(element, args[0].clone()));
                return CheckResult::expand(any_rel, child);
            }
            let mut any = AnyBuilder::new(any_rel);
            let array = builtin::ARRAY.instance_type(vec![Ty::union(ts.to_vec())]);
            let r = rel(array, sup.clone());
            any.add(r.any(), |_| self.check_type(r.clone()));
            if let Some(shapes) = self.shape_relation(relation) {
                any.add(shapes.any(), |_| self.check_interface(&shapes));
            }
            return any.finish();
        }
        if let (Ty::Record(r1), Ty::Record(r2)) = (sub, sup) {
            let mut all = AllBuilder::new(any_rel.clone());
            let mut unchecked: Vec<&Lit> = r1.elements.iter().map(|(k, _)| k).collect();
            for (key, super_element) in &r2.elements {
                let sub_element = r1.get(key);
                if r2.required(key) {
                    let r = rel(
                        sub_element.cloned().unwrap_or(Ty::Nil),
                        super_element.clone(),
                    );
                    all.check_or_skip(|| r.any(), || self.check_type(r.clone()));
                } else if let Some(se) = sub_element {
                    let r = rel(se.clone(), super_element.clone());
                    all.check_or_skip(|| r.any(), || self.check_type(r.clone()));
                }
                unchecked.retain(|k| *k != key);
            }
            if !unchecked.is_empty() {
                return unknown_pair(any_rel);
            }
            return all.finish();
        }
        if let Ty::Record(r1) = sub {
            let mut any = AnyBuilder::new(any_rel);
            let key_type = Ty::union(
                r1.elements
                    .iter()
                    .map(|(k, _)| Ty::Literal(k.clone()))
                    .collect(),
            );
            let value_type = Ty::union(r1.elements.iter().map(|(_, v)| v.clone()).collect());
            let hash = builtin::HASH.instance_type(vec![key_type, value_type]);
            let r = rel(hash, sup.clone());
            any.add(r.any(), |_| self.check_type(r.clone()));
            if let Some(shapes) = self.shape_relation(relation) {
                any.add(shapes.any(), |_| self.check_interface(&shapes));
            }
            return any.finish();
        }
        if matches!(sub, Ty::Proc(_)) && builtin::PROC.instance_type_of(sup).is_some() {
            return success(any_rel);
        }
        if let Ty::Literal(l) = sup {
            return match l {
                Lit::Bool(true) if builtin::TRUE_CLASS.instance_type_of(sub).is_some() => {
                    success(any_rel)
                }
                Lit::Bool(false) if builtin::FALSE_CLASS.instance_type_of(sub).is_some() => {
                    success(any_rel)
                }
                _ => unknown_pair(any_rel),
            };
        }
        if matches!(sup, Ty::Nil) && builtin::NIL_CLASS.instance_type_of(sub).is_some() {
            return success(any_rel);
        }
        if let Ty::Literal(l) = sub {
            let child = self.check_type(rel(Ty::literal_back_type(l), sup.clone()));
            return CheckResult::expand(any_rel, child);
        }
        unknown_pair(any_rel)
    }

    /// The shapes of both sides, or `None` when either has none.
    fn shape_relation(&self, relation: &Relation<Ty>) -> Option<Relation<Shape>> {
        let sub = self.shape_of(&relation.sub_type)?;
        let sup = self.shape_of(&relation.super_type)?;
        Some(rel(sub, sup))
    }

    fn check_type_arg(&mut self, relation: &Relation<Ty>) -> Res {
        let (
            Ty::Name { args: sub_args, .. },
            Ty::Name {
                name: sup_name,
                args: sup_args,
                ..
            },
        ) = (&relation.sub_type, &relation.super_type)
        else {
            unreachable!("check_type_arg takes two applied names")
        };
        // Steep raises when the definition has fewer parameters than the
        // arguments; scarp checks the extra arguments as invariant.
        let params = self.hierarchy().type_params(sup_name).unwrap_or_default();
        let mut all = AllBuilder::new(relation.any());
        for (i, (sub_arg, sup_arg)) in sub_args.iter().zip(sup_args.iter()).enumerate() {
            match params.get(i).map_or(Variance::Invariant, |p| p.variance) {
                Variance::Covariant => {
                    let r = rel(sub_arg.clone(), sup_arg.clone());
                    all.check_or_skip(|| r.any(), || self.check_type(r.clone()));
                }
                Variance::Contravariant => {
                    let r = rel(sup_arg.clone(), sub_arg.clone());
                    all.check_or_skip(|| r.any(), || self.check_type(r.clone()));
                }
                Variance::Invariant => {
                    let r = rel(sub_arg.clone(), sup_arg.clone());
                    all.add_each(vec![r.any(), r.flip().any()], |x| {
                        Some(self.check_type(type_relation(x)))
                    });
                }
            }
        }
        all.finish()
    }

    fn same_type(&self, relation: &Relation<Ty>) -> bool {
        if let Some(a) = &self.assumptions
            && a.contains(relation)
            && a.contains(&relation.flip())
        {
            return true;
        }
        self.factory.normalize_type(&relation.sub_type)
            == self.factory.normalize_type(&relation.super_type)
    }

    pub fn check_interface(&mut self, relation: &Relation<Shape>) -> Res {
        let mut pairs: Vec<(String, Relation<Entry>)> = Vec::new();
        for (name, sup_method) in relation.super_type.methods.each(self.hierarchy()) {
            match relation.sub_type.methods.get(&name, self.hierarchy()) {
                Some(sub_method) => pairs.push((name, rel(sub_method, sup_method))),
                None => return failure(relation.any(), FailureError::MethodMissing { name }),
            }
        }
        let mut all = AllBuilder::new(relation.any());
        for (name, r) in pairs {
            all.check_or_skip(|| r.any(), || self.check_method(&name, &r));
        }
        all.finish()
    }

    pub fn check_method(&mut self, name: &str, relation: &Relation<Entry>) -> Res {
        let mut all = AllBuilder::new(relation.any());
        for overload in relation.super_type.overloads.iter().flat_map(|os| os.iter()) {
            let super_type = &overload.method_type;
            let branch = || rel(relation.sub_type.operand(), super_type.operand());
            all.check_or_skip(branch, || {
                let mut any = AnyBuilder::new(branch());
                for sub_type in relation.sub_type.method_types() {
                    let mr = rel(sub_type, super_type.clone());
                    any.check_or_skip(|| mr.any(), || self.check_generic_method_type(name, &mr));
                }
                any.finish()
            });
        }
        all.finish()
    }

    pub fn check_generic_method_type(
        &mut self,
        name: &str,
        relation: &Relation<MethodType>,
    ) -> Res {
        let (sub, sup) = (&relation.sub_type, &relation.super_type);
        let names =
            |ps: &[TypeParam]| -> Vec<String> { ps.iter().map(|p| p.name.clone()).collect() };
        if sub.type_params.is_empty() && sup.type_params.is_empty() {
            return self.check_method_type(name, relation);
        }
        if !sub.type_params.is_empty() && sup.type_params.is_empty() {
            // Whether the supertype is an instance of the subtype.
            let sub_args: Vec<Ty> = sub.type_params.iter().map(|p| Ty::fresh(&p.name)).collect();
            let sub_ = sub.instantiate(&Substitution::build(
                &names(&sub.type_params),
                Some(sub_args.clone()),
                None,
                None,
                None,
            ));
            for a in &sub_args {
                if let Ty::Var(n) = a {
                    self.constraints().unknown_mark(n);
                }
            }
            let inner = rel(sub_.clone(), sup.clone());
            let mut all = AllBuilder::new(inner.any());
            for (arg, param) in sub_args.iter().zip(&sub.type_params) {
                if let Some(ub) = &param.upper_bound {
                    let r = rel(arg.clone(), ub.clone());
                    all.check_or_skip(|| r.any(), || self.check_type(r.clone()));
                }
            }
            match self.match_method_type_fails(name, &sub_, sup) {
                Some(f) => all.add_result(Some(f)),
                None => {
                    let r = self.check_method_type(name, &rel(sub_.clone(), sup.clone()));
                    all.add_result(Some(r))
                }
            };
            let variables: Vec<String> = sub_args
                .iter()
                .map(|a| {
                    if let Ty::Var(n) = a {
                        n.clone()
                    } else {
                        unreachable!()
                    }
                })
                .collect();
            all.add(inner.any(), |_| {
                Some(self.check_constraints(
                    inner.any(),
                    &variables,
                    &VariableVariance::from_method_type(&sub_),
                ))
            });
            return CheckResult::expand(relation.any(), all.finish());
        }
        if sub.type_params.is_empty() && !sup.type_params.is_empty() {
            // Whether the subtype is an instance of the supertype, with no
            // constraint on its variables.
            let mut all = AllBuilder::new(relation.any());
            let super_args: Vec<Ty> = sup.type_params.iter().map(|p| Ty::fresh(&p.name)).collect();
            let sup_ = sup.instantiate(&Substitution::build(
                &names(&sup.type_params),
                Some(super_args.clone()),
                None,
                None,
                None,
            ));
            match self.match_method_type_fails(name, sub, &sup_) {
                Some(f) => {
                    all.add_result(Some(f));
                }
                None => {
                    let vars: Vec<String> = super_args
                        .iter()
                        .map(|a| {
                            if let Ty::Var(n) = a {
                                n.clone()
                            } else {
                                unreachable!()
                            }
                        })
                        .collect();
                    for v in &vars {
                        self.constraints().unknown_mark(v);
                    }
                    let r = rel(sub.clone(), sup_.clone());
                    all.add(r.any(), |_| {
                        let ret = self.check_method_type(name, &r);
                        let constrained = vars
                            .iter()
                            .any(|v| self.constraints.as_ref().unwrap().has_constraint(v));
                        if ret.success() && !constrained {
                            Some(ret)
                        } else {
                            Some(failure(
                                r.any(),
                                FailureError::PolyMethodSubtyping {
                                    name: name.to_string(),
                                },
                            ))
                        }
                    });
                }
            }
            return all.finish();
        }
        if sup.type_params.len() == sub.type_params.len() {
            // The same arity: F-sub subtyping.
            let mut all = AllBuilder::new(relation.any());
            let args: Vec<Ty> = sub.type_params.iter().map(|p| Ty::fresh(&p.name)).collect();
            for a in &args {
                if let Ty::Var(n) = a {
                    self.constraints().unknown_mark(n);
                }
            }
            let mut upper_bounds: Vec<(String, Option<Ty>)> = Vec::new();
            let mut relations: Vec<Relation<Ty>> = Vec::new();
            for ((arg, sub_param), sup_param) in
                args.iter().zip(&sub.type_params).zip(&sup.type_params)
            {
                let Ty::Var(arg_name) = arg else {
                    unreachable!()
                };
                match (&sub_param.upper_bound, &sup_param.upper_bound) {
                    (Some(sub_ub), Some(sup_ub)) => {
                        upper_bounds.push((arg_name.clone(), Some(sub_ub.clone())));
                        relations.push(rel(sub_ub.clone(), sup_ub.clone()));
                    }
                    (Some(sub_ub), None) => {
                        upper_bounds.push((arg_name.clone(), Some(sub_ub.clone())))
                    }
                    (None, Some(_)) => {
                        // Steep builds this relation with the subtype's
                        // bound, which is `nil` here.
                        let r: AnyRelation =
                            rel(Ty::Var(sub_param.name.clone()).operand(), Operand::Nil);
                        all.add(r.clone(), |_| {
                            Some(failure(
                                r.clone(),
                                FailureError::PolyMethodSubtyping {
                                    name: name.to_string(),
                                },
                            ))
                        });
                    }
                    (None, None) => {}
                }
            }
            let sub_names = names(&sub.type_params);
            let sup_names = names(&sup.type_params);
            self.push_variable_bounds(upper_bounds, |c| {
                let sub_ = sub.instantiate(&Substitution::build(
                    &sub_names,
                    Some(args.clone()),
                    None,
                    None,
                    None,
                ));
                let sup_ = sup.instantiate(&Substitution::build(
                    &sup_names,
                    Some(args.clone()),
                    None,
                    None,
                    None,
                ));
                all.add_each(relations.iter().map(|r| r.any()).collect(), |x| {
                    Some(c.check_type(type_relation(x)))
                });
                let r = rel(sub_, sup_);
                all.add(r.any(), |_| Some(c.check_method_type(name, &r)));
            });
            return all.finish();
        }
        failure(
            relation.any(),
            FailureError::PolyMethodSubtyping {
                name: name.to_string(),
            },
        )
    }

    fn check_constraints(
        &mut self,
        relation: AnyRelation,
        variables: &[String],
        variance: &VariableVariance,
    ) -> Res {
        let mut checker = Check::new(self.hierarchy());
        let constraints = self
            .constraints
            .as_ref()
            .expect("constraints are set by with_context");
        match constraints.solution(
            &mut checker,
            variance,
            variables,
            self.self_type(),
            Some(self.instance_type()),
            Some(self.class_type()),
        ) {
            Ok(_) => success(relation),
            Err(e) => failure(relation, FailureError::UnsatisfiedConstraints(e)),
        }
    }

    pub fn check_method_type(&mut self, name: &str, relation: &Relation<MethodType>) -> Res {
        let (sub, sup) = (&relation.sub_type, &relation.super_type);
        let mut all = AllBuilder::new(relation.any());
        let type_relation = rel(sub.ty.clone(), sup.ty.clone());
        match self.expand_block_given(
            name,
            &rel(sub.block.as_deref().cloned(), sup.block.as_deref().cloned()),
        ) {
            BlockGiven::Neither => {
                all.check_or_skip(
                    || type_relation.any(),
                    || self.check_function(name, &type_relation),
                );
            }
            BlockGiven::Pair(ret) => {
                all.check_or_skip(
                    || type_relation.any(),
                    || self.check_function(name, &type_relation),
                );
                all.add(ret.any(), |_| {
                    let mut inner = AllBuilder::new(ret.any());
                    let b = self.check_self_type_binding(
                        &ret.any(),
                        ret.super_type.self_type.as_ref(),
                        ret.sub_type.self_type.as_ref(),
                    );
                    inner.add_result(b);
                    let br = rel(ret.super_type.ty.clone(), ret.sub_type.ty.clone());
                    inner.add(br.any(), |_| Some(self.check_function(name, &br)));
                    Some(inner.finish())
                });
            }
            BlockGiven::Fail(f) => {
                let r = f.relation().clone();
                all.add(r, |_| Some(f));
            }
        }
        all.finish()
    }

    fn expand_block_given(&self, name: &str, relation: &Relation<Option<Block>>) -> BlockGiven {
        match (&relation.sub_type, &relation.super_type) {
            (None, None) => BlockGiven::Neither,
            (Some(sub), Some(sup)) if sup.optional == sub.optional => {
                BlockGiven::Pair(Box::new(rel(sub.clone(), sup.clone())))
            }
            (Some(sub), _) if sub.optional => BlockGiven::Neither,
            _ => BlockGiven::Fail(failure(
                relation.any(),
                FailureError::BlockMismatch {
                    name: name.to_string(),
                },
            )),
        }
    }

    pub fn check_function(&mut self, name: &str, relation: &Relation<Function>) -> Res {
        let mut all = AllBuilder::new(relation.any());
        if let (Some(p1), Some(p2)) = (&relation.sub_type.params, &relation.super_type.params) {
            let pr = rel(p1.clone(), p2.clone());
            all.check_or_skip(|| pr.any(), || self.check_method_params(name, &pr));
        }
        let rr = rel(
            relation.sub_type.return_type.clone(),
            relation.super_type.return_type.clone(),
        );
        all.check_or_skip(|| rr.any(), || self.check_type(rr.clone()));
        all.finish()
    }

    fn check_self_type_binding(
        &mut self,
        relation: &AnyRelation,
        sub_self: Option<&Ty>,
        super_self: Option<&Ty>,
    ) -> Option<Res> {
        match (sub_self, super_self) {
            (None, None) => None,
            // ^() [self: T] -> void <: ^() [self: S] -> void  ==> S <: T
            (Some(sub), Some(sup)) => Some(self.check_type(rel(sup.clone(), sub.clone()))),
            // ^() [self: top] -> void <: ^() -> void  ==> OK
            (Some(Ty::Top), None) => None,
            _ => Some(failure(relation.clone(), FailureError::SelfBindingMismatch)),
        }
    }

    pub fn check_method_params(&mut self, name: &str, relation: &Relation<Params>) -> Res {
        match self.match_params(name, relation) {
            Ok(pairs) if pairs.is_empty() => success(relation.any()),
            Ok(pairs) => {
                let mut all = AllBuilder::new(relation.any());
                for (sub, sup) in pairs {
                    let r = rel(sup, sub);
                    all.check_or_skip(|| r.any(), || self.check_type(r.clone()));
                }
                all.finish()
            }
            Err(f) => f,
        }
    }

    fn match_method_type_fails(&self, name: &str, t1: &MethodType, t2: &MethodType) -> Option<Res> {
        if let (Some(p1), Some(p2)) = (&t1.ty.params, &t2.ty.params)
            && let Err(f) = self.match_params(name, &rel(p1.clone(), p2.clone()))
        {
            return Some(f);
        }
        match self.expand_block_given(
            name,
            &rel(t1.block.as_deref().cloned(), t2.block.as_deref().cloned()),
        ) {
            BlockGiven::Fail(f) => return Some(f),
            BlockGiven::Pair(r) => {
                if let (Some(p1), Some(p2)) = (&r.sub_type.ty.params, &r.super_type.ty.params)
                    && let Err(f) = self.match_params(name, &rel(p1.clone(), p2.clone()))
                {
                    return Some(f);
                }
            }
            BlockGiven::Neither => {}
        }
        None
    }

    /// `match_params`: the pairs of parameter types to compare, or the
    /// failure when the parameters cannot line up.
    pub fn match_params(
        &self,
        name: &str,
        relation: &Relation<Params>,
    ) -> Result<Vec<(Ty, Ty)>, Res> {
        let (sub, sup) = (&relation.sub_type, &relation.super_type);
        let mut pairs: Vec<(Ty, Ty)> = Vec::new();
        let mut sub_flat: std::collections::VecDeque<(bool, &Ty)> =
            sub.flat_unnamed_params().into();
        let mut sup_flat: std::collections::VecDeque<(bool, &Ty)> =
            sup.flat_unnamed_params().into();
        let fail = || {
            failure(
                relation.any(),
                FailureError::ParameterMismatch {
                    name: name.to_string(),
                },
            )
        };
        if let Some(sup_rest) = sup.rest() {
            let Some(sub_rest) = sub.rest() else {
                return Err(fail());
            };
            while let Some((_, s)) = sub_flat.pop_front() {
                match sup_flat.pop_front() {
                    Some((_, p)) => pairs.push((s.clone(), p.clone())),
                    None => pairs.push((s.clone(), sup_rest.clone())),
                }
            }
            pairs.push((sub_rest.clone(), sup_rest.clone()));
        } else if let Some(sub_rest) = sub.rest() {
            while let Some((_, s)) = sub_flat.pop_front() {
                match sup_flat.pop_front() {
                    Some((_, p)) => pairs.push((s.clone(), p.clone())),
                    None => break,
                }
            }
            for (_, p) in sup_flat {
                pairs.push((sub_rest.clone(), p.clone()));
            }
        } else if sub.required().len() + sub.optional().len()
            >= sup.required().len() + sup.optional().len()
        {
            while let Some((required, s)) = sub_flat.pop_front() {
                match sup_flat.pop_front() {
                    Some((_, p)) => pairs.push((s.clone(), p.clone())),
                    None if required => return Err(fail()),
                    None => break,
                }
            }
        } else {
            return Err(fail());
        }

        let sub_kws = sub.flat_keywords();
        let sup_kws = sup.flat_keywords();
        for (k, sup_t) in &sup_kws {
            match sub_kws.iter().find(|(n, _)| n == k) {
                Some((_, sub_t)) => pairs.push((sub_t.clone(), sup_t.clone())),
                None => match sub.rest_keywords() {
                    Some(r) => pairs.push((r.clone(), sup_t.clone())),
                    None => return Err(fail()),
                },
            }
        }
        for (k, _) in sub.required_keywords() {
            if !sup.required_keywords().iter().any(|(n, _)| n == k) {
                return Err(fail());
            }
        }
        if let (Some(a), Some(b)) = (sub.rest_keywords(), sup.rest_keywords()) {
            pairs.push((a.clone(), b.clone()));
        }
        Ok(pairs)
    }

    /// `hole_path`: the shortest path to an unknown variable inside `t`.
    pub fn hole_path(&self, t: &Ty) -> Option<Vec<Ty>> {
        if let Ty::Var(n) = t {
            return if self.unknown(n) {
                Some(vec![t.clone()])
            } else {
                None
            };
        }
        let mut best: Option<Vec<Ty>> = None;
        for c in t.each_child() {
            if let Some(mut p) = self.hole_path(c) {
                p.insert(0, c.clone());
                if best.as_ref().is_none_or(|b| p.len() < b.len()) {
                    best = Some(p);
                }
            }
        }
        best
    }

    /// `MethodType.union`: a method type both are subtypes of, checked.
    pub fn method_type_union(&mut self, t1: &MethodType, t2: &MethodType) -> Option<MethodType> {
        self.try_type_params(t1, t2, |a, b| a.union(b), rel)
    }

    /// `MethodType.intersection`: a method type that is a subtype of both, checked.
    pub fn method_type_intersection(
        &mut self,
        t1: &MethodType,
        t2: &MethodType,
    ) -> Option<MethodType> {
        self.try_type_params(
            t1,
            t2,
            |a, b| a.intersection(b),
            |orig, generated| rel(generated, orig),
        )
    }

    fn try_type_params(
        &mut self,
        type1: &MethodType,
        type2: &MethodType,
        generate: impl Fn(&MethodType, &MethodType) -> Option<MethodType>,
        relation: impl Fn(MethodType, MethodType) -> Relation<MethodType>,
    ) -> Option<MethodType> {
        if type1.equals_modulo_type_params(type2) {
            return Some(type1.clone());
        }
        let (e1, e2) = (type1.type_params.is_empty(), type2.type_params.is_empty());
        if e1 && e2 {
            return generate(type1, type2);
        }
        if e1 {
            return generate(type1, &type2.with_type_params(vec![]))
                .map(|m| m.with_type_params(type2.type_params.clone()));
        }
        if e2 {
            return generate(&type1.with_type_params(vec![]), type2)
                .map(|m| m.with_type_params(type1.type_params.clone()));
        }
        if type1.type_params.len() != type2.type_params.len() {
            return None;
        }
        let (params1, s1) = TypeParam::rename(&type1.type_params, None, None);
        let (params2, s2) = TypeParam::rename(&type2.type_params, None, None);
        let mt = generate(&type1.instantiate(&s1), &type2.instantiate(&s2))?;
        let mut bounds = Check::type_param_bounds(&params1);
        bounds.extend(Check::type_param_bounds(&params2));
        let names1: Vec<String> = type1.type_params.iter().map(|p| p.name.clone()).collect();
        let names2: Vec<String> = type2.type_params.iter().map(|p| p.name.clone()).collect();
        let mut variables = names1.clone();
        variables.extend(names2.iter().cloned());
        let mut constraints = Constraints::new(&variables);
        self.push_variable_bounds(bounds, |c| {
            let (r1, r2) = c.with_context(
                Ty::Any,
                Some(Ty::Any),
                Some(Ty::Any),
                &mut constraints,
                |c| {
                    let r1 = c.check_method_type(
                        "__method_on_type1",
                        &relation(type1.with_type_params(vec![]), mt.clone()),
                    );
                    let r2 = c.check_method_type(
                        "__method_on_type2",
                        &relation(type2.with_type_params(vec![]), mt.clone()),
                    );
                    (r1, r2)
                },
            );
            if !(r1.success() && r2.success()) {
                return None;
            }
            let same = names1.iter().zip(&names2).all(|(a, b)| {
                constraints.upper_bound(a, false) == constraints.upper_bound(b, false)
                    && constraints.lower_bound(a, false) == constraints.lower_bound(b, false)
            });
            if !same {
                return None;
            }
            let (params2_, s2_) =
                TypeParam::rename(&type2.type_params, Some(&names2), Some(&names1));
            let mt_ = generate(&type1.with_type_params(vec![]), &type2.instantiate(&s2_))?;
            let tps = type1
                .type_params
                .iter()
                .enumerate()
                .map(|(i, p1)| {
                    let p2 = &params2_[i];
                    match (&p1.upper_bound, &p2.upper_bound) {
                        (Some(u1), Some(u2)) => TypeParam {
                            upper_bound: Some(Ty::union(vec![u1.clone(), u2.clone()])),
                            ..p1.clone()
                        },
                        (_, Some(u2)) => TypeParam {
                            upper_bound: Some(u2.clone()),
                            ..p1.clone()
                        },
                        _ => p1.clone(),
                    }
                })
                .collect();
            Some(mt_.with_type_params(tps))
        })
    }
}

fn arg_type(t: &Ty) -> bool {
    matches!(t, Ty::Name { kind: NameKind::Instance | NameKind::Interface, args, .. } if !args.is_empty())
}

/// A relation of types back from its erased form.
fn type_relation(r: &AnyRelation) -> Relation<Ty> {
    match (&r.sub_type, &r.super_type) {
        (Operand::Type(a), Operand::Type(b)) => rel(a.clone(), b.clone()),
        _ => unreachable!("a type relation"),
    }
}

impl CheckResult {
    /// For a caller that wants the result shared.
    pub fn shared(self) -> Res {
        Rc::new(self)
    }
}
