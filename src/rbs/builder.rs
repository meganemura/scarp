//! `RBS::DefinitionBuilder` of the rbs gem 4.3.0: the definition of a
//! class's instances (`build_instance`), of the class object
//! (`build_singleton`, with the typed `new` it derives from `initialize`),
//! and of an interface (`build_interface`), merged from the ancestors, plus
//! `expand_alias`. Every definition is cached, as the gem caches it.
//!
//! It reads an `Environment` through `AncestorBuilder` and `MethodBuilder`;
//! it writes nothing back.

use crate::hashed::HashSet;
use std::cell::Cell;
use std::sync::Arc;

use super::ancestors::{AncestorBuilder, OneAncestors};
use super::ast::*;
use super::definition::*;
use super::env::{Environment, decl_loc, decl_members, decl_super, decl_type_params};
use super::errors::{Location, MethodKind as ErrMethodKind, RbsError};
use super::methods::{MethodBuilder, MethodDef, Methods as BuiltMethods, Original};
use super::store::{Cache, DefinitionStore};
use super::subst::Subst;
use super::types::{self, Namespace};
use super::variance::{VarianceCalculator, VarianceResult};

/// One interface ancestor, its methods, and the member that mixed it in.
type InterfaceMethods = (Ancestor, Arc<BuiltMethods>, MemberRef);

fn runtime(m: impl Into<String>) -> Box<RbsError> {
    Box::new(RbsError::Runtime(m.into()))
}

/// The methods of a module's self types, which an alias in the module may
/// name. The gem substitutes every method of each self type up front;
/// only a looked-up method is substituted here, which gives the same method.
struct SelfTypeMethods {
    sources: Vec<(Arc<Definition>, Subst)>,
}

impl SelfTypeMethods {
    fn get(&self, name: &str) -> Option<Arc<Method>> {
        // A later self type's method replaces an earlier one's in the gem's hash.
        self.sources
            .iter()
            .rev()
            .find_map(|(d, s)| d.methods.get_by(name).map(|m| m.sub(s)))
    }
}

/// `special_accessibility`.
fn special_accessibility(is_instance: bool, name: &str) -> Option<Accessibility> {
    const PRIVATE: &[&str] = &[
        "initialize",
        "initialize_copy",
        "initialize_clone",
        "initialize_dup",
        "respond_to_missing?",
    ];
    (is_instance && PRIVATE.contains(&name)).then_some(Accessibility::Private)
}

fn member_visibility(m: &Member) -> Option<Accessibility> {
    let v = match m {
        Member::MethodDefinition { visibility, .. } | Member::Attribute { visibility, .. } => {
            *visibility
        }
        _ => Visibility::Unspecified,
    };
    match v {
        Visibility::Unspecified => None,
        Visibility::Public => Some(Accessibility::Public),
        Visibility::Private => Some(Accessibility::Private),
    }
}

fn member_annotations(m: &Member) -> Vec<Annotation> {
    match m {
        Member::MethodDefinition { annotations, .. }
        | Member::Attribute { annotations, .. }
        | Member::Alias { annotations, .. }
        | Member::Mixin { annotations, .. } => annotations.clone(),
        _ => vec![],
    }
}

/// The method type an attribute's reader or writer has.
fn attribute_method_type(method_name: &str, member: &Member, attr_type: &Type) -> MethodType {
    let (name, loc) = match member {
        Member::Attribute { name, loc, .. } => (name.clone(), *loc),
        _ => unreachable!("an attribute"),
    };
    let func = if method_name.ends_with('=') {
        let mut f = types::empty_function(attr_type.clone());
        if let Function::Typed { params, .. } = &mut f {
            params.required.push(Param {
                ty: attr_type.clone(),
                name: Some(name),
                loc: Loc::default(),
            });
        }
        f
    } else {
        types::empty_function(attr_type.clone())
    };
    MethodType {
        type_params: vec![],
        func,
        block: None,
        loc,
    }
}

/// The build of one definition: what it draws is its own, and what it read is added to the
/// definition it is built for when it ends.
struct Building<'a> {
    drew: &'a Cell<bool>,
    outer: bool,
}

impl<'a> Building<'a> {
    fn enter(drew: &'a Cell<bool>) -> Building<'a> {
        Building {
            outer: drew.replace(false),
            drew,
        }
    }

    fn drew(&self) -> bool {
        self.drew.get()
    }
}

impl Drop for Building<'_> {
    fn drop(&mut self) {
        self.drew.set(self.outer || self.drew.get());
    }
}

pub struct DefinitionBuilder<'e> {
    pub env: &'e Environment,
    ancestor_builder: AncestorBuilder<'e>,
    method_builder: MethodBuilder<'e>,
    instance_cache: Cache<'e, Definition>,
    singleton_cache: Cache<'e, Definition>,
    singleton0_cache: Cache<'e, Definition>,
    interface_cache: Cache<'e, Definition>,
    /// `Types::Variable.fresh`'s counter.
    fresh: Cell<usize>,
    /// Whether the definition being built drew a fresh name, or read a definition that did.
    /// Such a definition stays with this builder: the names it holds depend on the order
    /// this builder's work asked for definitions, as they do in the gem's one process.
    drew: Cell<bool>,
    /// The names `TypeNameResolver` lists from `env`, which every `RBS::Validator` lists anew;
    /// Steep builds a validator for each type comment.
    type_name_resolver: std::cell::OnceCell<std::rc::Rc<super::resolver::TypeNameResolver>>,
}

impl<'e> DefinitionBuilder<'e> {
    pub fn new(env: &'e Environment) -> DefinitionBuilder<'e> {
        DefinitionBuilder::shared(env, None)
    }

    /// A builder that reads and adds to `store`, which holds what is built of `env`. It
    /// numbers fresh names on its own, as a builder of its own does.
    pub fn shared(
        env: &'e Environment,
        store: Option<&'e DefinitionStore>,
    ) -> DefinitionBuilder<'e> {
        DefinitionBuilder {
            env,
            ancestor_builder: AncestorBuilder::shared(env, store.map(|s| &s.ancestors)),
            method_builder: MethodBuilder::shared(env, store.map(|s| &s.methods)),
            instance_cache: Cache::new(store.map(|s| &s.instance)),
            singleton_cache: Cache::new(store.map(|s| &s.singleton)),
            singleton0_cache: Cache::new(store.map(|s| &s.singleton0)),
            interface_cache: Cache::new(store.map(|s| &s.interface)),
            fresh: Cell::new(0),
            drew: Cell::new(false),
            type_name_resolver: std::cell::OnceCell::new(),
        }
    }

    /// `TypeNameResolver.new(env)`: the names are listed once, since `env` does not change
    /// while the builder borrows it, and each resolver gets a cache of its own.
    pub fn type_name_resolver(&self) -> super::resolver::TypeNameResolver {
        self.type_name_resolver
            .get_or_init(|| std::rc::Rc::new(super::resolver::TypeNameResolver::build(self.env)))
            .with_own_cache()
    }

    pub fn ancestor_builder(&self) -> &AncestorBuilder<'e> {
        &self.ancestor_builder
    }

    pub fn method_builder(&self) -> &MethodBuilder<'e> {
        &self.method_builder
    }

    /// A definition built before, marking the one being built when it holds fresh names.
    fn cached(&self, cache: &Cache<'e, Definition>, name: &TypeName) -> Option<Arc<Definition>> {
        let (d, drew) = cache.get_marked(name)?;
        if drew {
            self.drew.set(true);
        }
        Some(d)
    }

    /// `Types::Variable.fresh(name).name`.
    fn fresh_name(&self, v: &str) -> String {
        self.drew.set(true);
        let n = self.fresh.get() + 1;
        self.fresh.set(n);
        format!("{v}@{n}")
    }

    pub fn ensure_namespace(
        &self,
        ns: &Namespace,
        location: Location,
    ) -> Result<(), Box<RbsError>> {
        for n in ns.ascend() {
            if let Some(t) = n.to_type_name()
                && !self.env.type_name(&t)
            {
                return Err(RbsError::NoTypeFound {
                    type_name: t,
                    location: Some(location),
                }
                .into());
            }
        }
        Ok(())
    }

    // ---- interfaces -------------------------------------------------------

    fn define_interface(
        &self,
        definition: &mut Definition,
        type_name: &TypeName,
        subst: &Subst,
    ) -> Result<(), Box<RbsError>> {
        let included: Vec<Ancestor> = self
            .ancestor_builder
            .interface_ancestors(type_name)?
            .ancestors
            .iter()
            .filter(|a| !a.source().is_none_or(|s| s.is_none()))
            .cloned()
            .collect();
        let interface_methods = self.interface_methods(&included)?;
        let methods = self.method_builder.build_interface(type_name)?;
        self.import_methods(
            definition,
            type_name,
            &methods,
            &interface_methods,
            subst,
            None,
        )
    }

    pub fn build_interface(&self, type_name: &TypeName) -> Result<Arc<Definition>, Box<RbsError>> {
        if let Some(d) = self.cached(&self.interface_cache, type_name) {
            return Ok(d);
        }
        let built = Building::enter(&self.drew);
        let entry = self
            .env
            .interface_decls
            .get(type_name)
            .ok_or_else(|| runtime(format!("Unknown name for build_interface: {type_name}")))?;
        self.ensure_namespace(&type_name.namespace(), decl_loc(&entry.decl))?;
        let type_params = decl_type_params(&entry.decl).to_vec();
        let names: Vec<String> = type_params.iter().map(|p| p.name.clone()).collect();
        let type_args: Vec<Type> = names.iter().map(|n| types::var(n)).collect();
        let self_type = types::mk(TypeKind::Interface {
            name: type_name.clone(),
            args: type_args.clone(),
        });
        let subst = Subst::build(&names, &type_args);
        let ancestors = self.ancestor_builder.interface_ancestors(type_name)?;
        let mut definition = Definition {
            type_name: type_name.clone(),
            kind: DefinitionKind::Interface,
            self_type,
            ancestors: Ancestors::Instance(ancestors),
            type_params,
            methods: Default::default(),
            instance_variables: Default::default(),
            class_variables: Default::default(),
        };
        let methods = self.method_builder.build_interface(type_name)?;
        let one = self.ancestor_builder.one_interface_ancestors(type_name)?;
        self.validate_type_params(&definition, &decl_loc(&entry.decl), &one, &methods)?;
        self.define_interface(&mut definition, type_name, &subst)?;
        let d = Arc::new(definition);
        Ok(self
            .interface_cache
            .put_marked(type_name.clone(), d, built.drew()))
    }

    /// `tapp_subst`: a type's parameters given `args`, defaults filled in.
    fn tapp_subst(&self, name: &TypeName, args: &[Type]) -> Result<Subst, Box<RbsError>> {
        let params: &[TypeParam] = match name.kind() {
            types::NameKind::Interface => decl_type_params(
                &self
                    .env
                    .interface_decls
                    .get(name)
                    .ok_or_else(|| runtime(format!("Unknown interface name: {name}")))?
                    .decl,
            ),
            types::NameKind::Alias => decl_type_params(
                &self
                    .env
                    .type_alias_decls
                    .get(name)
                    .ok_or_else(|| runtime(format!("Unknown alias name: {name}")))?
                    .decl,
            ),
            types::NameKind::Class => self
                .env
                .class_decls
                .get(name)
                .ok_or_else(|| runtime(format!("Unknown module name: {name}")))?
                .type_params()?,
        };
        Ok(types::type_param_application(params, args).unwrap_or_default())
    }

    /// `class_subst`: `instance` and `class` in a method of a self type are the ones of the
    /// self type, not of the module that names it.
    fn class_subst(&self, name: &TypeName) -> Result<Subst, Box<RbsError>> {
        let entry = self
            .env
            .class_decls
            .get(name)
            .ok_or_else(|| runtime(format!("Unknown module name: {name}")))?;
        let any = types::mk(TypeKind::Any { todo: false });
        Ok(Subst {
            instance_type: Some(types::class_instance(
                name.clone(),
                vec![any; entry.type_params()?.len()],
            )),
            class_type: Some(types::mk(TypeKind::ClassSingleton {
                name: name.clone(),
                args: vec![],
            })),
            ..Subst::new()
        })
    }

    // ---- instances --------------------------------------------------------

    fn define_instance(
        &self,
        definition: &mut Definition,
        type_name: &TypeName,
        subst: &Subst,
        define_class_vars: bool,
    ) -> Result<(), Box<RbsError>> {
        let one = self.ancestor_builder.one_instance_ancestors(type_name)?;
        let methods = self.method_builder.build_instance(type_name)?;

        let mut self_type_methods = SelfTypeMethods { sources: vec![] };
        for st in one.self_types.iter().flatten() {
            let (defn, own) = match st {
                Ancestor::Singleton { name, .. } => {
                    (self.build_singleton(name)?, self.class_subst(name)?)
                }
                Ancestor::Instance { name, args, .. } => {
                    for a in args {
                        self.validate_type_presence(a)?;
                    }
                    let s = self.tapp_subst(name, args)?;
                    if name.is_interface() {
                        (self.build_interface(name)?, s)
                    } else {
                        (self.build_instance(name)?, s.plus(&self.class_subst(name)?))
                    }
                }
            };
            let s = subst.plus(&own);
            self_type_methods.sources.push((defn, s));
        }

        for m in one.included_modules.iter().flatten() {
            let Ancestor::Instance { name, args, .. } = m else {
                continue;
            };
            for a in args {
                self.validate_type_presence(a)?;
            }
            let s = subst.plus(&self.tapp_subst(name, args)?);
            self.define_instance(definition, name, &s, define_class_vars)?;
        }

        let mut all_interfaces: Vec<Ancestor> = Vec::new();
        for i in one.included_interfaces.iter().flatten() {
            all_interfaces.push(i.clone());
            let others = self.ancestor_builder.interface_ancestors(i.name())?;
            all_interfaces.extend(
                others
                    .ancestors
                    .iter()
                    .filter(|a| a.source().is_some_and(|s| !s.is_none()))
                    .cloned(),
            );
        }
        let interface_methods = self.interface_methods(&all_interfaces)?;
        self.import_methods(
            definition,
            type_name,
            &methods,
            &interface_methods,
            subst,
            Some(&self_type_methods),
        )?;

        for m in one.prepended_modules.iter().flatten() {
            let Ancestor::Instance { name, args, .. } = m else {
                continue;
            };
            for a in args {
                self.validate_type_presence(a)?;
            }
            let s = subst.plus(&self.tapp_subst(name, args)?);
            self.define_instance(definition, name, &s, define_class_vars)?;
        }

        let entry = self
            .env
            .class_decls
            .get(type_name)
            .ok_or_else(|| runtime(format!("Unknown name for build_instance: {type_name}")))?;
        for d in &entry.decls {
            let subst_ = match entry.align_params(&d.decl)? {
                Some(a) => subst.plus(&a),
                None => subst.clone(),
            };
            for (index, member) in decl_members(&d.decl).iter().enumerate() {
                let source = MemberRef {
                    decl: d.decl.clone(),
                    index,
                };
                match member {
                    Member::Attribute {
                        kind: MethodKind::Instance,
                        name,
                        ty,
                        ivar_name,
                        ..
                    } => {
                        let ivar = match ivar_name {
                            IvarName::Empty => None,
                            IvarName::Unspecified => Some(format!("@{name}")),
                            IvarName::Name(n) => Some(n.clone()),
                        };
                        if let Some(ivar) = ivar {
                            self.insert_variable(
                                type_name,
                                &mut definition.instance_variables,
                                ivar,
                                types::sub(ty, &subst_),
                                source,
                            )?;
                        }
                    }
                    Member::InstanceVariable { name, ty, .. } => {
                        self.insert_variable(
                            type_name,
                            &mut definition.instance_variables,
                            name.clone(),
                            types::sub(ty, &subst_),
                            source,
                        )?;
                    }
                    Member::ClassVariable { name, ty, .. } if define_class_vars => {
                        self.insert_variable(
                            type_name,
                            &mut definition.class_variables,
                            name.clone(),
                            ty.clone(),
                            source,
                        )?;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub fn build_instance(&self, type_name: &TypeName) -> Result<Arc<Definition>, Box<RbsError>> {
        let type_name = self.env.normalize_module_name(type_name);
        if let Some(d) = self.cached(&self.instance_cache, &type_name) {
            return Ok(d);
        }
        let built = Building::enter(&self.drew);
        let entry = self
            .env
            .class_decls
            .get(&type_name)
            .ok_or_else(|| runtime(format!("Unknown name for build_instance: {type_name}")))?;
        let primary_loc = decl_loc(&entry.primary_decl().decl);
        self.ensure_namespace(&type_name.namespace(), primary_loc)?;
        let ancestors = self.ancestor_builder.instance_ancestors(&type_name)?;
        let type_params = entry.type_params()?.to_vec();
        let args: Vec<Type> = type_params
            .iter()
            .map(|p| Type {
                kind: TypeKind::Variable(p.name.clone()),
                loc: p.loc,
            })
            .collect();
        let mut definition = Definition {
            type_name: type_name.clone(),
            kind: if entry.is_class {
                DefinitionKind::Class
            } else {
                DefinitionKind::Module
            },
            self_type: types::class_instance(type_name.clone(), args),
            ancestors: Ancestors::Instance(ancestors),
            type_params,
            methods: Default::default(),
            instance_variables: Default::default(),
            class_variables: Default::default(),
        };
        let one = self.ancestor_builder.one_instance_ancestors(&type_name)?;
        let methods = self.method_builder.build_instance(&type_name)?;
        self.validate_type_params(&definition, &primary_loc, &one, &methods)?;

        if entry.is_class {
            if let Some(Ancestor::Instance { name, args, .. }) = &one.super_class {
                let mut defn = self.build_instance(name)?;
                if !args.is_empty() {
                    for a in args {
                        self.validate_type_presence(a)?;
                    }
                    let s = self.tapp_subst(name, args)?;
                    defn = Arc::new(defn.sub(&s));
                }
                Arc::make_mut(&mut definition.methods).merge(&defn.methods);
                merge(&mut definition.instance_variables, &defn.instance_variables);
                merge(&mut definition.class_variables, &defn.class_variables);
            }
        } else {
            // The methods of a singleton self type come first, wherever it is written.
            let mut of_singletons = Vec::new();
            for st in one.self_types.iter().flatten() {
                if let Ancestor::Singleton { name, .. } = st {
                    let defn = self.build_singleton(name)?.sub(&self.class_subst(name)?);
                    Arc::make_mut(&mut definition.methods).merge(&defn.methods);
                    of_singletons.push(defn);
                }
            }
            let mut of_singletons = of_singletons.into_iter();
            for st in one.self_types.iter().flatten() {
                let (name, args, source) = match st {
                    Ancestor::Instance { name, args, source } => (name, args, source),
                    Ancestor::Singleton { .. } => {
                        if let Some(defn) = of_singletons.next() {
                            merge(&mut definition.instance_variables, &defn.instance_variables);
                        }
                        continue;
                    }
                };
                for a in args {
                    self.validate_type_presence(a)?;
                }
                let s = self.tapp_subst(name, args)?;
                if name.is_interface() {
                    self.define_interface(&mut definition, name, &s)?;
                } else if source.is_none() {
                    // `Object`, where the module names no self type.
                    self.define_instance(&mut definition, name, &s, true)?;
                } else {
                    let s = s.plus(&self.class_subst(name)?);
                    self.define_instance(&mut definition, name, &s, true)?;
                }
            }
        }
        self.define_instance(&mut definition, &type_name, &Subst::new(), true)?;
        let d = Arc::new(definition);
        Ok(self.instance_cache.put_marked(type_name, d, built.drew()))
    }

    // ---- singletons -------------------------------------------------------

    /// `build_singleton0`: the class object without the typed `new`.
    fn build_singleton0(&self, type_name: &TypeName) -> Result<Arc<Definition>, Box<RbsError>> {
        if let Some(d) = self.cached(&self.singleton0_cache, type_name) {
            return Ok(d);
        }
        let built = Building::enter(&self.drew);
        let entry =
            self.env.class_decls.get(type_name).ok_or_else(|| {
                runtime(format!("Unknown name for build_singleton0: {type_name}"))
            })?;
        self.ensure_namespace(&type_name.namespace(), decl_loc(&entry.primary_decl().decl))?;
        let ancestors = self.ancestor_builder.singleton_ancestors(type_name)?;
        let mut definition = Definition {
            type_name: type_name.clone(),
            kind: if entry.is_class {
                DefinitionKind::Class
            } else {
                DefinitionKind::Module
            },
            self_type: types::mk(TypeKind::ClassSingleton {
                name: type_name.clone(),
                args: vec![],
            }),
            ancestors: Ancestors::Singleton(ancestors),
            type_params: entry.type_params()?.to_vec(),
            methods: Default::default(),
            instance_variables: Default::default(),
            class_variables: Default::default(),
        };
        let one = self.ancestor_builder.one_singleton_ancestors(type_name)?;
        let methods = self.method_builder.build_singleton(type_name)?;

        if let Some(sup) = &one.super_class {
            let defn = match sup {
                Ancestor::Instance { name, .. } => self.build_instance(name)?,
                Ancestor::Singleton { name, .. } => self.build_singleton0(name)?,
            };
            Arc::make_mut(&mut definition.methods).merge(&defn.methods);
            merge(&mut definition.instance_variables, &defn.instance_variables);
        }

        for m in one.extended_modules.iter().flatten() {
            let Ancestor::Instance { name, args, .. } = m else {
                continue;
            };
            for a in args {
                self.validate_type_presence(a)?;
            }
            let s = self.tapp_subst(name, args)?;
            self.define_instance(&mut definition, name, &s, false)?;
        }

        let mut all_interfaces: Vec<Ancestor> = Vec::new();
        for i in one.extended_interfaces.iter().flatten() {
            all_interfaces.push(i.clone());
            let others = self.ancestor_builder.interface_ancestors(i.name())?;
            all_interfaces.extend(
                others
                    .ancestors
                    .iter()
                    .filter(|a| a.source().is_some_and(|s| !s.is_none()))
                    .cloned(),
            );
        }
        let interface_methods = self.interface_methods(&all_interfaces)?;
        self.import_methods(
            &mut definition,
            type_name,
            &methods,
            &interface_methods,
            &Subst::new(),
            None,
        )?;

        for d in &entry.decls {
            for (index, member) in decl_members(&d.decl).iter().enumerate() {
                let source = MemberRef {
                    decl: d.decl.clone(),
                    index,
                };
                match member {
                    Member::Attribute {
                        kind: MethodKind::Singleton,
                        name,
                        ty,
                        ivar_name,
                        ..
                    } => {
                        let ivar = match ivar_name {
                            IvarName::Empty => None,
                            IvarName::Unspecified => Some(format!("@{name}")),
                            IvarName::Name(n) => Some(n.clone()),
                        };
                        if let Some(ivar) = ivar {
                            self.insert_variable(
                                type_name,
                                &mut definition.instance_variables,
                                ivar,
                                Type::clone(ty),
                                source,
                            )?;
                        }
                    }
                    Member::ClassInstanceVariable { name, ty, .. } => {
                        self.insert_variable(
                            type_name,
                            &mut definition.instance_variables,
                            name.clone(),
                            ty.clone(),
                            source,
                        )?;
                    }
                    _ => {}
                }
            }
        }

        let instance = self.build_instance(type_name)?;
        definition.class_variables = instance.class_variables.clone();
        let d = Arc::new(definition);
        Ok(self
            .singleton0_cache
            .put_marked(type_name.clone(), d, built.drew()))
    }

    pub fn build_singleton(&self, type_name: &TypeName) -> Result<Arc<Definition>, Box<RbsError>> {
        let type_name = self.env.normalize_module_name(type_name);
        if let Some(d) = self.cached(&self.singleton_cache, &type_name) {
            return Ok(d);
        }
        let built = Building::enter(&self.drew);
        let entry = self
            .env
            .class_decls
            .get(&type_name)
            .ok_or_else(|| runtime(format!("Unknown name for build_singleton: {type_name}")))?;
        self.ensure_namespace(&type_name.namespace(), decl_loc(&entry.primary_decl().decl))?;
        let ancestors = self.ancestor_builder.singleton_ancestors(&type_name)?;
        let definition0 = self.build_singleton0(&type_name)?;
        let mut definition = Definition {
            ancestors: Ancestors::Singleton(ancestors),
            ..(*definition0).clone()
        };

        if entry.is_class {
            let new_method = definition
                .methods
                .get_by("new")
                .cloned()
                .ok_or_else(|| runtime("undefined method `defs' for nil"))?;
            let class_name = TypeName::root("Class");
            // `def self.new` in `::Class`, as the core signatures of 4.4 have it, is the
            // `new` of `::Class` itself and stays.
            let singleton_member = |d: &TypeDef| match d.member.member() {
                Member::MethodDefinition { kind, .. } | Member::Attribute { kind, .. } => {
                    super::gem_version::is_4_4() && *kind != MethodKind::Instance
                }
                _ => false,
            };
            if new_method
                .defs
                .iter()
                .all(|d| d.defined_in == class_name && !singleton_member(d))
            {
                // `new` is still `Class#new`, untyped: derive a typed one
                // from `initialize`.
                let mut alias_methods: Vec<Arc<str>> = Vec::new();
                for (name, method) in definition.methods.iter() {
                    let mut m = Some(method.clone());
                    while let Some(x) = m {
                        if x.alias_of.as_ref().is_some_and(|a| a.same(&new_method)) {
                            alias_methods.push(name.clone());
                            break;
                        }
                        m = x.alias_of.clone();
                    }
                }
                let instance = self.build_instance(&type_name)?;
                if let Some(initialize) = instance.methods.get_by("initialize") {
                    let class_params = entry.type_params()?.to_vec();
                    let instance_type = types::class_instance(
                        type_name.clone(),
                        class_params
                            .iter()
                            .map(|p| Type {
                                kind: TypeKind::Variable(p.name.clone()),
                                loc: p.loc,
                            })
                            .collect(),
                    );
                    let defs = initialize
                        .defs
                        .iter()
                        .map(|init| {
                            Arc::new(TypeDef {
                                ty: Arc::new(self.typed_new_type(
                                    &init.ty,
                                    &class_params,
                                    &instance_type,
                                )),
                                member: init.member.clone(),
                                defined_in: init.defined_in.clone(),
                                implemented_in: init.implemented_in.clone(),
                                member_annotations: vec![],
                                overload_annotations: init.overload_annotations.clone(),
                            })
                        })
                        .collect();
                    let typed_new = Arc::new(Method {
                        super_method: Some(new_method.clone()),
                        defs,
                        accessibility: Accessibility::Public,
                        annotations: vec![],
                        alias_of: None,
                        alias_member: None,
                    });
                    // On a table of its own: the class object without the typed `new` keeps
                    // its table.
                    let mut methods = MethodTable::on(definition.methods.clone());
                    methods.insert(Arc::from("new"), typed_new.clone());
                    for alias_name in alias_methods {
                        let m = methods.get(&alias_name).unwrap().clone();
                        methods.insert(
                            alias_name,
                            Arc::new(Method {
                                alias_of: Some(typed_new.clone()),
                                defs: typed_new.defs.clone(),
                                ..(*m).clone()
                            }),
                        );
                    }
                    definition.methods = Arc::new(methods);
                }
            }
        }
        let d = Arc::new(definition);
        Ok(self.singleton_cache.put_marked(type_name, d, built.drew()))
    }

    /// One overload of the typed `new`: `initialize`'s type with the class
    /// parameters in front and the instance type as the return type.
    fn typed_new_type(
        &self,
        init: &MethodType,
        class_params: &[TypeParam],
        instance_type: &Type,
    ) -> MethodType {
        let class_vars: HashSet<&str> = class_params.iter().map(|p| p.name.as_str()).collect();
        let clash = init
            .type_params
            .iter()
            .any(|p| class_vars.contains(p.name.as_str()));
        let mut mt = if clash {
            let new_names: Vec<String> = init
                .type_params
                .iter()
                .map(|p| {
                    if class_vars.contains(p.name.as_str()) {
                        self.fresh_name(&p.name)
                    } else {
                        p.name.clone()
                    }
                })
                .collect();
            let old: Vec<String> = init.type_params.iter().map(|p| p.name.clone()).collect();
            let s = Subst::build(
                &old,
                &new_names.iter().map(|n| types::var(n)).collect::<Vec<_>>(),
            );
            let mut params = class_params.to_vec();
            params.extend(types::rename_type_params(&init.type_params, &new_names));
            let bare = MethodType {
                type_params: vec![],
                ..init.clone()
            };
            MethodType {
                type_params: params,
                ..types::method_type_sub(&bare, &s)
            }
        } else {
            let mut params = class_params.to_vec();
            params.extend(init.type_params.iter().cloned());
            MethodType {
                type_params: params,
                ..init.clone()
            }
        };
        mt = types::method_type_map_type(&mt, &mut |t| match t.kind {
            TypeKind::SelfType => instance_type.clone(),
            _ => t.clone(),
        });
        mt.func = types::with_return_type(&mt.func, instance_type.clone());
        mt
    }

    // ---- methods ----------------------------------------------------------

    /// `interface_methods`: each interface ancestor's methods, keyed by the
    /// ancestor as the gem's hash keys them, so a repeated one replaces.
    fn interface_methods(
        &self,
        ancestors: &[Ancestor],
    ) -> Result<Vec<InterfaceMethods>, Box<RbsError>> {
        let mut out: Vec<InterfaceMethods> = Vec::new();
        for a in ancestors {
            let member = match a.source() {
                Some(AncestorSource::Include(m)) | Some(AncestorSource::Extend(m)) => m.clone(),
                _ => return Err(runtime("Interface mixin must be include/extend")),
            };
            let methods = self.method_builder.build_interface(a.name())?;
            match out.iter_mut().find(|(k, _, _)| k.same(a)) {
                Some(slot) => {
                    slot.1 = methods;
                    slot.2 = member;
                }
                None => out.push((a.clone(), methods, member)),
            }
        }
        Ok(out)
    }

    fn import_methods(
        &self,
        definition: &mut Definition,
        module_name: &TypeName,
        module_methods: &BuiltMethods,
        interfaces_methods: &[(Ancestor, Arc<BuiltMethods>, MemberRef)],
        subst: &Subst,
        self_type_methods: Option<&SelfTypeMethods>,
    ) -> Result<(), Box<RbsError>> {
        let mut new_methods: Methods = Default::default();
        let mut duplicates: HashSet<String> = HashSet::default();
        for (interface, methods, member) in interfaces_methods {
            let Ancestor::Instance { name, args, .. } = interface else {
                continue;
            };
            let subst_ = if !args.is_empty() {
                for a in args {
                    self.validate_type_presence(a)?;
                }
                let params = decl_type_params(
                    &self
                        .env
                        .interface_decls
                        .get(name)
                        .ok_or_else(|| runtime(format!("key not found: {name}")))?
                        .decl,
                );
                match types::type_param_application(params, args) {
                    Some(s) => subst.plus(&s),
                    None => subst.clone(),
                }
            } else {
                subst.clone()
            };
            for method in methods.each() {
                let method = method?;
                if duplicates.contains(&method.name) {
                    return Err(RbsError::DuplicatedInterfaceMethodDefinition {
                        self_type: definition.self_type.clone(),
                        method_name: method.name.clone(),
                        location: member.location(),
                    }
                    .into());
                }
                duplicates.insert(method.name.clone());
                self.define_method(
                    &mut new_methods,
                    definition,
                    method,
                    &subst_,
                    None,
                    name,
                    Some(module_name),
                )?;
            }
        }
        for method in module_methods.each() {
            let method = method?;
            let implemented_in = (!module_name.is_interface()).then_some(module_name);
            self.define_method(
                &mut new_methods,
                definition,
                method,
                subst,
                self_type_methods,
                module_name,
                implemented_in,
            )?;
        }
        let methods = Arc::make_mut(&mut definition.methods);
        for (k, v) in new_methods.iter() {
            methods.insert(k.clone(), v.clone());
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn define_method(
        &self,
        methods: &mut Methods,
        definition: &Definition,
        method: &MethodDef,
        subst: &Subst,
        self_type_methods: Option<&SelfTypeMethods>,
        defined_in: &TypeName,
        implemented_in: Option<&TypeName>,
    ) -> Result<(), Box<RbsError>> {
        let key: Arc<str> = Arc::from(method.name.as_str());
        let existing = methods
            .get(&key)
            .or_else(|| definition.methods.get(&key))
            .cloned();
        let sub_mt = |mt: &Arc<MethodType>| {
            if subst.is_empty() {
                mt.clone()
            } else {
                Arc::new(types::method_type_sub(mt, subst))
            }
        };
        let mut md = match method.original() {
            Some(Original::Alias { member }) => {
                let Member::Alias {
                    new_name,
                    old_name,
                    kind,
                    annotations,
                    ..
                } = member.member()
                else {
                    unreachable!()
                };
                let original = methods
                    .get_by(old_name.as_str())
                    .or_else(|| definition.methods.get_by(old_name.as_str()))
                    .cloned()
                    .or_else(|| self_type_methods.and_then(|s| s.get(old_name)));
                let Some(original) = original else {
                    return Err(RbsError::UnknownMethodAlias {
                        type_name: definition.type_name.clone(),
                        original_name: old_name.clone(),
                        aliased_name: new_name.clone(),
                        location: member.location(),
                    }
                    .into());
                };
                let accessibility = special_accessibility(*kind == MethodKind::Instance, new_name)
                    .unwrap_or(original.accessibility);
                Method {
                    super_method: existing.clone(),
                    defs: original
                        .defs
                        .iter()
                        .map(|d| {
                            Arc::new(TypeDef {
                                defined_in: defined_in.clone(),
                                implemented_in: implemented_in.cloned(),
                                ..(**d).clone()
                            })
                        })
                        .collect(),
                    accessibility,
                    annotations: annotations.clone(),
                    alias_of: Some(original),
                    alias_member: Some(member.clone()),
                }
            }
            Some(Original::Method { member, overloads }) => {
                if let Some(dup) = methods.get(&key) {
                    let mut members = vec![member.location()];
                    members.extend(dup.members().iter().map(|m| m.location()));
                    return Err(RbsError::DuplicatedMethodDefinition {
                        self_type: definition.self_type.clone(),
                        method_name: key.to_string(),
                        members,
                    }
                    .into());
                }
                let defs = overloads
                    .iter()
                    .map(|o| {
                        Arc::new(TypeDef {
                            ty: sub_mt(&o.method_type),
                            member: member.clone(),
                            defined_in: defined_in.clone(),
                            implemented_in: implemented_in.cloned(),
                            member_annotations: vec![],
                            overload_annotations: o.annotations.clone(),
                        })
                    })
                    .collect();
                let m = member.member();
                let is_instance = matches!(
                    m,
                    Member::MethodDefinition {
                        kind: MethodKind::Instance | MethodKind::SingletonInstance,
                        ..
                    }
                );
                let accessibility = match member_visibility(m)
                    .or_else(|| special_accessibility(is_instance, &key))
                {
                    Some(a) => a,
                    None => method.accessibility()?,
                };
                Method {
                    super_method: if implemented_in.is_some() {
                        existing.clone()
                    } else {
                        None
                    },
                    defs,
                    accessibility,
                    annotations: member_annotations(m),
                    alias_of: None,
                    alias_member: None,
                }
            }
            Some(Original::Attribute { member, ty }) => {
                if let Some(dup) = methods.get(&key) {
                    let mut members: Vec<Location> =
                        dup.members().iter().map(|m| m.location()).collect();
                    members.push(member.location());
                    return Err(RbsError::DuplicatedMethodDefinition {
                        self_type: definition.self_type.clone(),
                        method_name: key.to_string(),
                        members,
                    }
                    .into());
                }
                let m = member.member();
                let attr_type = types::sub(ty, subst);
                let method_type = attribute_method_type(&key, m, &attr_type);
                let is_instance = matches!(
                    m,
                    Member::Attribute {
                        kind: MethodKind::Instance,
                        ..
                    }
                );
                let accessibility = match member_visibility(m)
                    .or_else(|| special_accessibility(is_instance, &key))
                {
                    Some(a) => a,
                    None => method.accessibility()?,
                };
                Method {
                    super_method: if implemented_in.is_some() {
                        existing.clone()
                    } else {
                        None
                    },
                    defs: vec![Arc::new(TypeDef {
                        ty: Arc::new(method_type),
                        member: member.clone(),
                        defined_in: defined_in.clone(),
                        implemented_in: implemented_in.cloned(),
                        member_annotations: vec![],
                        overload_annotations: vec![],
                    })],
                    accessibility,
                    annotations: member_annotations(m),
                    alias_of: None,
                    alias_member: None,
                }
            }
            None => {
                // Only overloading definitions.
                let super_method = if let Some(m) = methods.get(&key) {
                    m.super_method.clone()
                } else if definition.methods.contains_key(&key) {
                    existing.clone()
                } else {
                    return Err(RbsError::InvalidOverloadMethod {
                        type_name: definition.type_name.clone(),
                        method_name: key.to_string(),
                        kind: match definition.self_type.kind {
                            TypeKind::ClassSingleton { .. } => ErrMethodKind::Singleton,
                            _ => ErrMethodKind::Instance,
                        },
                        members: method.overloads.iter().map(|(m, _)| m.location()).collect(),
                    }
                    .into());
                };
                let existing = existing.expect("found above");
                Method {
                    super_method,
                    defs: existing
                        .defs
                        .iter()
                        .map(|d| {
                            Arc::new(TypeDef {
                                implemented_in: implemented_in.cloned(),
                                ..(**d).clone()
                            })
                        })
                        .collect(),
                    accessibility: existing.accessibility,
                    annotations: existing.annotations.clone(),
                    alias_of: existing.alias_of.clone(),
                    alias_member: None,
                }
            }
        };

        for (member, overloads) in &method.overloads {
            let mut front: Vec<Arc<TypeDef>> = overloads
                .iter()
                .map(|o| {
                    Arc::new(TypeDef {
                        ty: sub_mt(&o.method_type),
                        member: member.clone(),
                        defined_in: defined_in.clone(),
                        implemented_in: implemented_in.cloned(),
                        member_annotations: vec![],
                        overload_annotations: o.annotations.clone(),
                    })
                })
                .collect();
            front.append(&mut md.defs);
            md.defs = front;
            md.annotations.extend(member_annotations(member.member()));
        }
        for d in md.defs.iter_mut() {
            Arc::make_mut(d).member_annotations = md.annotations.clone();
        }
        methods.insert(key, Arc::new(md));
        Ok(())
    }

    // ---- validation -------------------------------------------------------

    /// `source_location`.
    fn source_location(
        source: &AncestorSource,
        decl: &Decl,
        decl_location: &Location,
    ) -> Option<Location> {
        match source {
            AncestorSource::None => Some(*decl_location),
            AncestorSource::Super => decl_super(decl).map(|s| s.loc),
            other => other.location(),
        }
    }

    fn validate_params_with<'p>(
        params: &'p [TypeParam],
        result: &VarianceResult,
    ) -> Option<&'p TypeParam> {
        params
            .iter()
            .find(|p| !p.unchecked && !result.compatible(&p.name, p.variance))
    }

    /// `validate_type_params`: the declared variance of each parameter
    /// holds in every ancestor and every method type.
    fn validate_type_params(
        &self,
        definition: &Definition,
        decl_location: &Location,
        ancestors: &OneAncestors,
        methods: &BuiltMethods,
    ) -> Result<(), Box<RbsError>> {
        let type_params = &definition.type_params;
        // Nothing can break the variance of no parameter, and no type is looked up for it.
        if type_params.is_empty() {
            return Ok(());
        }
        let calculator = VarianceCalculator { env: self.env };
        let names: Vec<String> = type_params.iter().map(|p| p.name.clone()).collect();
        let decl: Arc<Decl> = match definition.kind {
            DefinitionKind::Interface => self
                .env
                .interface_decls
                .get(&definition.type_name)
                .map(|e| e.decl.clone())
                .ok_or_else(|| runtime("interface"))?,
            _ => self
                .env
                .class_decls
                .get(&definition.type_name)
                .map(|e| e.primary_decl().decl.clone())
                .ok_or_else(|| runtime("class"))?,
        };
        for a in ancestors.each_ancestor() {
            if let Ancestor::Instance { name, args, source } = a {
                let result = calculator.in_inherit(name, args, &names)?;
                if let Some(p) = Self::validate_params_with(type_params, &result) {
                    return Err(RbsError::InvalidVarianceAnnotation {
                        type_name: definition.type_name.clone(),
                        param: Box::new(p.clone()),
                        location: Self::source_location(source, &decl, decl_location),
                    }
                    .into());
                }
            }
        }
        for defn in methods.each() {
            let defn = defn?;
            if defn.name == "initialize" {
                continue;
            }
            let method_types: Vec<MethodType> = match defn.original() {
                Some(Original::Method { overloads, .. }) => overloads
                    .iter()
                    .map(|o| MethodType::clone(&o.method_type))
                    .collect(),
                Some(Original::Attribute { member, ty }) => {
                    vec![attribute_method_type(&defn.name, member.member(), ty)]
                }
                _ => vec![],
            };
            for mt in &method_types {
                let mut merged: Vec<TypeParam> = type_params
                    .iter()
                    .filter(|p| !mt.type_params.iter().any(|q| q.name == p.name))
                    .cloned()
                    .collect();
                merged.extend(mt.type_params.iter().cloned());
                let result = calculator.in_method_type(mt, &names)?;
                if let Some(p) = Self::validate_params_with(&merged, &result) {
                    return Err(RbsError::InvalidVarianceAnnotation {
                        type_name: definition.type_name.clone(),
                        param: Box::new(p.clone()),
                        location: Some(mt.loc),
                    }
                    .into());
                }
            }
        }
        Ok(())
    }

    fn insert_variable(
        &self,
        type_name: &TypeName,
        variables: &mut Variables,
        name: String,
        ty: Type,
        source: MemberRef,
    ) -> Result<(), Box<RbsError>> {
        let v = Arc::new(Variable {
            parent_variable: variables.get(&name).cloned(),
            ty,
            declared_in: type_name.clone(),
            source,
        });
        variables.insert(name, v.clone());
        Self::validate_variable(&v)
    }

    /// `validate_variable`: one class may not declare a variable twice,
    /// attributes aside.
    fn validate_variable(var: &Arc<Variable>) -> Result<(), Box<RbsError>> {
        if var.parent_variable.is_none() {
            return Ok(());
        }
        let mut vars: Vec<&Variable> = Vec::new();
        let mut tmp: Option<&Arc<Variable>> = Some(var);
        while let Some(v) = tmp {
            // A module included twice brings the same declaration again, which 4.4 no longer
            // takes for a duplicate.
            let again = super::gem_version::is_4_4()
                && vars.iter().any(|w| {
                    Arc::ptr_eq(&w.source.decl, &v.source.decl) && w.source.index == v.source.index
                });
            if !again && !matches!(v.source.member(), Member::Attribute { .. }) {
                vars.push(v);
            }
            tmp = v.parent_variable.as_ref();
        }
        if vars.len() != 2 {
            return Ok(());
        }
        let (l, r) = (vars[0], vars[1]);
        match (l.source.member(), r.source.member()) {
            (Member::InstanceVariable { name, loc, .. }, Member::InstanceVariable { .. })
                if l.declared_in == r.declared_in =>
            {
                Err(RbsError::InstanceVariableDuplication {
                    type_name: l.declared_in.clone(),
                    variable_name: name.clone(),
                    location: *loc,
                }
                .into())
            }
            (
                Member::ClassInstanceVariable { name, loc, .. },
                Member::ClassInstanceVariable { .. },
            ) if l.declared_in == r.declared_in => {
                Err(RbsError::ClassInstanceVariableDuplication {
                    type_name: l.declared_in.clone(),
                    variable_name: name.clone(),
                    location: *loc,
                }
                .into())
            }
            _ => Ok(()),
        }
    }

    /// `validate_type_presence`: every type name inside is declared.
    pub fn validate_type_presence(&self, t: &Type) -> Result<(), Box<RbsError>> {
        match &t.kind {
            TypeKind::ClassInstance { name, .. }
            | TypeKind::ClassSingleton { name, .. }
            | TypeKind::Interface { name, .. }
            | TypeKind::Alias { name, .. } => {
                let absolute = if name.absolute {
                    name.clone()
                } else {
                    name.absolute()
                };
                if !self.env.type_name(&self.env.normalize_type_name(&absolute)) {
                    return Err(RbsError::NoTypeFound {
                        type_name: name.clone(),
                        location: types::type_location(t),
                    }
                    .into());
                }
            }
            _ => {}
        }
        for c in types::each_type(t) {
            self.validate_type_presence(c)?;
        }
        Ok(())
    }

    // ---- aliases ----------------------------------------------------------

    /// `expand_alias`: the type a type alias stands for.
    pub fn expand_alias(&self, type_name: &TypeName) -> Result<Type, Box<RbsError>> {
        self.expand_alias2(type_name, &[])
    }

    /// `expand_alias1`: with `untyped` for every parameter.
    pub fn expand_alias1(&self, type_name: &TypeName) -> Result<Type, Box<RbsError>> {
        let name = self.env.normalize_type_name(type_name);
        let entry = self
            .env
            .type_alias_decls
            .get(&name)
            .ok_or_else(|| runtime(format!("Unknown alias name: {name}")))?;
        let args: Vec<Type> = decl_type_params(&entry.decl)
            .iter()
            .map(|_| types::untyped())
            .collect();
        self.expand_alias2(&name, &args)
    }

    pub fn expand_alias2(
        &self,
        type_name: &TypeName,
        args: &[Type],
    ) -> Result<Type, Box<RbsError>> {
        let name = self.env.normalize_type_name(type_name);
        let entry = self
            .env
            .type_alias_decls
            .get(&name)
            .ok_or_else(|| runtime(format!("Unknown alias name: {name}")))?;
        self.ensure_namespace(&name.namespace(), decl_loc(&entry.decl))?;
        let params: Vec<String> = decl_type_params(&entry.decl)
            .iter()
            .map(|p| p.name.clone())
            .collect();
        if params.len() != args.len() {
            return Err(runtime(format!("Invalid type application: type = {name}")));
        }
        let Decl::TypeAlias { ty, .. } = entry.decl.as_ref() else {
            unreachable!()
        };
        if params.is_empty() {
            Ok(ty.clone())
        } else {
            Ok(types::sub(ty, &Subst::build(&params, args)))
        }
    }
}

/// `Hash#merge!`: a key already there keeps its place and takes the new value.
fn merge<K: Clone + std::hash::Hash + Eq, V: Clone>(
    into: &mut super::env::OrderedMap<K, V>,
    from: &super::env::OrderedMap<K, V>,
) {
    for (k, v) in from.iter() {
        into.insert(k.clone(), v.clone());
    }
}
