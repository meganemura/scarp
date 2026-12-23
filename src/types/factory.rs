//! `Steep::AST::Types::Factory`: RBS types to Steep types and back, method
//! types, and the alias and union helpers that sit on the factory.
//!
//! The boundary: the factory reads declarations only through `Hierarchy`.
//! Name resolution (`absolute_type`) is the environment's and is not here.

use super::block::Block;
use super::function::{Function, Params};
use super::hierarchy::Hierarchy;
use super::method_type::MethodType;
use super::ty::{Lit, NameKind, Proc, Record, Ty};
use super::type_param::TypeParam;
use crate::rbs::ast::{
    self, Block as RbsBlock, Function as RbsFunction, Literal, Loc, MethodType as RbsMethodType,
    Param, Params as RbsParams, RecordField, Type as RbsType, TypeKind, TypeName,
    TypeParam as RbsTypeParam,
};

fn rbs(kind: TypeKind) -> RbsType {
    RbsType {
        kind,
        loc: Loc::default(),
    }
}

/// `TypeName#class?`, `#interface?`, `#alias?`: the kind a name's first
/// letter gives it.
pub fn name_kind(name: &TypeName) -> NameKind {
    match name.name.chars().next() {
        Some('_') => NameKind::Interface,
        Some(c) if c.is_ascii_lowercase() => NameKind::Alias,
        _ => NameKind::Instance,
    }
}

/// `Type#sub` of the rbs gem: every variable in `map` replaced.
pub fn rbs_sub(t: &RbsType, map: &[(String, RbsType)]) -> RbsType {
    let mut t = t.clone();
    sub_in_place(&mut t, map);
    t
}

fn sub_in_place(t: &mut RbsType, map: &[(String, RbsType)]) {
    if let TypeKind::Variable(name) = &t.kind {
        if let Some((_, to)) = map.iter().rev().find(|(n, _)| n == name) {
            *t = to.clone();
        }
        return;
    }
    for c in t.children_mut() {
        sub_in_place(c, map);
    }
}

/// `RBS::AST::TypeParam.application`: what each parameter stands for when
/// `params` are applied to `args`, defaults filled in.
pub fn application(params: &[RbsTypeParam], args: &[RbsType]) -> Option<Vec<(String, RbsType)>> {
    if params.is_empty() {
        return None;
    }
    let any = || rbs(TypeKind::Any { todo: false });
    let (optional, required): (Vec<&RbsTypeParam>, Vec<&RbsTypeParam>) =
        params.iter().partition(|p| p.default_type.is_some());
    let mut param_subst: Vec<(String, RbsType)> = Vec::new();
    let mut app_subst: Vec<(String, RbsType)> = Vec::new();
    for (i, p) in required.iter().enumerate() {
        let arg = args.get(i).cloned().unwrap_or_else(any);
        param_subst.push((p.name.clone(), arg.clone()));
        app_subst.push((p.name.clone(), arg));
    }
    for p in &optional {
        param_subst.push((p.name.clone(), any()));
    }
    for (i, p) in optional.iter().enumerate() {
        match args.get(required.len() + i) {
            Some(arg) => app_subst.push((p.name.clone(), arg.clone())),
            None => {
                let d = p.default_type.as_ref().expect("optional parameter");
                app_subst.push((p.name.clone(), rbs_sub(d, &param_subst)));
            }
        }
    }
    Some(app_subst)
}

/// `RBS::AST::TypeParam.normalize_args`: `args` with the defaults of the
/// parameters they leave out.
pub fn normalize_args(params: &[RbsTypeParam], args: &[RbsType]) -> Vec<RbsType> {
    let Some(app) = application(params, args) else {
        return args.to_vec();
    };
    let min_count = params.iter().filter(|p| p.default_type.is_none()).count();
    if !(min_count <= args.len() && args.len() <= params.len()) {
        return args.to_vec();
    }
    params
        .iter()
        .enumerate()
        .map(|(i, p)| match args.get(i) {
            Some(a) => a.clone(),
            None => match &p.default_type {
                Some(d) => rbs_sub(d, &app),
                None => rbs(TypeKind::Any { todo: false }),
            },
        })
        .collect()
}

fn lit(l: &Literal) -> Lit {
    match l {
        Literal::Integer(s) => Lit::integer(s),
        Literal::String(s) => Lit::String(s.as_str().into()),
        Literal::Symbol(s) => Lit::Symbol(s.as_str().into()),
        Literal::Bool(b) => Lit::Bool(*b),
    }
}

fn lit_1(l: &Lit) -> Literal {
    match l {
        Lit::Integer(s) => Literal::Integer(s.to_string()),
        Lit::String(s) => Literal::String(s.to_string()),
        Lit::Symbol(s) => Literal::Symbol(s.to_string()),
        Lit::Bool(b) => Literal::Bool(*b),
    }
}

pub struct Factory<'h> {
    pub hierarchy: &'h dyn Hierarchy,
    resolved_type_names: bool,
}

impl<'h> Factory<'h> {
    pub fn new(hierarchy: &'h dyn Hierarchy) -> Factory<'h> {
        Factory {
            hierarchy,
            resolved_type_names: true,
        }
    }

    /// A factory that keeps names no declaration has, for types whose names are resolved
    /// later: the types of annotations.
    pub fn for_unresolved_type_names(&self) -> Factory<'h> {
        Factory {
            hierarchy: self.hierarchy,
            resolved_type_names: false,
        }
    }

    pub fn normalize_args(&self, name: &TypeName, args: &[RbsType]) -> Vec<RbsType> {
        match self.hierarchy.type_params(name) {
            Some(ps) if !ps.is_empty() => normalize_args(&ps, args),
            _ => args.to_vec(),
        }
    }

    /// The arguments of a generic type, after `normalize_args`. That only fills in the
    /// defaults of missing arguments, so arguments that are all there are converted as they
    /// are, without copying them or the parameters.
    fn args(&self, name: &TypeName, args: &[RbsType]) -> Vec<Ty> {
        if args.len() >= self.hierarchy.type_param_count(name).unwrap_or(0) {
            args.iter().map(|a| self.ty(a)).collect()
        } else {
            self.normalize_args(name, args)
                .iter()
                .map(|a| self.ty(a))
                .collect()
        }
    }

    pub fn type_opt(&self, t: Option<&RbsType>) -> Option<Ty> {
        t.map(|t| self.ty(t))
    }

    /// `type`: an RBS type as Steep sees it.
    pub fn ty(&self, t: &RbsType) -> Ty {
        match &t.kind {
            TypeKind::ClassSingleton { name, .. }
            | TypeKind::ClassInstance { name, .. }
            | TypeKind::Interface { name, .. }
            | TypeKind::Alias { name, .. }
                if self.resolved_type_names && self.hierarchy.undefined_type_name(name) =>
            {
                Ty::Any
            }
            TypeKind::Any { .. } => Ty::Any,
            TypeKind::Class => Ty::Class,
            TypeKind::Instance => Ty::Instance,
            TypeKind::SelfType => Ty::SelfType,
            TypeKind::Top => Ty::Top,
            TypeKind::Bot => Ty::Bot,
            TypeKind::Bool => Ty::Boolean,
            TypeKind::Void => Ty::Void,
            TypeKind::Nil => Ty::Nil,
            TypeKind::Variable(n) => Ty::Var(n.clone()),
            // Steep drops the arguments of a generic singleton.
            TypeKind::ClassSingleton { name, .. } => Ty::singleton(name.clone()),
            TypeKind::ClassInstance { name, args } => {
                Ty::instance(name.clone(), self.args(name, args))
            }
            TypeKind::Interface { name, args } => {
                Ty::interface(name.clone(), self.args(name, args))
            }
            TypeKind::Alias { name, args } => Ty::alias(name.clone(), self.args(name, args)),
            TypeKind::Union(ts) => Ty::union(ts.iter().map(|t| self.ty(t)).collect()),
            TypeKind::Intersection(ts) => Ty::intersection(ts.iter().map(|t| self.ty(t)).collect()),
            TypeKind::Optional(t) => Ty::union(vec![self.ty(t), Ty::Nil]),
            TypeKind::Literal(l) => Ty::Literal(lit(l)),
            TypeKind::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.ty(t)).collect()),
            TypeKind::Record(fields) => {
                let mut elements: Vec<(Lit, Ty)> = Vec::new();
                let mut required_keys: Vec<Lit> = Vec::new();
                for (k, RecordField { ty, required }) in fields {
                    let key = lit(k);
                    if *required && !required_keys.contains(&key) {
                        required_keys.push(key.clone());
                    }
                    let v = self.ty(ty);
                    match elements.iter_mut().find(|(e, _)| *e == key) {
                        Some(e) => e.1 = v,
                        None => elements.push((key, v)),
                    }
                }
                Ty::Record(Box::new(Record {
                    elements,
                    required_keys,
                }))
            }
            TypeKind::Proc {
                func,
                block,
                self_type,
            } => Ty::Proc(Box::new(Proc {
                ty: self.function(func, None),
                block: block.as_ref().map(|b| self.block(b)),
                self_type: self.type_opt(self_type.as_deref()),
            })),
        }
    }

    fn function(&self, f: &RbsFunction, location: Option<Loc>) -> Function {
        Function {
            params: self.params(f),
            return_type: self.ty(f.return_type()),
            location,
        }
    }

    fn block(&self, b: &RbsBlock) -> Block {
        Block {
            ty: self.function(&b.func, None),
            optional: !b.required,
            self_type: self.type_opt(b.self_type.as_ref()),
        }
    }

    /// `params`. Trailing positionals are dropped, as Steep drops them.
    pub fn params(&self, f: &RbsFunction) -> Option<Params> {
        match f {
            RbsFunction::Untyped { .. } => None,
            RbsFunction::Typed { params, .. } => {
                let kw = |ps: &Vec<(String, Param)>| -> Vec<(String, Ty)> {
                    let mut m: Vec<(String, Ty)> = Vec::new();
                    for (k, p) in ps {
                        let v = self.ty(&p.ty);
                        match m.iter_mut().find(|(n, _)| n == k) {
                            Some(e) => e.1 = v,
                            None => m.push((k.clone(), v)),
                        }
                    }
                    m
                };
                Some(Params::build(
                    params.required.iter().map(|p| self.ty(&p.ty)).collect(),
                    params.optional.iter().map(|p| self.ty(&p.ty)).collect(),
                    params.rest.as_ref().map(|p| self.ty(&p.ty)),
                    kw(&params.required_keywords),
                    kw(&params.optional_keywords),
                    params.rest_keywords.as_ref().map(|p| self.ty(&p.ty)),
                ))
            }
        }
    }

    pub fn type_param(&self, p: &RbsTypeParam) -> TypeParam {
        TypeParam {
            name: p.name.clone(),
            upper_bound: self.type_opt(p.upper_bound.as_ref()),
            variance: p.variance,
            unchecked: p.unchecked,
            default_type: self.type_opt(p.default_type.as_ref()),
            location: Some(p.loc),
        }
    }

    pub fn method_type(&self, m: &RbsMethodType) -> MethodType {
        MethodType {
            type_params: m.type_params.iter().map(|p| self.type_param(p)).collect(),
            ty: self.function(&m.func, Some(m.loc)),
            block: m.block.as_ref().map(|b| Box::new(self.block(b))),
        }
    }

    /// `type_1`: a Steep type back as an RBS type. A logic type becomes
    /// `bool`.
    pub fn type_1(&self, t: &Ty) -> RbsType {
        let kind = match t {
            Ty::Any => TypeKind::Any { todo: false },
            Ty::Class => TypeKind::Class,
            Ty::Instance => TypeKind::Instance,
            Ty::SelfType => TypeKind::SelfType,
            Ty::Top => TypeKind::Top,
            Ty::Bot => TypeKind::Bot,
            Ty::Boolean | Ty::Logic(_) => TypeKind::Bool,
            Ty::Void => TypeKind::Void,
            Ty::Nil => TypeKind::Nil,
            Ty::Var(n) => TypeKind::Variable(n.clone()),
            Ty::Name { kind, name, args } => {
                let name = name.clone();
                let args: Vec<RbsType> = args.iter().map(|a| self.type_1(a)).collect();
                match kind {
                    NameKind::Singleton => TypeKind::ClassSingleton { name, args: vec![] },
                    NameKind::Instance => TypeKind::ClassInstance { name, args },
                    NameKind::Interface => TypeKind::Interface { name, args },
                    NameKind::Alias => TypeKind::Alias { name, args },
                }
            }
            Ty::Union(ts) => TypeKind::Union(ts.iter().map(|t| self.type_1(t)).collect()),
            Ty::Intersection(ts) => {
                TypeKind::Intersection(ts.iter().map(|t| self.type_1(t)).collect())
            }
            Ty::Literal(l) => TypeKind::Literal(lit_1(l)),
            Ty::Tuple(ts) => TypeKind::Tuple(ts.iter().map(|t| self.type_1(t)).collect()),
            // Steep raises on a key that is not a symbol; scarp converts it,
            // since the RBS tree can hold any literal key.
            Ty::Record(r) => TypeKind::Record(
                r.elements
                    .iter()
                    .map(|(k, v)| {
                        (
                            lit_1(k),
                            RecordField {
                                ty: self.type_1(v),
                                required: r.required(k),
                            },
                        )
                    })
                    .collect(),
            ),
            Ty::Proc(p) => TypeKind::Proc {
                func: Box::new(self.function_1(&p.ty)),
                block: p.block.as_ref().map(|b| {
                    Box::new(RbsBlock {
                        func: self.function_1(&b.ty),
                        required: !b.optional,
                        self_type: b.self_type.as_ref().map(|t| self.type_1(t)),
                        loc: Loc::default(),
                    })
                }),
                self_type: p.self_type.as_ref().map(|t| Box::new(self.type_1(t))),
            },
        };
        rbs(kind)
    }

    pub fn function_1(&self, f: &Function) -> RbsFunction {
        let ret = Box::new(self.type_1(&f.return_type));
        let param = |t: &Ty| Param {
            ty: self.type_1(t),
            name: None,
            loc: Loc::default(),
        };
        match &f.params {
            None => RbsFunction::Untyped {
                ret,
                loc: Loc::default(),
            },
            Some(ps) => RbsFunction::Typed {
                params: Box::new(RbsParams {
                    required: ps.required().into_iter().map(param).collect(),
                    optional: ps.optional().into_iter().map(param).collect(),
                    rest: ps.rest().map(param).map(Box::new),
                    trailing: vec![],
                    required_keywords: ps
                        .keywords
                        .requireds
                        .iter()
                        .map(|(k, t)| (k.clone(), param(t)))
                        .collect(),
                    optional_keywords: ps
                        .keywords
                        .optionals
                        .iter()
                        .map(|(k, t)| (k.clone(), param(t)))
                        .collect(),
                    rest_keywords: ps.keywords.rest.as_ref().map(param).map(Box::new),
                    forwarding: false,
                }),
                ret,
                loc: Loc::default(),
            },
        }
    }

    /// `type_param_1`. `None` where Steep raises on a bound that is not a
    /// class, singleton, or interface.
    pub fn type_param_1(&self, p: &TypeParam) -> Option<RbsTypeParam> {
        let upper_bound = match &p.upper_bound {
            Some(u) => {
                let u = self.type_1(u);
                match u.kind {
                    TypeKind::ClassInstance { .. }
                    | TypeKind::ClassSingleton { .. }
                    | TypeKind::Interface { .. } => Some(u),
                    _ => return None,
                }
            }
            None => None,
        };
        Some(RbsTypeParam {
            name: p.name.clone(),
            variance: p.variance,
            unchecked: p.unchecked,
            upper_bound,
            lower_bound: None,
            // Steep's `type_param_1` does not carry the default over.
            default_type: None,
            loc: p.location.unwrap_or_default(),
        })
    }

    pub fn method_type_1(&self, m: &MethodType) -> Option<RbsMethodType> {
        Some(RbsMethodType {
            type_params: m
                .type_params
                .iter()
                .map(|p| self.type_param_1(p))
                .collect::<Option<_>>()?,
            func: self.function_1(&m.ty),
            block: m.block.as_ref().map(|b| {
                Box::new(ast::Block {
                    func: self.function_1(&b.ty),
                    required: !b.optional,
                    self_type: b.self_type.as_ref().map(|t| self.type_1(t)),
                    loc: Loc::default(),
                })
            }),
            loc: Loc::default(),
        })
    }

    /// `unfold`: the body of alias `name` applied to `args`.
    pub fn unfold(&self, name: &TypeName, args: &[Ty]) -> Option<Ty> {
        let args: Vec<RbsType> = args.iter().map(|t| self.type_1(t)).collect();
        self.hierarchy
            .expand_alias2(name, &args)
            .map(|t| self.ty(&t))
    }

    /// `expand_alias`: an alias type unfolded once; any other type as is.
    /// An alias the environment does not know stays, where Steep raises.
    pub fn expand_alias(&self, t: &Ty) -> Ty {
        match t {
            Ty::Name {
                kind: NameKind::Alias,
                name,
                args,
            } => self.unfold(name, args).unwrap_or_else(|| t.clone()),
            _ => t.clone(),
        }
    }

    /// `deep_expand_alias`: aliases unfolded through unions and
    /// intersections; `None` on a recursive alias.
    pub fn deep_expand_alias(&self, t: &Ty) -> Option<Ty> {
        self.deep_expand_alias0(t, &[])
    }

    fn deep_expand_alias0(&self, t: &Ty, recursive: &[TypeName]) -> Option<Ty> {
        match t {
            Ty::Name {
                kind: NameKind::Alias,
                name,
                ..
            } => {
                if recursive.contains(name) {
                    return None;
                }
                let unfolded = self.expand_alias(t);
                let mut rec = recursive.to_vec();
                rec.push(name.clone());
                self.deep_expand_alias0(&unfolded, &rec)
            }
            Ty::Union(ts) => Some(Ty::union(
                ts.iter()
                    .map(|t| self.deep_expand_alias0(t, recursive))
                    .collect::<Option<_>>()?,
            )),
            Ty::Intersection(ts) => Some(Ty::intersection(
                ts.iter()
                    .map(|t| self.deep_expand_alias0(t, recursive))
                    .collect::<Option<_>>()?,
            )),
            _ => Some(t.clone()),
        }
    }

    pub fn flatten_union(t: &Ty) -> Vec<Ty> {
        let mut acc = Vec::new();
        fn go(t: &Ty, acc: &mut Vec<Ty>) {
            match t {
                Ty::Union(ts) => ts.iter().for_each(|t| go(t, acc)),
                t => acc.push(t.clone()),
            }
        }
        go(t, &mut acc);
        acc
    }

    /// `partition_union`: the truthy and the falsy parts of a type.
    pub fn partition_union(&self, t: &Ty) -> (Option<Ty>, Option<Ty>) {
        match t {
            Ty::Name {
                kind: NameKind::Alias,
                ..
            } => {
                let unfold = self.expand_alias(t);
                if unfold == *t {
                    (Some(t.clone()), Some(t.clone()))
                } else {
                    self.partition_union(&unfold)
                }
            }
            Ty::Union(ts) => {
                let mut truthy = Vec::new();
                let mut falsy = Vec::new();
                for t in ts.iter() {
                    let (a, b) = self.partition_union(t);
                    truthy.extend(a);
                    falsy.extend(b);
                }
                (
                    (!truthy.is_empty()).then(|| Ty::union(truthy)),
                    (!falsy.is_empty()).then(|| Ty::union(falsy)),
                )
            }
            Ty::Any | Ty::Boolean | Ty::Top | Ty::Logic(_) => (Some(t.clone()), Some(t.clone())),
            Ty::Bot | Ty::Void => (None, None),
            Ty::Nil => (None, Some(t.clone())),
            Ty::Literal(Lit::Bool(false)) => (None, Some(t.clone())),
            _ => (Some(t.clone()), None),
        }
    }

    pub fn unwrap_optional(&self, t: &Ty) -> Option<Ty> {
        match t {
            Ty::Union(ts) => {
                let unwrap: Vec<Ty> = ts
                    .iter()
                    .filter(|t| !matches!(t, Ty::Nil))
                    .cloned()
                    .collect();
                (!unwrap.is_empty()).then(|| Ty::union(unwrap))
            }
            Ty::Nil => None,
            Ty::Name {
                kind: NameKind::Alias,
                ..
            } => {
                let t_ = self.expand_alias(t);
                if t_ == *t {
                    Some(t_)
                } else {
                    self.unwrap_optional(&t_)
                }
            }
            _ => Some(t.clone()),
        }
    }

    /// `instance_type(type_name)`: the class applied to `untyped` for each
    /// parameter. Panics on a count mismatch, where Steep raises.
    pub fn instance_type(&self, name: &TypeName, args: Option<Vec<Ty>>) -> Ty {
        self.hierarchy.build_singleton_or_raise(name);
        let n = self
            .hierarchy
            .type_params(name)
            .map(|ps| ps.len())
            .unwrap_or(0);
        let args = match args {
            Some(a) => {
                assert_eq!(a.len(), n);
                a
            }
            None => vec![Ty::Any; n],
        };
        Ty::instance(name.clone(), args)
    }

    pub fn try_instance_type(&self, t: &Ty) -> Option<Ty> {
        match t {
            Ty::Name {
                kind: NameKind::Instance | NameKind::Singleton,
                name,
                ..
            } => Some(self.instance_type(name, None)),
            _ => None,
        }
    }

    pub fn try_singleton_type(&self, t: &Ty) -> Option<Ty> {
        match t {
            Ty::Name {
                kind: NameKind::Instance | NameKind::Singleton,
                name,
                ..
            } => Some(Ty::singleton(name.clone())),
            _ => None,
        }
    }

    /// `normalize_type`: module names through their aliases.
    pub fn normalize_type(&self, t: &Ty) -> Ty {
        match t {
            Ty::Name {
                kind: NameKind::Instance,
                name,
                args,
            } => Ty::instance(
                self.hierarchy.normalize_module_name(name),
                args.iter().map(|a| self.normalize_type(a)).collect(),
            ),
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => Ty::singleton(self.hierarchy.normalize_module_name(name)),
            Ty::Name { kind, name, args } => Ty::Name {
                kind: *kind,
                name: name.clone(),
                args: args.iter().map(|a| self.normalize_type(a)).collect(),
            },
            Ty::Intersection(ts) => {
                Ty::intersection(ts.iter().map(|t| self.normalize_type(t)).collect())
            }
            Ty::Union(ts) => Ty::union(ts.iter().map(|t| self.normalize_type(t)).collect()),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.normalize_type(t)).collect()),
            Ty::Record(_) | Ty::Proc(_) => t.map_type(&mut |t| self.normalize_type(t)),
            _ => t.clone(),
        }
    }
}
