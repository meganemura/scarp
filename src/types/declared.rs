//! `Declared`: a stand-in `Hierarchy` that answers from the declarations of
//! a few RBS files alone, for the debug commands that compare this layer
//! with Steep. The environment's `Hierarchy` replaces it for checking.
//!
//! The boundary, and why it is enough for those comparisons: it resolves a
//! name only by reading it from the top level (no `use`, no nesting
//! context, no class aliases); a class without a superclass inherits
//! `::Object`; a shape exists for class, singleton, and interface types only (not for
//! tuples, records, unions, or procs), and holds the methods declared in
//! the class and its ancestors, the first declaration of a name winning,
//! with no `alias`, attribute, or overloading (`...`) members, and none of
//! the method type rewrites of Steep's builder. The comparison fixtures are
//! written inside those limits.

use std::collections::HashMap;

use super::factory::{Factory, name_kind, rbs_sub};
use super::hierarchy::{Ancestor, Hierarchy, OneAncestors};
use super::method_type::MethodType;
use super::shape::{BuilderConfig, Entry, MethodOverload, Methods, Shape};
use super::substitution::Substitution;
use super::ty::{NameKind, Ty};
use crate::rbs::ast::{
    Decl, Member, MethodKind, MixinKind, Signature, Type as RbsType, TypeKind, TypeName,
    TypeParam as RbsTypeParam, Visibility,
};

#[derive(Clone, Debug)]
enum DeclKind {
    Class {
        super_class: Option<(TypeName, Vec<RbsType>)>,
    },
    Module,
    Interface,
    Alias(RbsType),
}

#[derive(Clone, Debug)]
struct DeclInfo {
    kind: DeclKind,
    params: Vec<RbsTypeParam>,
    members: Vec<Member>,
}

#[derive(Default)]
pub struct Declared {
    decls: HashMap<String, DeclInfo>,
}

fn key(path: &[String], name: &str) -> String {
    let mut parts: Vec<&str> = path.iter().map(String::as_str).collect();
    parts.push(name);
    parts.join("::")
}

fn key_of(name: &TypeName) -> String {
    key(&name.path, &name.name)
}

/// The absolute name a top-level reading gives `name`.
fn absolute(name: &TypeName) -> TypeName {
    crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
        absolute: true,
        ..(**name).clone()
    })
}

impl Declared {
    pub fn new(signatures: &[Signature]) -> Declared {
        let mut d = Declared::default();
        for sig in signatures {
            for decl in &sig.decls {
                let mut decl = decl.clone();
                absolutize_decl(&mut decl);
                d.add(&[], &decl);
            }
        }
        d
    }

    fn add(&mut self, prefix: &[String], decl: &Decl) {
        let (name, kind, params, members) = match decl {
            Decl::Class {
                name,
                type_params,
                super_class,
                members,
                ..
            } => (
                name,
                DeclKind::Class {
                    super_class: super_class
                        .as_ref()
                        .map(|s| (s.name.clone(), s.args.clone())),
                },
                type_params,
                members.clone(),
            ),
            Decl::Module {
                name,
                type_params,
                members,
                ..
            } => (name, DeclKind::Module, type_params, members.clone()),
            Decl::Interface {
                name,
                type_params,
                members,
                ..
            } => (name, DeclKind::Interface, type_params, members.clone()),
            Decl::TypeAlias {
                name,
                type_params,
                ty,
                ..
            } => (name, DeclKind::Alias(ty.clone()), type_params, vec![]),
            _ => return,
        };
        let mut path: Vec<String> = prefix.to_vec();
        path.extend(name.path.iter().cloned());
        let k = key(&path, &name.name);
        let nested: Vec<String> = {
            let mut p = path.clone();
            p.push(name.name.clone());
            p
        };
        for m in &members {
            if let Member::Decl(inner) = m {
                self.add(&nested, inner);
            }
        }
        // A class reopened in another file adds members; the first
        // declaration's parameters and superclass stand.
        match self.decls.get_mut(&k) {
            Some(info) => info.members.extend(members),
            None => {
                self.decls.insert(
                    k,
                    DeclInfo {
                        kind,
                        params: params.clone(),
                        members,
                    },
                );
            }
        }
    }

    fn lookup(&self, name: &TypeName) -> Option<&DeclInfo> {
        let info = self.decls.get(&key_of(name))?;
        match (name_kind(name), &info.kind) {
            (NameKind::Instance, DeclKind::Class { .. } | DeclKind::Module) => Some(info),
            // The gem finds an interface or an alias by its absolute name only.
            (NameKind::Interface, DeclKind::Interface) | (NameKind::Alias, DeclKind::Alias(_))
                if name.absolute =>
            {
                Some(info)
            }
            _ => None,
        }
    }

    fn mixins(&self, info: &DeclInfo, wanted: MixinKind) -> (Vec<Ancestor>, Vec<Ancestor>) {
        let mut modules = Vec::new();
        let mut interfaces = Vec::new();
        for m in &info.members {
            if let Member::Mixin {
                kind, name, args, ..
            } = m
            {
                if *kind != wanted {
                    continue;
                }
                let a = Ancestor::Instance {
                    name: absolute(name),
                    args: args.clone(),
                };
                if name_kind(name) == NameKind::Interface {
                    interfaces.push(a);
                } else {
                    modules.push(a);
                }
            }
        }
        (modules, interfaces)
    }

    /// The method types `name` declares, of instance or singleton kind.
    fn declared_methods(
        &self,
        info: &DeclInfo,
        singleton: bool,
    ) -> Vec<(String, Vec<crate::rbs::ast::MethodType>, bool)> {
        let mut out = Vec::new();
        let mut private = false;
        for m in &info.members {
            match m {
                Member::Public(_) => private = false,
                Member::Private(_) => private = true,
                Member::MethodDefinition {
                    name,
                    kind,
                    overloads,
                    visibility,
                    ..
                } => {
                    let wanted = match kind {
                        MethodKind::Instance => !singleton,
                        MethodKind::Singleton => singleton,
                        MethodKind::SingletonInstance => true,
                    };
                    if wanted {
                        // The gem makes these private wherever they are declared.
                        let implicit = !singleton
                            && matches!(
                                name.as_str(),
                                "initialize"
                                    | "initialize_copy"
                                    | "initialize_clone"
                                    | "initialize_dup"
                                    | "respond_to_missing?"
                            );
                        let p = match visibility {
                            Visibility::Private => true,
                            Visibility::Public => false,
                            Visibility::Unspecified => implicit || (private && !singleton),
                        };
                        out.push((
                            name.clone(),
                            overloads.iter().map(|o| (*o.method_type).clone()).collect(),
                            p,
                        ));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Methods of `name` and its ancestors, with its parameters replaced by
    /// `args`: the first declaration of a method name wins.
    fn collect_methods(
        &self,
        name: &TypeName,
        args: &[Ty],
        singleton: bool,
        methods: &mut Methods,
        depth: usize,
    ) {
        if depth > 32 {
            return;
        }
        let Some(info) = self.lookup(name) else {
            return;
        };
        let factory = Factory::new(self);
        let vars: Vec<String> = info.params.iter().map(|p| p.name.clone()).collect();
        let s = if !singleton && vars.len() == args.len() && !vars.is_empty() {
            Some(Substitution::build(
                &vars,
                Some(args.to_vec()),
                None,
                None,
                None,
            ))
        } else {
            None
        };
        for (mname, mts, private) in self.declared_methods(info, singleton) {
            if methods.key(&mname, self) {
                continue;
            }
            let overloads = mts
                .iter()
                .map(|mt| {
                    let m: MethodType = factory.method_type(mt);
                    MethodOverload {
                        method_type: match &s {
                            Some(s) => m.subst(s),
                            None => m,
                        },
                        method_defs: vec![],
                    }
                })
                .collect();
            methods.insert(
                &mname,
                Entry {
                    method_name: mname.clone(),
                    overloads: Some(std::rc::Rc::new(overloads)),
                    private_method: private,
                },
            );
        }
        let ancestors = if singleton {
            self.one_singleton_ancestors(name)
        } else {
            self.one_instance_ancestors(name)
        };
        let applied = |a: &Ancestor| -> Option<(TypeName, Vec<Ty>, bool)> {
            match a {
                Ancestor::Instance { name: n, args: as_ } => {
                    let map: Vec<(String, RbsType)> = vars
                        .iter()
                        .cloned()
                        .zip(args.iter().map(|t| factory.type_1(t)))
                        .collect();
                    let as_: Vec<Ty> = as_.iter().map(|t| factory.ty(&rbs_sub(t, &map))).collect();
                    Some((n.clone(), as_, false))
                }
                Ancestor::Singleton { name: n } => Some((n.clone(), vec![], true)),
            }
        };
        let mut chain: Vec<&Ancestor> = Vec::new();
        chain.extend(ancestors.prepended_modules.iter());
        chain.extend(ancestors.included_modules.iter());
        chain.extend(ancestors.included_interfaces.iter());
        chain.extend(ancestors.extended_modules.iter());
        chain.extend(ancestors.extended_interfaces.iter());
        chain.extend(ancestors.super_class.iter());
        for a in chain {
            if let Some((n, as_, sing)) = applied(a) {
                self.collect_methods(&n, &as_, sing, methods, depth + 1);
            }
        }
    }
}

impl Hierarchy for Declared {
    fn type_params(&self, name: &TypeName) -> Option<Vec<RbsTypeParam>> {
        self.lookup(name).map(|i| i.params.clone())
    }

    fn expand_alias2(&self, name: &TypeName, args: &[RbsType]) -> Option<RbsType> {
        let info = self.lookup(name)?;
        let DeclKind::Alias(body) = &info.kind else {
            return None;
        };
        if info.params.len() != args.len() {
            return None;
        }
        let map: Vec<(String, RbsType)> = info
            .params
            .iter()
            .map(|p| p.name.clone())
            .zip(args.iter().cloned())
            .collect();
        Some(rbs_sub(body, &map))
    }

    fn normalize_module_name(&self, name: &TypeName) -> TypeName {
        absolute(name)
    }

    fn one_instance_ancestors(&self, name: &TypeName) -> OneAncestors {
        let Some(info) = self.lookup(name) else {
            return OneAncestors::default();
        };
        let params = Some(info.params.iter().map(|p| p.name.clone()).collect());
        let (included_modules, included_interfaces) = self.mixins(info, MixinKind::Include);
        let (prepended_modules, _) = self.mixins(info, MixinKind::Prepend);
        let super_class = match &info.kind {
            DeclKind::Class {
                super_class: Some((n, args)),
            } => Some(Ancestor::Instance {
                name: absolute(n),
                args: args.clone(),
            }),
            DeclKind::Class { super_class: None } if key_of(name) != "BasicObject" => {
                Some(Ancestor::Instance {
                    name: absolute(&crate::rbs::ast::TypeName::from_data(
                        crate::rbs::ast::TypeNameData {
                            absolute: true,
                            path: vec![],
                            name: "Object".into(),
                        },
                    )),
                    args: vec![],
                })
            }
            _ => None,
        };
        OneAncestors {
            params,
            super_class,
            included_modules,
            included_interfaces,
            prepended_modules,
            ..Default::default()
        }
    }

    fn one_singleton_ancestors(&self, name: &TypeName) -> OneAncestors {
        let Some(info) = self.lookup(name) else {
            return OneAncestors::default();
        };
        let (extended_modules, extended_interfaces) = self.mixins(info, MixinKind::Extend);
        let object = crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
            absolute: true,
            path: vec![],
            name: "Object".into(),
        });
        let super_class = match &info.kind {
            DeclKind::Class {
                super_class: Some((n, _)),
            } => Some(Ancestor::Singleton { name: absolute(n) }),
            DeclKind::Class { super_class: None } if key_of(name) == "BasicObject" => {
                Some(Ancestor::Instance {
                    name: crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
                        absolute: true,
                        path: vec![],
                        name: "Class".into(),
                    }),
                    args: vec![],
                })
            }
            DeclKind::Class { super_class: None } => Some(Ancestor::Singleton { name: object }),
            _ => Some(Ancestor::Instance {
                name: crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
                    absolute: true,
                    path: vec![],
                    name: "Module".into(),
                }),
                args: vec![],
            }),
        };
        OneAncestors {
            params: None,
            super_class,
            extended_modules,
            extended_interfaces,
            ..Default::default()
        }
    }

    /// `Interface::Builder#shape` for class, singleton, and interface types,
    /// with the substitutions Steep's `raw_shape` and `shape` apply.
    fn shape(&self, ty: &Ty, config: &BuilderConfig) -> Option<Shape> {
        let factory = Factory::new(self);
        let (kind, name, args) = match ty {
            Ty::Name {
                kind: kind @ (NameKind::Instance | NameKind::Interface | NameKind::Singleton),
                name,
                args,
            } => (*kind, name, args),
            _ => return None,
        };
        let info = self.lookup(name)?;
        let own: Vec<Ty> = info
            .params
            .iter()
            .map(|p| Ty::Var(p.name.clone()))
            .collect();
        let mut methods = Methods::default();
        self.collect_methods(name, &own, kind == NameKind::Singleton, &mut methods, 0);
        let raw = Shape {
            ty: Ty::Bot,
            private: true,
            methods,
        };
        let app_subst = if args.is_empty() {
            Substitution::empty()
        } else {
            let vars: Vec<String> = info.params.iter().map(|p| p.name.clone()).collect();
            Substitution::build(&vars, Some(args.to_vec()), None, None, None)
        };
        let class_subst = |ty: &Ty| {
            let (module, instance) = match ty {
                Ty::Name {
                    kind: NameKind::Singleton,
                    name,
                    ..
                } => (ty.clone(), factory.instance_type(name, None)),
                _ => (
                    Ty::singleton(name.clone()),
                    factory.instance_type(name, None),
                ),
            };
            Substitution::build(
                &[],
                Some(vec![]),
                Some(instance),
                Some(module),
                Some(ty.clone()),
            )
        };
        let shape = match kind {
            NameKind::Singleton => raw.subst(&class_subst(ty), None),
            NameKind::Instance => raw.subst(&class_subst(ty).merge(&app_subst), Some(ty.clone())),
            _ => raw.subst(
                &Substitution::build(&[], Some(vec![]), None, None, Some(ty.clone()))
                    .merge(&app_subst),
                Some(ty.clone()),
            ),
        };
        if ty.free_variables().contains(&super::ty::FreeVar::SelfType) {
            return Some(shape);
        }
        Some(match config.subst() {
            Some(s) => shape.subst(&s, None),
            None => shape,
        })
    }
}

/// Every name a declaration's types use, read from the top level: the
/// environment resolves names before Steep sees them, and this stand-in
/// resolves them the one way it knows.
fn absolutize_decl(decl: &mut Decl) {
    match decl {
        Decl::Class {
            type_params,
            super_class,
            members,
            ..
        } => {
            absolutize_params(type_params);
            if let Some(s) = super_class {
                s.name = s.name.absolute();
                s.args.iter_mut().for_each(absolutize);
            }
            members.iter_mut().for_each(absolutize_member);
        }
        Decl::Module {
            type_params,
            self_types,
            members,
            ..
        } => {
            absolutize_params(type_params);
            for s in self_types {
                s.name = s.name.absolute();
                s.args.iter_mut().for_each(absolutize);
            }
            members.iter_mut().for_each(absolutize_member);
        }
        Decl::Interface {
            type_params,
            members,
            ..
        } => {
            absolutize_params(type_params);
            members.iter_mut().for_each(absolutize_member);
        }
        Decl::TypeAlias {
            type_params, ty, ..
        } => {
            absolutize_params(type_params);
            absolutize(ty);
        }
        Decl::Constant { ty, .. } | Decl::Global { ty, .. } => absolutize(ty),
        _ => {}
    }
}

fn absolutize_member(m: &mut Member) {
    match m {
        Member::MethodDefinition { overloads, .. } => {
            for o in overloads {
                absolutize_method_type(std::sync::Arc::make_mut(&mut o.method_type));
            }
        }
        Member::InstanceVariable { ty, .. }
        | Member::ClassInstanceVariable { ty, .. }
        | Member::ClassVariable { ty, .. } => absolutize(ty),
        Member::Attribute { ty, .. } => absolutize(ty),
        Member::Mixin { name, args, .. } => {
            *name = name.absolute();
            args.iter_mut().for_each(absolutize);
        }
        Member::Decl(d) => absolutize_decl(std::sync::Arc::make_mut(d)),
        _ => {}
    }
}

fn absolutize_params(ps: &mut [RbsTypeParam]) {
    for p in ps {
        for t in [&mut p.upper_bound, &mut p.lower_bound, &mut p.default_type]
            .into_iter()
            .flatten()
        {
            absolutize(t);
        }
    }
}

fn absolutize_method_type(m: &mut crate::rbs::ast::MethodType) {
    absolutize_params(&mut m.type_params);
    m.func.types_mut().into_iter().for_each(absolutize);
    if let Some(b) = &mut m.block {
        b.func.types_mut().into_iter().for_each(absolutize);
        if let Some(t) = &mut b.self_type {
            absolutize(t);
        }
    }
}

fn absolutize(t: &mut RbsType) {
    match &mut t.kind {
        TypeKind::ClassInstance { name, .. }
        | TypeKind::Interface { name, .. }
        | TypeKind::Alias { name, .. }
        | TypeKind::ClassSingleton { name, .. } => *name = name.absolute(),
        _ => {}
    }
    for c in t.children_mut() {
        absolutize(c);
    }
}
