//! `RBS::DefinitionBuilder::AncestorBuilder` of the rbs gem 4.3.0: the
//! direct ancestors of one declaration (`one_*_ancestors`) and the whole
//! linearized chain (`instance_ancestors`, `singleton_ancestors`,
//! `interface_ancestors`), with the errors the gem raises on the way. It
//! reads an `Environment` and caches what it builds; it knows no methods.

use std::cell::Cell;
use std::sync::Arc;

use super::ast::{Decl, Member, MixinKind as AstMixinKind, Type, TypeKind, TypeName, TypeParam};
use super::definition::{
    Ancestor, AncestorSource, InstanceAncestors, MemberRef, SingletonAncestors,
};
use super::env::{ClassEntry, Environment, decl_loc, decl_members, decl_super};
use super::errors::{Location, MixinKind, RbsError};
use super::gem_version;
use super::store::{AncestorShelves, Cache};
use super::subst::Subst;
use super::types;

/// The deepest chain of nested ancestor builds before scarp reports what
/// the gem dies of, `SystemStackError`. Real hierarchies are a few dozen deep.
const MAX_DEPTH: usize = 512;

/// `AncestorBuilder::OneAncestors`. A list the kind of declaration cannot
/// have is `None`, as the gem's is `nil`.
#[derive(Clone, Debug)]
pub struct OneAncestors {
    pub type_name: TypeName,
    pub params: Option<Vec<String>>,
    pub super_class: Option<Ancestor>,
    pub self_types: Option<Vec<Ancestor>>,
    pub included_modules: Option<Vec<Ancestor>>,
    pub included_interfaces: Option<Vec<Ancestor>>,
    pub prepended_modules: Option<Vec<Ancestor>>,
    pub extended_modules: Option<Vec<Ancestor>>,
    pub extended_interfaces: Option<Vec<Ancestor>>,
}

impl OneAncestors {
    /// `each_ancestor`, in the gem's order.
    pub fn each_ancestor(&self) -> impl Iterator<Item = &Ancestor> {
        self.super_class
            .iter()
            .chain(self.self_types.iter().flatten())
            .chain(self.included_modules.iter().flatten())
            .chain(self.included_interfaces.iter().flatten())
            .chain(self.prepended_modules.iter().flatten())
            .chain(self.extended_modules.iter().flatten())
            .chain(self.extended_interfaces.iter().flatten())
    }

    fn empty(type_name: &TypeName) -> OneAncestors {
        OneAncestors {
            type_name: type_name.clone(),
            params: None,
            super_class: None,
            self_types: None,
            included_modules: None,
            included_interfaces: None,
            prepended_modules: None,
            extended_modules: None,
            extended_interfaces: None,
        }
    }
}

fn runtime(m: impl Into<String>) -> Box<RbsError> {
    Box::new(RbsError::Runtime(m.into()))
}

fn vars_of(params: &[TypeParam]) -> Vec<Type> {
    params
        .iter()
        .map(|p| Type {
            kind: TypeKind::Variable(p.name.clone()),
            loc: p.loc,
        })
        .collect()
}

/// `InvalidTypeApplicationError.check!`.
pub fn check_type_application(
    type_name: &TypeName,
    args: &[Type],
    params: &[TypeParam],
    location: Option<Location>,
) -> Result<(), Box<RbsError>> {
    let min = params.iter().filter(|p| p.default_type.is_none()).count();
    if min <= args.len() && args.len() <= params.len() {
        Ok(())
    } else {
        Err(RbsError::InvalidTypeApplication {
            type_name: type_name.clone(),
            args: args.to_vec(),
            params: params.to_vec(),
            location,
        }
        .into())
    }
}

/// `InvalidTypeApplicationError.check2!`: the parameters come from the environment.
pub fn check_type_application2(
    env: &Environment,
    type_name: &TypeName,
    args: &[Type],
    location: Option<Location>,
) -> Result<(), Box<RbsError>> {
    let params: &[TypeParam] = match type_name.kind() {
        types::NameKind::Class => env
            .normalized_module_class_entry(type_name)
            .ok_or_else(|| runtime(format!("unknown module {type_name}")))?
            .type_params()?,
        types::NameKind::Interface => match env.interface_decls.get(type_name) {
            Some(e) => super::env::decl_type_params(&e.decl),
            None => return Err(runtime(format!("key not found: {type_name}"))),
        },
        types::NameKind::Alias => match env.type_alias_decls.get(type_name) {
            Some(e) => super::env::decl_type_params(&e.decl),
            None => return Err(runtime(format!("key not found: {type_name}"))),
        },
    };
    check_type_application(type_name, args, params, location)
}

impl InstanceAncestors {
    /// `InstanceAncestors#apply`: the chain with the parameters given `args`.
    pub fn apply(
        &self,
        args: &[Type],
        env: &Environment,
        location: Option<Location>,
    ) -> Result<Vec<Ancestor>, Box<RbsError>> {
        check_type_application2(env, &self.type_name, args, location)?;
        if self.params.len() != args.len() {
            return Err(runtime("Broken substitution"));
        }
        let subst = Subst::build(&self.params, args);
        Ok(self
            .ancestors
            .iter()
            .map(|a| match a {
                Ancestor::Instance { name, args, source } if !args.is_empty() => {
                    Ancestor::Instance {
                        name: name.clone(),
                        args: args.iter().map(|t| types::sub(t, &subst)).collect(),
                        source: source.clone(),
                    }
                }
                a => a.clone(),
            })
            .collect())
    }
}

fn fill_ancestor_source(a: Ancestor, name: &TypeName, source: &AncestorSource) -> Ancestor {
    match a {
        Ancestor::Instance {
            name: n,
            args,
            source: AncestorSource::None,
        } if &n == name => Ancestor::Instance {
            name: n,
            args,
            source: source.clone(),
        },
        a => a,
    }
}

/// `RecursiveAncestorError.check!`.
fn check_recursive(
    self_ancestor: &Ancestor,
    building: &[Ancestor],
    location: Location,
) -> Result<(), Box<RbsError>> {
    let found = match self_ancestor {
        Ancestor::Instance { name, .. } => building
            .iter()
            .any(|a| matches!(a, Ancestor::Instance { name: n, .. } if n == name)),
        Ancestor::Singleton { .. } => building.iter().any(|a| a.same(self_ancestor)),
    };
    if found {
        let mut ancestors = building.to_vec();
        ancestors.push(self_ancestor.clone());
        Err(RbsError::RecursiveAncestor {
            ancestors,
            location,
        }
        .into())
    } else {
        Ok(())
    }
}

pub struct AncestorBuilder<'e> {
    pub env: &'e Environment,
    one_instance_cache: Cache<'e, OneAncestors>,
    instance_cache: Cache<'e, InstanceAncestors>,
    one_singleton_cache: Cache<'e, OneAncestors>,
    singleton_cache: Cache<'e, SingletonAncestors>,
    one_interface_cache: Cache<'e, OneAncestors>,
    interface_cache: Cache<'e, InstanceAncestors>,
    depth: Cell<usize>,
}

/// Which lists of `OneAncestors` a mixin may go to.
struct MixinTargets<'a> {
    included_modules: Option<&'a mut Vec<Ancestor>>,
    included_interfaces: Option<&'a mut Vec<Ancestor>>,
    prepended_modules: Option<&'a mut Vec<Ancestor>>,
    extended_modules: Option<&'a mut Vec<Ancestor>>,
    extended_interfaces: Option<&'a mut Vec<Ancestor>>,
}

impl<'e> AncestorBuilder<'e> {
    pub fn new(env: &'e Environment) -> AncestorBuilder<'e> {
        AncestorBuilder::shared(env, None)
    }

    /// A builder that reads and adds to `shelves`, which hold what is built of `env`.
    pub fn shared(
        env: &'e Environment,
        shelves: Option<&'e AncestorShelves>,
    ) -> AncestorBuilder<'e> {
        AncestorBuilder {
            env,
            one_instance_cache: Cache::new(shelves.map(|s| &s.one_instance)),
            instance_cache: Cache::new(shelves.map(|s| &s.instance)),
            one_singleton_cache: Cache::new(shelves.map(|s| &s.one_singleton)),
            singleton_cache: Cache::new(shelves.map(|s| &s.singleton)),
            one_interface_cache: Cache::new(shelves.map(|s| &s.one_interface)),
            interface_cache: Cache::new(shelves.map(|s| &s.interface)),
            depth: Cell::new(0),
        }
    }

    fn entry(&self, name: &TypeName, what: &str) -> Result<&'e ClassEntry, Box<RbsError>> {
        self.env
            .class_decls
            .get(name)
            .ok_or_else(|| runtime(format!("Unknown name for {what}: {name}")))
    }

    /// `validate_super_class!`: every superclass written must be the same.
    fn validate_super_class(
        &self,
        type_name: &TypeName,
        entry: &ClassEntry,
    ) -> Result<(), Box<RbsError>> {
        let with_super: Vec<_> = entry
            .decls
            .iter()
            .filter(|d| decl_super(&d.decl).is_some())
            .collect();
        if with_super.len() <= 1 {
            return Ok(());
        }
        let mut supers: Vec<(TypeName, Vec<Type>)> = Vec::new();
        for d in with_super {
            let s = decl_super(&d.decl).unwrap();
            let mut args = s.args.clone();
            if let Some(align) = entry.align_params(&d.decl)? {
                args = args.iter().map(|t| types::sub(t, &align)).collect();
            }
            if !supers
                .iter()
                .any(|(n, a)| n == &s.name && types::types_eq(a, &args))
            {
                supers.push((s.name.clone(), args));
            }
        }
        if supers.len() == 1 {
            return Ok(());
        }
        Err(RbsError::SuperclassMismatch {
            name: type_name.clone(),
            location: entry.primary_decl().location(),
        }
        .into())
    }

    /// The superclass checks `one_instance_ancestors` and
    /// `one_singleton_ancestors` share: the name of the superclass, found,
    /// and not a module.
    fn super_name(&self, entry: &ClassEntry) -> Result<TypeName, Box<RbsError>> {
        let primary = entry.primary_decl();
        let super_class = decl_super(&primary.decl);
        let super_name = match super_class {
            Some(s) => s.name.clone(),
            None => TypeName::root("Object"),
        };
        let not_found = |type_name: TypeName| -> Box<RbsError> {
            RbsError::NoSuperclassFound {
                type_name,
                location: decl_loc(&primary.decl),
            }
            .into()
        };
        // 4.4 names the class as it is written, and does not look for a relative name, which
        // the resolution left unresolved, at the top level.
        let written = super_name.clone();
        let super_name = self.env.normalize_module_name(&super_name);
        if gem_version::is_4_4() && !(written.absolute && self.env.module_name(&super_name)) {
            return Err(not_found(written));
        }
        if !self.env.module_name(&super_name) {
            return Err(not_found(super_name));
        }
        if let Some(s) = super_class {
            let n = self.env.normalize_type_name(&s.name);
            if !(self.env.class_decl(&n) || self.env.class_alias(&n)) {
                return Err(RbsError::InheritModule {
                    super_name: s.name.clone(),
                    super_args: s.args.clone(),
                    location: s.loc,
                }
                .into());
            }
        }
        Ok(super_name)
    }

    pub fn one_instance_ancestors(
        &self,
        type_name: &TypeName,
    ) -> Result<Arc<OneAncestors>, Box<RbsError>> {
        let type_name = self.env.normalize_module_name(type_name);
        if let Some(a) = self.one_instance_cache.get(&type_name) {
            return Ok(a);
        }
        let entry = self.entry(&type_name, "one_instance_ancestors")?;
        let params: Vec<String> = entry
            .type_params()?
            .iter()
            .map(|p| p.name.clone())
            .collect();
        let mut a = OneAncestors::empty(&type_name);
        a.params = Some(params);
        a.included_modules = Some(vec![]);
        a.included_interfaces = Some(vec![]);
        a.prepended_modules = Some(vec![]);
        if entry.is_class {
            self.validate_super_class(&type_name, entry)?;
            if type_name != TypeName::root("BasicObject") {
                let primary = entry.primary_decl();
                let super_class = decl_super(&primary.decl);
                let super_name = self.super_name(entry)?;
                let mut super_args = vec![];
                if let Some(s) = super_class {
                    check_type_application2(self.env, &s.name, &s.args, Some(s.loc))?;
                    super_args = s.args.clone();
                }
                let super_entry = self
                    .env
                    .normalized_class_entry(&super_name)
                    .ok_or_else(|| runtime(format!("not a class: {super_name}")))?;
                let super_args = types::normalize_args(super_entry.type_params()?, &super_args);
                a.super_class = Some(Ancestor::Instance {
                    name: super_name,
                    args: super_args,
                    source: AncestorSource::Super,
                });
            }
        } else {
            let mut self_types = vec![];
            let entry_self_types = entry.self_types()?;
            if entry_self_types.is_empty() {
                self_types.push(Ancestor::Instance {
                    name: TypeName::root("Object"),
                    args: vec![],
                    source: AncestorSource::None,
                });
            } else {
                for (module_self, _) in entry_self_types {
                    let self_name = self.env.normalize_type_name(&module_self.name);
                    let resolved = module_self.name.absolute || !gem_version::is_4_4();
                    let found = resolved
                        && (self.env.module_name(&self_name)
                            || !module_self.singleton && self.env.interface_name(&self_name));
                    if !found {
                        return Err(RbsError::NoSelfTypeFound {
                            type_name: module_self.name.clone(),
                            location: module_self.loc,
                        }
                        .into());
                    }
                    if module_self.singleton {
                        let e = self
                            .env
                            .normalized_module_class_entry(&module_self.name)
                            .ok_or_else(|| {
                                let name = &module_self.name;
                                runtime(format!("unknown module {name}"))
                            })?;
                        self_types.push(Ancestor::Singleton {
                            name: e.name.clone(),
                            source: AncestorSource::SelfType(module_self.loc),
                        });
                        continue;
                    }
                    check_type_application2(
                        self.env,
                        &module_self.name,
                        &module_self.args,
                        Some(module_self.loc),
                    )?;
                    let mut module_name = module_self.name.clone();
                    let mut self_args = None;
                    if module_name.is_class() {
                        let e = self
                            .env
                            .normalized_module_class_entry(&module_name)
                            .ok_or_else(|| runtime(format!("unknown module {module_name}")))?;
                        module_name = e.name.clone();
                        self_args =
                            Some(types::normalize_args(e.type_params()?, &module_self.args));
                    }
                    if module_name.is_interface() {
                        let e = self
                            .env
                            .interface_decls
                            .get(&module_name)
                            .ok_or_else(|| runtime(format!("key not found: {module_name}")))?;
                        self_args = Some(types::normalize_args(
                            super::env::decl_type_params(&e.decl),
                            &module_self.args,
                        ));
                    }
                    let self_args = self_args.ok_or_else(|| runtime("self type args"))?;
                    self_types.push(Ancestor::Instance {
                        name: module_name,
                        args: self_args,
                        source: AncestorSource::SelfType(module_self.loc),
                    });
                }
            }
            a.self_types = Some(self_types);
        }
        let (mut im, mut ii, mut pm) = (vec![], vec![], vec![]);
        self.mixin_ancestors(
            entry,
            &type_name,
            MixinTargets {
                included_modules: Some(&mut im),
                included_interfaces: Some(&mut ii),
                prepended_modules: Some(&mut pm),
                extended_modules: None,
                extended_interfaces: None,
            },
        )?;
        a.included_modules = Some(im);
        a.included_interfaces = Some(ii);
        a.prepended_modules = Some(pm);
        let a = Arc::new(a);
        Ok(self.one_instance_cache.put(type_name, a))
    }

    pub fn one_singleton_ancestors(
        &self,
        type_name: &TypeName,
    ) -> Result<Arc<OneAncestors>, Box<RbsError>> {
        let type_name = self.env.normalize_module_name(type_name);
        if let Some(a) = self.one_singleton_cache.get(&type_name) {
            return Ok(a);
        }
        let entry = self.entry(&type_name, "one_singleton_ancestors")?;
        let mut a = OneAncestors::empty(&type_name);
        if entry.is_class {
            self.validate_super_class(&type_name, entry)?;
            if type_name != TypeName::root("BasicObject") {
                let super_name = self.super_name(entry)?;
                a.super_class = Some(Ancestor::Singleton {
                    name: super_name,
                    source: AncestorSource::Super,
                });
            } else {
                a.super_class = Some(Ancestor::Instance {
                    name: TypeName::root("Class"),
                    args: vec![],
                    source: AncestorSource::Super,
                });
            }
        } else {
            a.super_class = Some(Ancestor::Instance {
                name: TypeName::root("Module"),
                args: vec![],
                source: AncestorSource::Super,
            });
        }
        let (mut em, mut ei) = (vec![], vec![]);
        self.mixin_ancestors(
            entry,
            &type_name,
            MixinTargets {
                included_modules: None,
                included_interfaces: None,
                prepended_modules: None,
                extended_modules: Some(&mut em),
                extended_interfaces: Some(&mut ei),
            },
        )?;
        a.extended_modules = Some(em);
        a.extended_interfaces = Some(ei);
        let a = Arc::new(a);
        Ok(self.one_singleton_cache.put(type_name, a))
    }

    pub fn one_interface_ancestors(
        &self,
        type_name: &TypeName,
    ) -> Result<Arc<OneAncestors>, Box<RbsError>> {
        if let Some(a) = self.one_interface_cache.get(type_name) {
            return Ok(a);
        }
        let entry = self.env.interface_decls.get(type_name).ok_or_else(|| {
            runtime(format!(
                "Unknown name for one_interface_ancestors: {type_name}"
            ))
        })?;
        let mut a = OneAncestors::empty(type_name);
        a.params = Some(
            super::env::decl_type_params(&entry.decl)
                .iter()
                .map(|p| p.name.clone())
                .collect(),
        );
        let mut ii = vec![];
        self.mixin_ancestors0(
            &entry.decl,
            type_name,
            None,
            MixinTargets {
                included_modules: None,
                included_interfaces: Some(&mut ii),
                prepended_modules: None,
                extended_modules: None,
                extended_interfaces: None,
            },
        )?;
        a.included_interfaces = Some(ii);
        let a = Arc::new(a);
        Ok(self.one_interface_cache.put(type_name.clone(), a))
    }

    fn mixin_ancestors(
        &self,
        entry: &ClassEntry,
        type_name: &TypeName,
        mut targets: MixinTargets,
    ) -> Result<(), Box<RbsError>> {
        for d in &entry.decls {
            let align = entry.align_params(&d.decl)?;
            let t = MixinTargets {
                included_modules: targets.included_modules.as_deref_mut(),
                included_interfaces: targets.included_interfaces.as_deref_mut(),
                prepended_modules: targets.prepended_modules.as_deref_mut(),
                extended_modules: targets.extended_modules.as_deref_mut(),
                extended_interfaces: targets.extended_interfaces.as_deref_mut(),
            };
            self.mixin_ancestors0(&d.decl, type_name, align.as_ref(), t)?;
        }
        Ok(())
    }

    /// `MixinClassError.check!` and `NoMixinFoundError.check!`.
    fn check_mixin(
        &self,
        type_name: &TypeName,
        kind: MixinKind,
        name: &TypeName,
        location: Location,
        class_check: bool,
    ) -> Result<(), Box<RbsError>> {
        if class_check && self.env.class_decl(name) {
            return Err(RbsError::MixinClass {
                type_name: type_name.clone(),
                kind,
                member_name: name.clone(),
                location,
            }
            .into());
        }
        if !(self.env.module_name(name) || self.env.interface_name(name)) {
            return Err(RbsError::NoMixinFound {
                type_name: name.clone(),
                location,
            }
            .into());
        }
        Ok(())
    }

    fn mixin_ancestors0(
        &self,
        decl: &Arc<Decl>,
        type_name: &TypeName,
        align: Option<&Subst>,
        targets: MixinTargets,
    ) -> Result<(), Box<RbsError>> {
        let MixinTargets {
            mut included_modules,
            mut included_interfaces,
            mut prepended_modules,
            mut extended_modules,
            mut extended_interfaces,
        } = targets;
        for (index, member) in decl_members(decl).iter().enumerate() {
            let Member::Mixin {
                kind,
                name,
                args,
                loc,
                ..
            } = member
            else {
                continue;
            };
            let member_ref = MemberRef {
                decl: decl.clone(),
                index,
            };
            let aligned = || -> Vec<Type> {
                args.iter()
                    .map(|t| match align {
                        Some(s) => types::sub(t, s),
                        None => t.clone(),
                    })
                    .collect()
            };
            match kind {
                AstMixinKind::Include | AstMixinKind::Extend => {
                    let (modules, interfaces, mkind, module_args) =
                        if *kind == AstMixinKind::Include {
                            (
                                included_modules.as_deref_mut(),
                                included_interfaces.as_deref_mut(),
                                MixinKind::Include,
                                aligned(),
                            )
                        } else {
                            (
                                extended_modules.as_deref_mut(),
                                extended_interfaces.as_deref_mut(),
                                MixinKind::Extend,
                                args.clone(),
                            )
                        };
                    let source = if mkind == MixinKind::Include {
                        AncestorSource::Include(member_ref)
                    } else {
                        AncestorSource::Extend(member_ref)
                    };
                    if name.is_class() {
                        if let Some(list) = modules {
                            self.check_mixin(type_name, mkind, name, *loc, true)?;
                            let module_decl = self
                                .env
                                .normalized_module_entry(name)
                                .ok_or_else(|| runtime(format!("not a module: {name}")))?;
                            let module_args =
                                types::normalize_args(module_decl.type_params()?, &module_args);
                            list.push(Ancestor::Instance {
                                name: self.env.normalize_module_name(name),
                                args: module_args,
                                source,
                            });
                        }
                    } else if name.is_interface()
                        && let Some(list) = interfaces
                    {
                        self.check_mixin(type_name, mkind, name, *loc, false)?;
                        let interface_decl = self
                            .env
                            .interface_decls
                            .get(name)
                            .ok_or_else(|| runtime(format!("key not found: {name}")))?;
                        let module_args = types::normalize_args(
                            super::env::decl_type_params(&interface_decl.decl),
                            &module_args,
                        );
                        list.push(Ancestor::Instance {
                            name: name.clone(),
                            args: module_args,
                            source,
                        });
                    }
                }
                AstMixinKind::Prepend => {
                    if let Some(list) = prepended_modules.as_deref_mut() {
                        self.check_mixin(type_name, MixinKind::Prepend, name, *loc, true)?;
                        let module_decl = self
                            .env
                            .normalized_module_entry(name)
                            .ok_or_else(|| runtime(format!("not a module: {name}")))?;
                        let module_args =
                            types::normalize_args(module_decl.type_params()?, &aligned());
                        list.push(Ancestor::Instance {
                            name: module_decl.name.clone(),
                            args: module_args,
                            source: AncestorSource::Prepend(member_ref),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn enter(&self) -> Result<DepthGuard<'_>, Box<RbsError>> {
        let d = self.depth.get() + 1;
        if d > MAX_DEPTH {
            return Err(RbsError::StackOverflow.into());
        }
        self.depth.set(d);
        Ok(DepthGuard(&self.depth))
    }

    pub fn instance_ancestors(
        &self,
        type_name: &TypeName,
    ) -> Result<Arc<InstanceAncestors>, Box<RbsError>> {
        self.instance_ancestors_in(type_name, &mut Vec::new())
    }

    fn instance_ancestors_in(
        &self,
        type_name: &TypeName,
        building: &mut Vec<Ancestor>,
    ) -> Result<Arc<InstanceAncestors>, Box<RbsError>> {
        if let Some(a) = self.instance_cache.get(type_name) {
            return Ok(a);
        }
        let _guard = self.enter()?;
        let entry = self.entry(type_name, "instance_ancestors")?;
        let type_params = entry.type_params()?;
        let params: Vec<String> = type_params.iter().map(|p| p.name.clone()).collect();
        let self_ancestor = Ancestor::Instance {
            name: type_name.clone(),
            args: vars_of(type_params),
            source: AncestorSource::None,
        };
        let primary = entry.primary_decl();
        check_recursive(&self_ancestor, building, decl_loc(&primary.decl))?;
        building.push(self_ancestor.clone());

        let one = self.one_instance_ancestors(type_name)?;
        let mut ancestors: Vec<Ancestor> = Vec::new();
        if entry.is_class
            && let Some(Ancestor::Instance { name, args, .. }) = &one.super_class
        {
            let super_loc = decl_super(&primary.decl).map(|s| s.loc);
            let supers = self
                .instance_ancestors_in(name, building)?
                .apply(args, self.env, super_loc)?;
            let mut v: Vec<Ancestor> = supers
                .into_iter()
                .map(|a| fill_ancestor_source(a, name, &AncestorSource::Super))
                .collect();
            v.append(&mut ancestors);
            ancestors = v;
        }
        if let Some(self_types) = &one.self_types {
            for m in self_types {
                // Only to find a loop in the chain.
                match m {
                    Ancestor::Singleton { name, .. } => {
                        self.singleton_ancestors_in(name, building)?;
                    }
                    Ancestor::Instance { name, .. } if name.is_class() => {
                        self.instance_ancestors_in(name, building)?;
                    }
                    Ancestor::Instance { .. } => {}
                }
            }
        }
        for m in one.included_modules.iter().flatten() {
            self.unshift_mixin(&mut ancestors, m, building)?;
        }
        ancestors.insert(0, self_ancestor);
        for m in one.prepended_modules.iter().flatten() {
            self.unshift_mixin(&mut ancestors, m, building)?;
        }
        building.pop();
        let a = Arc::new(InstanceAncestors {
            type_name: type_name.clone(),
            params,
            ancestors,
        });
        Ok(self.instance_cache.put(type_name.clone(), a))
    }

    fn unshift_mixin(
        &self,
        ancestors: &mut Vec<Ancestor>,
        m: &Ancestor,
        building: &mut Vec<Ancestor>,
    ) -> Result<(), Box<RbsError>> {
        let Ancestor::Instance { name, args, source } = m else {
            return Err(runtime("a mixin is an instance ancestor"));
        };
        let mixed =
            self.instance_ancestors_in(name, building)?
                .apply(args, self.env, source.location())?;
        let mut v: Vec<Ancestor> = mixed
            .into_iter()
            .map(|a| fill_ancestor_source(a, name, source))
            .collect();
        v.append(ancestors);
        *ancestors = v;
        Ok(())
    }

    pub fn singleton_ancestors(
        &self,
        type_name: &TypeName,
    ) -> Result<Arc<SingletonAncestors>, Box<RbsError>> {
        self.singleton_ancestors_in(type_name, &mut Vec::new())
    }

    fn singleton_ancestors_in(
        &self,
        type_name: &TypeName,
        building: &mut Vec<Ancestor>,
    ) -> Result<Arc<SingletonAncestors>, Box<RbsError>> {
        if let Some(a) = self.singleton_cache.get(type_name) {
            return Ok(a);
        }
        let _guard = self.enter()?;
        let entry = self.entry(type_name, "singleton_ancestors")?;
        let self_ancestor = Ancestor::Singleton {
            name: type_name.clone(),
            source: AncestorSource::None,
        };
        check_recursive(
            &self_ancestor,
            building,
            decl_loc(&entry.primary_decl().decl),
        )?;
        building.push(self_ancestor.clone());

        let one = self.one_singleton_ancestors(type_name)?;
        let mut ancestors: Vec<Ancestor> = Vec::new();
        match &one.super_class {
            Some(Ancestor::Instance { name, args, .. }) => {
                let supers = self
                    .instance_ancestors_in(name, building)?
                    .apply(args, self.env, None)?;
                ancestors = supers
                    .into_iter()
                    .map(|a| fill_ancestor_source(a, name, &AncestorSource::Super))
                    .collect();
            }
            Some(Ancestor::Singleton { name, .. }) => {
                ancestors = self
                    .singleton_ancestors_in(name, building)?
                    .ancestors
                    .clone();
            }
            None => {}
        }
        for m in one.extended_modules.iter().flatten() {
            self.unshift_mixin(&mut ancestors, m, building)?;
        }
        ancestors.insert(0, self_ancestor);
        building.pop();
        let a = Arc::new(SingletonAncestors {
            type_name: type_name.clone(),
            ancestors,
        });
        Ok(self.singleton_cache.put(type_name.clone(), a))
    }

    pub fn interface_ancestors(
        &self,
        type_name: &TypeName,
    ) -> Result<Arc<InstanceAncestors>, Box<RbsError>> {
        self.interface_ancestors_in(type_name, &mut Vec::new())
    }

    fn interface_ancestors_in(
        &self,
        type_name: &TypeName,
        building: &mut Vec<Ancestor>,
    ) -> Result<Arc<InstanceAncestors>, Box<RbsError>> {
        if let Some(a) = self.interface_cache.get(type_name) {
            return Ok(a);
        }
        let _guard = self.enter()?;
        let entry =
            self.env.interface_decls.get(type_name).ok_or_else(|| {
                runtime(format!("Unknown name for interface_ancestors: {type_name}"))
            })?;
        let params: Vec<String> = super::env::decl_type_params(&entry.decl)
            .iter()
            .map(|p| p.name.clone())
            .collect();
        let self_ancestor = Ancestor::Instance {
            name: type_name.clone(),
            args: params.iter().map(|p| types::var(p)).collect(),
            source: AncestorSource::None,
        };
        check_recursive(&self_ancestor, building, decl_loc(&entry.decl))?;
        building.push(self_ancestor.clone());
        let one = self.one_interface_ancestors(type_name)?;
        let mut ancestors: Vec<Ancestor> = Vec::new();
        for a in one.included_interfaces.iter().flatten() {
            let Ancestor::Instance { name, args, source } = a else {
                continue;
            };
            let included = self.interface_ancestors_in(name, building)?.apply(
                args,
                self.env,
                source.location(),
            )?;
            let mut v: Vec<Ancestor> = included
                .into_iter()
                .map(|x| fill_ancestor_source(x, name, source))
                .collect();
            v.append(&mut ancestors);
            ancestors = v;
        }
        ancestors.insert(0, self_ancestor);
        building.pop();
        let a = Arc::new(InstanceAncestors {
            type_name: type_name.clone(),
            params,
            ancestors,
        });
        Ok(self.interface_cache.put(type_name.clone(), a))
    }
}

struct DepthGuard<'a>(&'a Cell<usize>);

impl Drop for DepthGuard<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}
