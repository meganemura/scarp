//! `RBS::DefinitionBuilder::MethodBuilder` of the rbs gem 4.2.0: the
//! methods one class, module, or interface declares itself, before any
//! ancestor is looked at, with the visibility each `public`/`private` line
//! gives, and their order for definition (an alias after its original).
//! It reads declarations only; `builder` merges the ancestors' methods.

use std::collections::HashMap;

use std::sync::Arc;

use super::ast::*;
use super::definition::{Accessibility, MemberRef};
use super::env::{Environment, OrderedMap, decl_members, decl_type_params};
use super::errors::{Location, RbsError};
use super::store::{Cache, MethodShelves};
use super::subst::Subst;
use super::types;

/// The member a method comes from, with the types its declaration's
/// parameters were renamed into (`align_params`).
#[derive(Clone, Debug)]
pub enum Original {
    Method {
        member: MemberRef,
        overloads: Arc<Vec<Overload>>,
    },
    Attribute {
        member: MemberRef,
        ty: Type,
    },
    Alias {
        member: MemberRef,
    },
}

impl Original {
    pub fn member(&self) -> &MemberRef {
        match self {
            Original::Method { member, .. }
            | Original::Attribute { member, .. }
            | Original::Alias { member } => member,
        }
    }

    pub fn location(&self) -> Location {
        self.member().location()
    }
}

/// `Methods::Definition`.
#[derive(Clone, Debug)]
pub struct MethodDef {
    pub name: String,
    pub originals: Vec<Original>,
    /// The overloading (`...`) definitions, with their aligned overloads.
    pub overloads: Vec<(MemberRef, Arc<Vec<Overload>>)>,
    pub accessibilities: Vec<Accessibility>,
}

impl MethodDef {
    fn empty(name: &str) -> MethodDef {
        MethodDef {
            name: name.to_string(),
            originals: vec![],
            overloads: vec![],
            accessibilities: vec![],
        }
    }

    pub fn original(&self) -> Option<&Original> {
        self.originals.first()
    }

    /// `accessibility`; the gem raises for an alias, which has none.
    pub fn accessibility(&self) -> Result<Accessibility, Box<RbsError>> {
        if let Some(Original::Alias { .. }) = self.original() {
            return Err(RbsError::Runtime("alias member doesn't have accessibility".into()).into());
        }
        self.accessibilities
            .first()
            .copied()
            .ok_or_else(|| Box::new(RbsError::Runtime("no accessibility".into())))
    }
}

/// `MethodBuilder::Methods`.
pub struct Methods {
    pub ty: Type,
    pub methods: OrderedMap<String, MethodDef>,
}

impl Methods {
    fn validate(self) -> Result<Methods, Box<RbsError>> {
        for d in self.methods.values() {
            if d.originals.len() > 1 {
                return Err(RbsError::DuplicatedMethodDefinition {
                    self_type: self.ty.clone(),
                    method_name: d.name.clone(),
                    members: d.originals.iter().map(|o| o.location()).collect(),
                }
                .into());
            }
        }
        Ok(self)
    }

    /// `each`: the methods in the order of TSort's strongly connected
    /// components over alias edges, so an original comes before its alias.
    /// A cycle of aliases is an error at its place in that order.
    pub fn each(&self) -> Vec<Result<&MethodDef, Box<RbsError>>> {
        let defs: Vec<&MethodDef> = self.methods.values().collect();
        let index: HashMap<&str, usize> = defs
            .iter()
            .enumerate()
            .map(|(i, d)| (d.name.as_str(), i))
            .collect();
        let child = |i: usize| -> Option<usize> {
            match defs[i].original() {
                Some(Original::Alias { member }) => match member.member() {
                    Member::Alias { old_name, .. } => index.get(old_name.as_str()).copied(),
                    _ => None,
                },
                _ => None,
            }
        };
        let mut out = Vec::new();
        let n = defs.len();
        let mut order: Vec<Option<usize>> = vec![None; n];
        let mut low = vec![0usize; n];
        let mut on_stack = vec![false; n];
        let mut stack: Vec<usize> = Vec::new();
        let mut counter = 0;
        // Each node has at most one child, so the depth-first search is a walk.
        for root in 0..n {
            if order[root].is_some() {
                continue;
            }
            let mut path: Vec<usize> = Vec::new();
            let mut node = Some(root);
            while let Some(v) = node {
                order[v] = Some(counter);
                low[v] = counter;
                counter += 1;
                stack.push(v);
                on_stack[v] = true;
                path.push(v);
                node = match child(v) {
                    Some(c) if order[c].is_none() => Some(c),
                    Some(c) => {
                        if on_stack[c] {
                            low[v] = low[v].min(order[c].unwrap());
                        }
                        None
                    }
                    None => None,
                };
            }
            while let Some(v) = path.pop() {
                if let Some(&parent) = path.last() {
                    let _ = parent;
                }
                if low[v] == order[v].unwrap() {
                    let mut scc = Vec::new();
                    loop {
                        let w = stack.pop().unwrap();
                        on_stack[w] = false;
                        scc.push(w);
                        if w == v {
                            break;
                        }
                    }
                    scc.reverse();
                    if scc.len() > 1 {
                        out.push(Err(RbsError::RecursiveAliasDefinition {
                            self_type: self.ty.clone(),
                            defs: scc
                                .iter()
                                .map(|&i| {
                                    (
                                        defs[i].name.clone(),
                                        defs[i].original().map(|o| o.location()),
                                    )
                                })
                                .collect(),
                        }
                        .into()));
                    } else {
                        out.push(Ok(defs[scc[0]]));
                    }
                }
                if let Some(&parent) = path.last() {
                    low[parent] = low[parent].min(low[v]);
                }
            }
        }
        out
    }
}

pub struct MethodBuilder<'e> {
    pub env: &'e Environment,
    instance_methods: Cache<'e, Methods>,
    singleton_methods: Cache<'e, Methods>,
    interface_methods: Cache<'e, Methods>,
}

fn visibility(v: Visibility) -> Option<Accessibility> {
    match v {
        Visibility::Unspecified => None,
        Visibility::Public => Some(Accessibility::Public),
        Visibility::Private => Some(Accessibility::Private),
    }
}

impl<'e> MethodBuilder<'e> {
    pub fn new(env: &'e Environment) -> MethodBuilder<'e> {
        MethodBuilder::shared(env, None)
    }

    /// A builder that reads and adds to `shelves`, which hold what is built of `env`.
    pub fn shared(env: &'e Environment, shelves: Option<&'e MethodShelves>) -> MethodBuilder<'e> {
        MethodBuilder {
            env,
            instance_methods: Cache::new(shelves.map(|s| &s.instance)),
            singleton_methods: Cache::new(shelves.map(|s| &s.singleton)),
            interface_methods: Cache::new(shelves.map(|s| &s.interface)),
        }
    }

    pub fn build_instance(&self, type_name: &TypeName) -> Result<Arc<Methods>, Box<RbsError>> {
        if let Some(m) = self.instance_methods.get(type_name) {
            return Ok(m);
        }
        let entry = self
            .env
            .class_decls
            .get(type_name)
            .ok_or_else(|| RbsError::Runtime(format!("unknown class {type_name}")))?;
        let args: Vec<Type> = entry
            .type_params()?
            .iter()
            .map(|p| Type {
                kind: TypeKind::Variable(p.name.clone()),
                loc: p.loc,
            })
            .collect();
        let mut methods = Methods {
            ty: types::class_instance(type_name.clone(), args),
            methods: OrderedMap::default(),
        };
        for d in &entry.decls {
            let subst = entry.align_params(&d.decl)?;
            let mut accessibility = Accessibility::Public;
            for (index, member) in decl_members(&d.decl).iter().enumerate() {
                let member_ref = MemberRef {
                    decl: d.decl.clone(),
                    index,
                };
                match member {
                    Member::Public(_) => accessibility = Accessibility::Public,
                    Member::Private(_) => accessibility = Accessibility::Private,
                    Member::MethodDefinition {
                        kind,
                        visibility: v,
                        ..
                    } => {
                        let a = match kind {
                            MethodKind::Instance => visibility(*v).unwrap_or(accessibility),
                            MethodKind::SingletonInstance => Accessibility::Private,
                            MethodKind::Singleton => continue,
                        };
                        build_method(&mut methods, member_ref, subst.as_ref(), a);
                    }
                    Member::Attribute {
                        kind: MethodKind::Instance,
                        visibility: v,
                        ..
                    } => {
                        let a = visibility(*v).unwrap_or(accessibility);
                        build_attribute(&mut methods, member_ref, subst.as_ref(), a);
                    }
                    Member::Alias {
                        kind: MethodKind::Instance,
                        ..
                    } => build_alias(&mut methods, member_ref),
                    _ => {}
                }
            }
        }
        let m = Arc::new(methods.validate()?);
        Ok(self.instance_methods.put(type_name.clone(), m))
    }

    pub fn build_singleton(&self, type_name: &TypeName) -> Result<Arc<Methods>, Box<RbsError>> {
        if let Some(m) = self.singleton_methods.get(type_name) {
            return Ok(m);
        }
        let entry = self
            .env
            .class_decls
            .get(type_name)
            .ok_or_else(|| RbsError::Runtime(format!("unknown class {type_name}")))?;
        let mut methods = Methods {
            ty: types::mk(TypeKind::ClassSingleton {
                name: type_name.clone(),
                args: vec![],
            }),
            methods: OrderedMap::default(),
        };
        // A singleton method takes no visibility from `public`/`private`
        // lines, which apply to instance methods.
        for d in &entry.decls {
            for (index, member) in decl_members(&d.decl).iter().enumerate() {
                let member_ref = MemberRef {
                    decl: d.decl.clone(),
                    index,
                };
                match member {
                    Member::MethodDefinition {
                        kind: MethodKind::Singleton | MethodKind::SingletonInstance,
                        visibility: v,
                        ..
                    } => {
                        let a = visibility(*v).unwrap_or(Accessibility::Public);
                        build_method(&mut methods, member_ref, None, a);
                    }
                    Member::Attribute {
                        kind: MethodKind::Singleton,
                        visibility: v,
                        ..
                    } => {
                        let a = visibility(*v).unwrap_or(Accessibility::Public);
                        build_attribute(&mut methods, member_ref, None, a);
                    }
                    Member::Alias {
                        kind: MethodKind::Singleton,
                        ..
                    } => build_alias(&mut methods, member_ref),
                    _ => {}
                }
            }
        }
        let m = Arc::new(methods.validate()?);
        Ok(self.singleton_methods.put(type_name.clone(), m))
    }

    pub fn build_interface(&self, type_name: &TypeName) -> Result<Arc<Methods>, Box<RbsError>> {
        if let Some(m) = self.interface_methods.get(type_name) {
            return Ok(m);
        }
        let entry = self
            .env
            .interface_decls
            .get(type_name)
            .ok_or_else(|| RbsError::Runtime(format!("unknown interface {type_name}")))?;
        let args: Vec<Type> = decl_type_params(&entry.decl)
            .iter()
            .map(|p| types::var(&p.name))
            .collect();
        let mut methods = Methods {
            ty: types::mk(TypeKind::Interface {
                name: type_name.clone(),
                args,
            }),
            methods: OrderedMap::default(),
        };
        for (index, member) in decl_members(&entry.decl).iter().enumerate() {
            let member_ref = MemberRef {
                decl: entry.decl.clone(),
                index,
            };
            match member {
                Member::MethodDefinition { .. } => {
                    build_method(&mut methods, member_ref, None, Accessibility::Public)
                }
                Member::Alias { .. } => build_alias(&mut methods, member_ref),
                _ => {}
            }
        }
        let m = Arc::new(methods.validate()?);
        Ok(self.interface_methods.put(type_name.clone(), m))
    }
}

fn entry<'a>(methods: &'a mut Methods, name: &str) -> &'a mut MethodDef {
    let key = name.to_string();
    if !methods.methods.contains_key(&key) {
        methods.methods.insert(key.clone(), MethodDef::empty(name));
    }
    methods.methods.get_mut(&key).unwrap()
}

fn build_alias(methods: &mut Methods, member: MemberRef) {
    let Member::Alias { new_name, .. } = member.member() else {
        return;
    };
    let name = new_name.clone();
    entry(methods, &name)
        .originals
        .push(Original::Alias { member });
}

fn build_attribute(
    methods: &mut Methods,
    member: MemberRef,
    subst: Option<&Subst>,
    accessibility: Accessibility,
) {
    let Member::Attribute { attr, name, ty, .. } = member.member() else {
        return;
    };
    let ty = match subst {
        Some(s) => types::sub(ty, s),
        None => Type::clone(ty),
    };
    let name = name.clone();
    if matches!(attr, AttrKind::Reader | AttrKind::Accessor) {
        let d = entry(methods, &name);
        d.accessibilities.push(accessibility);
        d.originals.push(Original::Attribute {
            member: member.clone(),
            ty: ty.clone(),
        });
    }
    if matches!(attr, AttrKind::Writer | AttrKind::Accessor) {
        let d = entry(methods, &format!("{name}="));
        d.accessibilities.push(accessibility);
        d.originals.push(Original::Attribute { member, ty });
    }
}

fn build_method(
    methods: &mut Methods,
    member: MemberRef,
    subst: Option<&Subst>,
    accessibility: Accessibility,
) {
    let Member::MethodDefinition {
        name,
        overloads,
        overloading,
        ..
    } = member.member()
    else {
        return;
    };
    let overloads = Arc::new(match subst {
        Some(s) => overloads
            .iter()
            .map(|o| Overload {
                annotations: o.annotations.clone(),
                method_type: Arc::new(types::method_type_sub(&o.method_type, s)),
            })
            .collect(),
        None => overloads.clone(),
    });
    let overloading = *overloading;
    let name = name.clone();
    let d = entry(methods, &name);
    if overloading {
        d.overloads.push((member, overloads));
    } else {
        d.accessibilities.push(accessibility);
        d.originals.push(Original::Method { member, overloads });
    }
}
