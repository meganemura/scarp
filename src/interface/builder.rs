//! `Steep::Interface::Builder` of Steep 2.2.0: the shape of every Steep
//! type, the methods it answers with their overloads, built from the RBS
//! definitions and rewritten as Steep rewrites them (the logic return types
//! of `is_a?`, `nil?`, `!`, `===`, `==`, `<`, `<=`, the class `Kernel#class`
//! returns, and `implicitly-returns-nil`), with the special shapes of
//! tuples, records, procs, booleans, literals, and unions. Shapes are cached
//! per class and per union type, as Steep caches them.
//!
//! The boundary: it reads definitions through an `EnvHierarchy` and builds
//! shapes; it never checks a program. Where Steep raises (an unknown name, a
//! definition the rbs gem cannot build, a `self` type without a config),
//! there is no shape, and the caller sees `None`.

use crate::hashed::{HashMap, HashSet};
use std::cell::RefCell;
use std::rc::Rc;

use super::hierarchy::EnvHierarchy;
use crate::rbs::ast::{Member, MethodKind, TypeName};
use crate::rbs::definition::{Definition, TypeDef};
use crate::types::builtin::{self, Builtin};
use crate::types::factory::name_kind;
use crate::types::function::{Function, Params};
use crate::types::shape::{
    BuilderConfig, Entry, MethodOverload, MethodSource, Methods, Shape, same_defs,
};
use crate::types::subtyping::Check;
use crate::types::subtyping::cache::Cache;
use crate::types::{Block, FreeVar, Lit, Logic, MethodType, NameKind, Substitution, Ty, TypeParam};
use crate::types::{Factory, Hierarchy};

/// The caches of one builder. Every lookup copies its answer out, because
/// building one shape can ask for another (a union's overloads run the
/// subtyping check, which builds shapes).
pub struct Builder {
    implicitly_returns_nil: bool,
    object_shape_cache: RefCell<HashMap<TypeName, Option<Shape>>>,
    singleton_shape_cache: RefCell<HashMap<TypeName, Option<Shape>>>,
    union_shape_cache: RefCell<HashMap<Ty, Option<Shape>>>,
    /// The shapes no configuration changes (`closed_shape_cache`). Their joined entries are
    /// joined once, so the cache also decides how the fresh variables are numbered.
    closed_shape_cache: RefCell<HashMap<Ty, Shape>>,
    /// The answers of `TypeConstruction#calculate_interface`, by type, config, and privacy.
    /// Steep builds a new substituted shape on every call; building one draws no fresh
    /// variable and the lazy entries it reads are shared, so the shape built the first time
    /// answers every later call the same, and keeping it saves rebuilding it and resolving
    /// its entries again.
    interface_cache: RefCell<HashMap<(Ty, BuilderConfig, bool), Shape>>,
    /// The cache of `subtyping`, the check Steep memoizes on the builder for joining
    /// overloads, so a relation settled once is not checked again (and draws no fresh
    /// variables again).
    subtyping_cache: RefCell<Cache>,
}

/// The methods of a definition as a shape reads them, each converted to Steep's types and
/// rewritten when it is first read.
struct DefinitionMethods {
    definition: std::sync::Arc<Definition>,
    kernel_class: Option<Ty>,
    implicitly_returns_nil: bool,
}

impl MethodSource for DefinitionMethods {
    fn len(&self) -> usize {
        self.definition.methods.len()
    }

    fn name(&self, i: usize) -> &str {
        self.definition.methods.get_index(i).expect("in range").0
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.definition.methods.position(name)
    }

    fn is_private(&self, i: usize) -> bool {
        self.definition
            .methods
            .get_index(i)
            .expect("in range")
            .1
            .is_private()
    }

    fn convert(&self, i: usize, h: &dyn Hierarchy) -> Rc<Vec<MethodOverload>> {
        let (method_name, method) = self.definition.methods.get_index(i).expect("in range");
        let factory = Factory::new(h);
        method
            .defs
            .iter()
            .map(|type_def| {
                let mut mt = factory.method_type(&type_def.ty);
                mt = replace_primitive_method(method_name, type_def, mt);
                if let Some(k) = &self.kernel_class {
                    mt = replace_kernel_class(method_name, type_def, mt, k);
                }
                mt = add_implicitly_returns_nil(self.implicitly_returns_nil, type_def, mt);
                MethodOverload {
                    method_type: mt,
                    method_defs: vec![type_def.clone()],
                }
            })
            .collect::<Vec<_>>()
            .into()
    }
}

fn named(name: &TypeName, wanted: &str) -> bool {
    name.absolute && name.path.is_empty() && name.name == wanted
}

fn with_return(mt: MethodType, return_type: Ty) -> MethodType {
    MethodType {
        ty: Function {
            return_type,
            ..mt.ty
        },
        ..mt
    }
}

/// A method type with no type parameters and no block.
fn simple(required: Vec<Ty>, return_type: Ty) -> MethodType {
    MethodType {
        type_params: vec![],
        ty: Function::new(
            Some(Params::build(required, vec![], None, vec![], vec![], None)),
            return_type,
        ),
        block: None,
    }
}

/// `TypeParam.new(name: :T, upper_bound: nil, variance: :invariant, ...)`.
fn param_t() -> TypeParam {
    TypeParam {
        name: "T".to_string(),
        upper_bound: None,
        variance: crate::rbs::ast::Variance::Invariant,
        unchecked: false,
        default_type: None,
        location: None,
    }
}

/// The three `fetch` overloads Steep gives a tuple index or a record key.
fn fetch_overloads(key: Ty, value: Ty, block_param: Ty) -> Vec<MethodType> {
    let t = Ty::var("T");
    vec![
        simple(vec![key.clone()], value.clone()),
        MethodType {
            type_params: vec![param_t()],
            ..simple(
                vec![key.clone(), t.clone()],
                Ty::union(vec![value.clone(), t.clone()]),
            )
        },
        MethodType {
            type_params: vec![param_t()],
            block: Some(Box::new(Block {
                ty: Function::new(
                    Some(Params::build(
                        vec![block_param],
                        vec![],
                        None,
                        vec![],
                        vec![],
                        None,
                    )),
                    t.clone(),
                ),
                optional: false,
                self_type: None,
            })),
            ..simple(vec![key], Ty::union(vec![value, t]))
        },
    ]
}

fn overloads_of(mts: Vec<MethodType>) -> Vec<MethodOverload> {
    mts.into_iter()
        .map(|method_type| MethodOverload {
            method_type,
            method_defs: vec![],
        })
        .collect()
}

fn entry(name: &str, overloads: Vec<MethodOverload>) -> Entry {
    Entry {
        method_name: name.to_string(),
        overloads: Some(Rc::new(overloads)),
        private_method: false,
    }
}

impl Builder {
    pub fn new(implicitly_returns_nil: bool) -> Builder {
        Builder {
            implicitly_returns_nil,
            object_shape_cache: RefCell::default(),
            singleton_shape_cache: RefCell::default(),
            union_shape_cache: RefCell::default(),
            closed_shape_cache: RefCell::default(),
            interface_cache: RefCell::default(),
            subtyping_cache: RefCell::default(),
        }
    }

    /// Forgets every shape and every settled relation, as a new builder would: each of
    /// `steep check`'s worker processes builds its own.
    pub fn clear(&self) {
        self.object_shape_cache.borrow_mut().clear();
        self.singleton_shape_cache.borrow_mut().clear();
        self.clear_applied_shapes();
        *self.subtyping_cache.borrow_mut() = Cache::default();
    }

    /// Union equality ignores arm order, but a substituted method signature
    /// prints its arms in the order used to build the shape. For call records,
    /// don't let an earlier file choose that order. Keep class definitions
    /// and their unsubstituted methods shared across the worker.
    pub(crate) fn clear_applied_shapes(&self) {
        self.union_shape_cache.borrow_mut().clear();
        self.closed_shape_cache.borrow_mut().clear();
        self.interface_cache.borrow_mut().clear();
    }

    /// The shape `calculate_interface` answered for `ty` under `config`, if it was kept.
    pub fn kept_interface(&self, ty: &Ty, config: &BuilderConfig, private: bool) -> Option<Shape> {
        self.interface_cache
            .borrow()
            .get(&(ty.clone(), config.clone(), private))
            .cloned()
    }

    /// Keeps the shape `calculate_interface` answered.
    pub fn keep_interface(&self, ty: &Ty, config: &BuilderConfig, private: bool, shape: &Shape) {
        self.interface_cache
            .borrow_mut()
            .insert((ty.clone(), config.clone(), private), shape.clone());
    }

    /// `shape(type, config)`.
    pub fn shape(&self, h: &EnvHierarchy<'_>, ty: &Ty, config: &BuilderConfig) -> Option<Shape> {
        if self.closed_shape(h, ty) {
            return self.cached_raw_shape(h, ty, config);
        }
        let shape = self.raw_shape(h, ty, config)?;
        // Steep skips the substitution when the type names `self`: the
        // shape already says what `self` is.
        if ty.free_variables().contains(&FreeVar::SelfType) {
            return Some(shape);
        }
        Some(match config.subst() {
            Some(s) => shape.subst(&s, None),
            None => shape,
        })
    }

    /// `closed_shape?`: the shape is the same whatever the configuration.
    fn closed_shape(&self, h: &EnvHierarchy<'_>, ty: &Ty) -> bool {
        self.closed_shape_cache.borrow().contains_key(ty)
            || (ty.free_variables().is_empty() && Self::config_free_shape(h, ty))
    }

    /// `cached_raw_shape`.
    fn cached_raw_shape(
        &self,
        h: &EnvHierarchy<'_>,
        ty: &Ty,
        config: &BuilderConfig,
    ) -> Option<Shape> {
        if !self.closed_shape(h, ty) {
            return self.raw_shape(h, ty, config);
        }
        if let Some(s) = self.closed_shape_cache.borrow().get(ty) {
            return Some(s.clone());
        }
        let shape = self.raw_shape(h, ty, config)?;
        self.closed_shape_cache
            .borrow_mut()
            .insert(ty.clone(), shape.clone());
        Some(shape)
    }

    /// `config_free_shape?`.
    fn config_free_shape(h: &EnvHierarchy<'_>, ty: &Ty) -> bool {
        match ty {
            Ty::Name {
                kind: NameKind::Instance | NameKind::Singleton,
                ..
            }
            | Ty::Literal(_)
            | Ty::Nil
            | Ty::Boolean
            | Ty::Logic(_)
            | Ty::Proc(_)
            | Ty::Tuple(_)
            | Ty::Record(_) => true,
            Ty::Union(ts) | Ty::Intersection(ts) => {
                ts.iter().all(|t| Self::config_free_shape(h, t))
            }
            Ty::Name {
                kind: NameKind::Alias,
                ..
            } => {
                // The free variables of an alias do not include those of its expansion.
                let expanded = h.factory().expand_alias(ty);
                expanded.free_variables().is_empty() && Self::config_free_shape(h, &expanded)
            }
            _ => false,
        }
    }

    fn raw_shape(&self, h: &EnvHierarchy<'_>, ty: &Ty, config: &BuilderConfig) -> Option<Shape> {
        match ty {
            Ty::SelfType => {
                let self_type = config.self_type.as_ref()?;
                if BuilderConfig::invalid_free_variable(self_type).is_some() {
                    return None;
                }
                self.self_shape(h, self_type, config)
            }
            Ty::Instance => {
                let t = config.instance_type.as_ref()?;
                if BuilderConfig::invalid_free_variable(t).is_some() {
                    return None;
                }
                self.raw_shape(h, t, config)
            }
            Ty::Class => {
                let t = config.class_type.as_ref()?;
                if BuilderConfig::invalid_free_variable(t).is_some() {
                    return None;
                }
                self.raw_shape(h, t, config)
            }
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => Some(
                self.singleton_shape(h, name)?
                    .subst(&self.class_subst(h, ty), None),
            ),
            Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            } => Some(self.object_shape(h, name)?.subst(
                &self.class_subst(h, ty).merge(&self.app_subst(h, ty)?),
                Some(ty.clone()),
            )),
            Ty::Name {
                kind: NameKind::Interface,
                name,
                ..
            } => Some(self.object_shape(h, name)?.subst(
                &interface_subst(ty).merge(&self.app_subst(h, ty)?),
                Some(ty.clone()),
            )),
            Ty::Union(types) => {
                // `group_by`: literals by their class, in the order each
                // group first appears; every other type in the `nil` group.
                let mut groups: Vec<(Option<Ty>, Vec<Ty>)> = Vec::new();
                for t in types.iter() {
                    let key = match t {
                        Ty::Literal(l) => Some(Ty::literal_back_type(l)),
                        _ => None,
                    };
                    match groups.iter_mut().find(|(k, _)| *k == key) {
                        Some(g) => g.1.push(t.clone()),
                        None => groups.push((key, vec![t.clone()])),
                    }
                }
                let mut shapes = Vec::new();
                for (key, types) in groups {
                    match key {
                        Some(back) => {
                            let union = Ty::union(types);
                            let s = self.class_subst(h, &back);
                            let s = s.update(
                                Some(union.clone()),
                                s.instance_type.clone(),
                                s.module_type.clone(),
                            );
                            shapes
                                .push(self.object_shape(h, name_of(&back))?.subst(&s, Some(union)));
                        }
                        None => {
                            for t in &types {
                                shapes.push(self.cached_raw_shape(h, t, config)?);
                            }
                        }
                    }
                }
                if let Some(s) = self.union_shape_cache.borrow().get(ty) {
                    return s.clone();
                }
                let s = self.union_shape(h, ty, shapes);
                self.union_shape_cache
                    .borrow_mut()
                    .insert(ty.clone(), s.clone());
                s
            }
            Ty::Intersection(types) => {
                let shapes = types
                    .iter()
                    .map(|t| self.cached_raw_shape(h, t, config))
                    .collect::<Option<Vec<_>>>()?;
                Some(intersection_shape(h, ty, shapes))
            }
            Ty::Name {
                kind: NameKind::Alias,
                ..
            } => {
                let expanded = h.factory().expand_alias(ty);
                // The factory gives an unknown alias back as it is, where
                // Steep raises.
                if expanded == *ty {
                    return None;
                }
                Some(
                    self.cached_raw_shape(h, &expanded, config)?
                        .with_type(ty.clone()),
                )
            }
            Ty::Literal(l) => {
                let back = Ty::literal_back_type(l);
                let s = self.class_subst(h, &back);
                let s = s.update(
                    Some(ty.clone()),
                    s.instance_type.clone(),
                    s.module_type.clone(),
                );
                Some(
                    self.object_shape(h, name_of(&back))?
                        .subst(&s, Some(ty.clone())),
                )
            }
            Ty::Boolean | Ty::Logic(_) => self.bool_shape(h, ty, Some(ty.clone())),
            Ty::Proc(p) => {
                let s = self.builtin_subst(h, builtin::PROC, Some(ty.clone()));
                let shape = self
                    .object_shape(h, &builtin::PROC.module_name())?
                    .subst(&s, None);
                Some(proc_shape(h, ty, p, &shape))
            }
            Ty::Tuple(types) => {
                let array = builtin::ARRAY.instance_type(vec![Ty::union(types.to_vec())]);
                let s = self.class_subst(h, &array);
                let s = s
                    .update(
                        Some(ty.clone()),
                        s.instance_type.clone(),
                        s.module_type.clone(),
                    )
                    .merge(&self.app_subst(h, &array)?);
                let array_shape = self
                    .object_shape(h, &builtin::ARRAY.module_name())?
                    .subst(&s, None);
                tuple_shape(h, ty, types, &array_shape)
            }
            Ty::Record(r) => {
                let all_key_type = Ty::union(
                    r.elements
                        .iter()
                        .map(|(k, _)| Ty::literal_back_type(k))
                        .collect(),
                );
                let all_value_type = Ty::union(r.elements.iter().map(|(_, v)| v.clone()).collect());
                let hash = builtin::HASH.instance_type(vec![all_key_type.clone(), all_value_type]);
                let s = self.class_subst(h, &hash);
                let s = s
                    .update(
                        Some(ty.clone()),
                        s.instance_type.clone(),
                        s.module_type.clone(),
                    )
                    .merge(&self.app_subst(h, &hash)?);
                let hash_shape = self
                    .object_shape(h, &builtin::HASH.module_name())?
                    .subst(&s, None);
                record_shape(h, ty, r, &all_key_type, &hash_shape)
            }
            Ty::Var(name) => {
                let bound = config.upper_bound(name)?.clone();
                let new_config = BuilderConfig {
                    self_type: Some(bound.clone()),
                    class_type: None,
                    instance_type: None,
                    variable_bounds: config.variable_bounds.clone(),
                };
                let sub = Substitution::build(&[], Some(vec![]), None, None, Some(ty.clone()));
                // `self_shape`, not `raw_shape`: the bound's own `self`
                // stays, and becomes the variable.
                Some(
                    self.self_shape(h, &bound, &new_config)?
                        .subst(&sub, Some(ty.clone())),
                )
            }
            Ty::Nil => {
                let s = self.builtin_subst(h, builtin::NIL_CLASS, Some(ty.clone()));
                Some(
                    self.object_shape(h, &builtin::NIL_CLASS.module_name())?
                        .subst(&s, Some(ty.clone())),
                )
            }
            Ty::Any | Ty::Bot | Ty::Top | Ty::Void => None,
        }
    }

    /// `self_shape`: the shape of the type `self` stands for, keeping `self`
    /// in the method types.
    fn self_shape(&self, h: &EnvHierarchy<'_>, ty: &Ty, config: &BuilderConfig) -> Option<Shape> {
        match ty {
            Ty::SelfType | Ty::Instance | Ty::Class => None,
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => {
                let s = self.class_subst(h, ty);
                let s = s.update(None, s.instance_type.clone(), s.module_type.clone());
                Some(self.singleton_shape(h, name)?.subst(&s, None))
            }
            Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            } => {
                let s = self.class_subst(h, ty);
                let s = s
                    .update(None, s.instance_type.clone(), s.module_type.clone())
                    .merge(&self.app_subst(h, ty)?);
                Some(self.object_shape(h, name)?.subst(&s, Some(ty.clone())))
            }
            Ty::Name {
                kind: NameKind::Interface,
                name,
                ..
            } => Some(
                self.object_shape(h, name)?
                    .subst(&self.app_subst(h, ty)?, Some(ty.clone())),
            ),
            Ty::Literal(l) => {
                let back = Ty::literal_back_type(l);
                let s = self.class_subst(h, &back);
                let s = s.update(None, s.instance_type.clone(), s.module_type.clone());
                Some(
                    self.object_shape(h, name_of(&back))?
                        .subst(&s, Some(ty.clone())),
                )
            }
            Ty::Boolean => self.bool_shape(h, ty, None),
            Ty::Proc(p) => {
                let s = self.builtin_subst(h, builtin::PROC, None);
                let shape = self
                    .object_shape(h, &builtin::PROC.module_name())?
                    .subst(&s, None);
                Some(proc_shape(h, ty, p, &shape))
            }
            Ty::Var(name) => {
                let bound = config.upper_bound(name)?.clone();
                Some(self.self_shape(h, &bound, config)?.with_type(ty.clone()))
            }
            _ => self.raw_shape(h, ty, config),
        }
    }

    /// The shape of `bool` and of a logic type: what `true` and `false`
    /// both answer, with `self` as `self_type`.
    fn bool_shape(&self, h: &EnvHierarchy<'_>, ty: &Ty, self_type: Option<Ty>) -> Option<Shape> {
        let mut shapes = Vec::new();
        for b in [builtin::TRUE_CLASS, builtin::FALSE_CLASS] {
            let s = self.builtin_subst(h, b, self_type.clone());
            shapes.push(self.object_shape(h, &b.module_name())?.subst(&s, None));
        }
        self.union_shape(h, ty, shapes)
    }

    /// `class_subst(Builtin.instance_type).update(self_type:)`.
    fn builtin_subst(
        &self,
        h: &EnvHierarchy<'_>,
        b: Builtin,
        self_type: Option<Ty>,
    ) -> Substitution {
        let s = self.class_subst(h, &b.instance_type(vec![]));
        s.update(self_type, s.instance_type.clone(), s.module_type.clone())
    }

    /// `app_subst`: the parameters of the class or interface replaced by the
    /// type's arguments. `None` where Steep raises.
    fn app_subst(&self, h: &EnvHierarchy<'_>, ty: &Ty) -> Option<Substitution> {
        let Ty::Name { kind, name, args } = ty else {
            return Some(Substitution::empty());
        };
        if args.is_empty() {
            return Some(Substitution::empty());
        }
        let params = match kind {
            NameKind::Instance => {
                let entry = h.env.normalized_module_class_entry(name)?;
                crate::rbs::env::decl_type_params(&entry.primary_decl().decl).to_vec()
            }
            NameKind::Interface => {
                crate::rbs::env::decl_type_params(&h.env.interface_decls.get(name)?.decl).to_vec()
            }
            NameKind::Alias => {
                crate::rbs::env::decl_type_params(&h.env.type_alias_decls.get(name)?.decl).to_vec()
            }
            NameKind::Singleton => return Some(Substitution::empty()),
        };
        let vars: Vec<String> = params.into_iter().map(|p| p.name).collect();
        if vars.len() != args.len() {
            return None;
        }
        Some(Substitution::build(
            &vars,
            Some(args.to_vec()),
            None,
            None,
            None,
        ))
    }

    /// `class_subst`: `self`, `class`, and `instance` of a class or
    /// singleton type.
    fn class_subst(&self, h: &EnvHierarchy<'_>, ty: &Ty) -> Substitution {
        let factory = h.factory();
        match ty {
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => Substitution::build(
                &[],
                Some(vec![]),
                Some(factory.instance_type(name, None)),
                Some(ty.clone()),
                Some(ty.clone()),
            ),
            Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            } => Substitution::build(
                &[],
                Some(vec![]),
                Some(factory.instance_type(name, None)),
                Some(Ty::singleton(name.clone())),
                Some(ty.clone()),
            ),
            _ => Substitution::build(&[], Some(vec![]), None, None, None),
        }
    }

    /// The error Steep's `raw_shape` raises for `ty`: the first definition
    /// it builds that does not build, in the order it builds them. A union
    /// or intersection stops at its first member with no shape, as
    /// `raw_shape(ty, config) or return` does.
    pub fn shape_error(
        &self,
        h: &EnvHierarchy<'_>,
        ty: &Ty,
        config: &BuilderConfig,
    ) -> Option<Box<crate::rbs::errors::RbsError>> {
        self.shape_error_at(h, ty, config, 0)
    }

    fn shape_error_at(
        &self,
        h: &EnvHierarchy<'_>,
        ty: &Ty,
        config: &BuilderConfig,
        depth: usize,
    ) -> Option<Box<crate::rbs::errors::RbsError>> {
        if depth > 64 {
            return None;
        }
        let definitions = &h.definitions;
        match ty {
            Ty::SelfType => self.shape_error_at(h, config.self_type.as_ref()?, config, depth + 1),
            Ty::Instance => {
                self.shape_error_at(h, config.instance_type.as_ref()?, config, depth + 1)
            }
            Ty::Class => self.shape_error_at(h, config.class_type.as_ref()?, config, depth + 1),
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => definitions.build_singleton(name).err(),
            Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            } => definitions.build_instance(name).err(),
            Ty::Name {
                kind: NameKind::Interface,
                name,
                ..
            } => definitions.build_interface(name).err(),
            Ty::Name {
                kind: NameKind::Alias,
                ..
            } => {
                let expanded = h.factory().expand_alias(ty);
                self.shape_error_at(h, &expanded, config, depth + 1)
            }
            // `raw_shape` of a variable builds its upper bound's shape, with the bound as
            // `self`.
            Ty::Var(name) => {
                let bound = config.upper_bound(name)?.clone();
                let new_config = BuilderConfig {
                    self_type: Some(bound.clone()),
                    class_type: None,
                    instance_type: None,
                    variable_bounds: config.variable_bounds.clone(),
                };
                self.shape_error_at(h, &bound, &new_config, depth + 1)
            }
            Ty::Union(types) | Ty::Intersection(types) => {
                for t in types.iter() {
                    if let Some(e) = self.shape_error_at(h, t, config, depth + 1) {
                        return Some(e);
                    }
                    self.shape(h, t, config)?;
                }
                None
            }
            _ => None,
        }
    }

    /// `singleton_shape`: the methods of the class object, cached per name.
    pub fn singleton_shape(&self, h: &EnvHierarchy<'_>, name: &TypeName) -> Option<Shape> {
        if let Some(s) = self.singleton_shape_cache.borrow().get(name) {
            return s.clone();
        }
        let shape = h.definitions.build_singleton(name).ok().map(|d| {
            self.definition_shape(
                Ty::singleton(name.clone()),
                &d,
                Some(builtin::CLASS.instance_type(vec![])),
            )
        });
        self.singleton_shape_cache
            .borrow_mut()
            .insert(name.clone(), shape.clone());
        shape
    }

    /// `object_shape`: the methods of an instance of a class or module, or of
    /// an interface, cached per name.
    pub fn object_shape(&self, h: &EnvHierarchy<'_>, name: &TypeName) -> Option<Shape> {
        if let Some(s) = self.object_shape_cache.borrow().get(name) {
            return s.clone();
        }
        let shape = match name_kind(name) {
            NameKind::Instance => h
                .definitions
                .build_instance(name)
                .ok()
                .map(|d| self.definition_shape(Ty::Bot, &d, Some(Ty::singleton(name.clone())))),
            NameKind::Interface => h
                .definitions
                .build_interface(name)
                .ok()
                .map(|d| self.definition_shape(Ty::Bot, &d, None)),
            _ => None,
        };
        self.object_shape_cache
            .borrow_mut()
            .insert(name.clone(), shape.clone());
        shape
    }

    /// The methods of one definition, each overload rewritten. `kernel_class`
    /// is what `Kernel#class` returns, for a class or singleton definition.
    fn definition_shape(
        &self,
        ty: Ty,
        definition: &std::sync::Arc<Definition>,
        kernel_class: Option<Ty>,
    ) -> Shape {
        let source = DefinitionMethods {
            definition: definition.clone(),
            kernel_class,
            implicitly_returns_nil: self.implicitly_returns_nil,
        };
        Shape {
            ty,
            private: true,
            methods: Methods::from_source(Rc::new(source)),
        }
    }

    /// `union_shape`: the methods every shape answers, each with overloads
    /// that serve all of them; a method whose overloads cannot be joined
    /// has no method type.
    ///
    /// Steep joins the overloads of an entry lazily, on its first read; this
    /// joins them here. The result is the same, because the join runs its
    /// own subtyping check with nothing in scope, and that check splits a
    /// union before it asks for a shape, so it never asks for the shape
    /// being built.
    fn union_shape(
        &self,
        h: &EnvHierarchy<'_>,
        shape_type: &Ty,
        shapes: Vec<Shape>,
    ) -> Option<Shape> {
        let (s0, sx) = shapes.split_first()?;
        // `Set#&` with an enumerator keeps the argument's order.
        let mut common: Vec<String> = s0.methods.each_name(h);
        for s in sx {
            let set: HashSet<String> = common.into_iter().collect();
            common = s
                .methods
                .each_name(h)
                .into_iter()
                .filter(|n| set.contains(n))
                .collect();
        }
        let mut shape = Shape::new(shape_type.clone(), true);
        let members: Rc<Vec<Methods>> = Rc::new(shapes.iter().map(|s| s.methods.clone()).collect());
        let mut entries = Vec::with_capacity(common.len());
        for method_name in common {
            let mut private_method = false;
            for s in &shapes {
                private_method = private_method || s.methods.private_method(&method_name)?;
            }
            entries.push((method_name, private_method));
        }
        shape.methods = Methods::union(entries, members);
        Some(shape)
    }

    /// The block of a lazy entry of `union_shape`: `overloadss.inject`, with the builder's
    /// `subtyping`, which keeps what it settled for the next join.
    pub fn join_lazily(
        &self,
        h: &EnvHierarchy<'_>,
        overloadss: Vec<Vec<MethodOverload>>,
    ) -> Option<Vec<MethodOverload>> {
        let mut check = Check::new(h);
        // A join can build another union's shape and force its entries, which take the cache
        // too; what that inner join settled is merged back here rather than lost.
        check.cache = std::mem::take(&mut *self.subtyping_cache.borrow_mut());
        let mut iter = overloadss.into_iter();
        let mut acc = iter.next();
        for next in iter {
            acc = acc.and_then(|o1| self.join_overloads(h, &mut check, o1, next));
            if acc.is_none() {
                break;
            }
        }
        let inner = std::mem::take(&mut *self.subtyping_cache.borrow_mut());
        check.cache.subtypes.extend(inner.subtypes);
        *self.subtyping_cache.borrow_mut() = check.cache;
        acc
    }

    /// One step of the `inject` in `union_shape`.
    fn join_overloads(
        &self,
        h: &EnvHierarchy<'_>,
        check: &mut Check<'_>,
        overloads1: Vec<MethodOverload>,
        overloads2: Vec<MethodOverload>,
    ) -> Option<Vec<MethodOverload>> {
        let types1: Vec<&MethodType> = overloads1.iter().map(|o| &o.method_type).collect();
        let types2: Vec<&MethodType> = overloads2.iter().map(|o| &o.method_type).collect();
        if types1 == types2 {
            let defs1: Vec<std::sync::Arc<TypeDef>> = overloads1
                .iter()
                .flat_map(|o| o.method_defs.clone())
                .collect();
            let defs2: Vec<std::sync::Arc<TypeDef>> = overloads2
                .iter()
                .flat_map(|o| o.method_defs.clone())
                .collect();
            if same_defs(&defs1, &defs2) {
                return Some(overloads1);
            }
        }
        // A hash keyed by the overload objects, which have no `==` of their
        // own: no two are merged.
        let mut out = Vec::new();
        for o1 in &overloads1 {
            for o2 in &overloads2 {
                let defs = || {
                    let mut d = o1.method_defs.clone();
                    d.extend(o2.method_defs.iter().cloned());
                    d
                };
                if o1.method_type == o2.method_type {
                    out.push(self.overload(h, o1.method_type.clone(), defs()));
                } else if let Some(t) = check.method_type_union(&o1.method_type, &o2.method_type) {
                    out.push(self.overload(h, t, defs()));
                }
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// `MethodOverload.new`: the definitions sorted by file and position, and without
    /// duplicates.
    fn overload(
        &self,
        h: &EnvHierarchy<'_>,
        method_type: MethodType,
        defs: Vec<std::sync::Arc<TypeDef>>,
    ) -> MethodOverload {
        let key = |d: &TypeDef| {
            let loc = d.ty.loc;
            let file = h.env.file(loc.file as usize);
            (file.path.to_string_lossy().into_owned(), loc.start)
        };
        let mut keyed: Vec<((String, usize), std::sync::Arc<TypeDef>)> =
            defs.into_iter().map(|d| (key(&d), d)).collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        let mut method_defs: Vec<std::sync::Arc<TypeDef>> = Vec::new();
        for (_, d) in keyed {
            if !method_defs.iter().any(|e| e.same(&d)) {
                method_defs.push(d);
            }
        }
        MethodOverload {
            method_type,
            method_defs,
        }
    }
}

fn name_of(ty: &Ty) -> &TypeName {
    match ty {
        Ty::Name { name, .. } => name,
        _ => unreachable!("a class type"),
    }
}

/// `interface_subst`.
fn interface_subst(ty: &Ty) -> Substitution {
    Substitution::build(&[], Some(vec![]), None, None, Some(ty.clone()))
}

/// `intersection_shape`: every method of every shape; a public method is
/// kept over a private one of the same name.
fn intersection_shape(h: &dyn Hierarchy, ty: &Ty, shapes: Vec<Shape>) -> Shape {
    let mut shape = Shape::new(ty.clone(), true);
    let keep = |old: &Entry, new: &Entry| old.public_method() && new.private_method;
    for s in &shapes {
        shape.methods.merge(&s.methods, Some(&keep), h);
    }
    shape
}

/// `tuple_shape`: the array's methods, with `[]`, `[]=`, and `fetch` typed
/// per index, and `first`, `last`, and `to_ary` by the tuple.
fn tuple_shape(h: &dyn Hierarchy, tuple: &Ty, types: &[Ty], array_shape: &Shape) -> Option<Shape> {
    let mut shape = Shape::new(tuple.clone(), true);
    shape.methods.merge(&array_shape.methods, None, h);
    let index = |i: usize| Ty::Literal(Lit::Integer(i.to_string().into()));

    let aref = array_shape.methods.get("[]", h)?;
    let mut os = overloads_of(
        types
            .iter()
            .enumerate()
            .map(|(i, t)| simple(vec![index(i)], t.clone()))
            .collect(),
    );
    os.extend(aref.overloads.map(|o| o.to_vec()).unwrap_or_default());
    let aref_entry = entry("[]", os);

    let update = array_shape.methods.get("[]=", h)?;
    let mut os = overloads_of(
        types
            .iter()
            .enumerate()
            .map(|(i, t)| simple(vec![index(i), t.clone()], t.clone()))
            .collect(),
    );
    os.extend(update.overloads.map(|o| o.to_vec()).unwrap_or_default());
    let update_entry = entry("[]=", os);

    let fetch = array_shape.methods.get("fetch", h)?;
    let mut os = overloads_of(
        types
            .iter()
            .enumerate()
            .flat_map(|(i, t)| {
                fetch_overloads(index(i), t.clone(), builtin::INTEGER.instance_type(vec![]))
            })
            .collect(),
    );
    os.extend(fetch.overloads.map(|o| o.to_vec()).unwrap_or_default());
    let fetch_entry = entry("fetch", os);

    let first_entry = entry(
        "first",
        overloads_of(vec![simple(
            vec![],
            types.first().cloned().unwrap_or(Ty::Nil),
        )]),
    );
    let last_entry = entry(
        "last",
        overloads_of(vec![simple(
            vec![],
            types.last().cloned().unwrap_or(Ty::Nil),
        )]),
    );
    let to_ary_entry = entry("to_ary", overloads_of(vec![simple(vec![], tuple.clone())]));

    shape.methods.insert("[]", aref_entry);
    shape.methods.insert("[]=", update_entry);
    shape.methods.insert("fetch", fetch_entry);
    shape.methods.insert("first", first_entry);
    shape.methods.insert("last", last_entry);
    shape.methods.insert("to_ary", to_ary_entry);
    Some(shape)
}

/// `record_shape`: the hash's methods, with `[]`, `[]=`, and `fetch` typed
/// per key.
fn record_shape(
    h: &dyn Hierarchy,
    record: &Ty,
    r: &crate::types::Record,
    all_key_type: &Ty,
    hash_shape: &Shape,
) -> Option<Shape> {
    let mut shape = Shape::new(record.clone(), true);
    shape.methods.merge(&hash_shape.methods, None, h);

    let aref = hash_shape.methods.get("[]", h)?;
    let mut os = overloads_of(
        r.elements
            .iter()
            .map(|(k, v)| {
                let v = if r.optional(k) {
                    Ty::optional(v.clone())
                } else {
                    v.clone()
                };
                simple(vec![Ty::Literal(k.clone())], v)
            })
            .collect(),
    );
    os.extend(aref.overloads.map(|o| o.to_vec()).unwrap_or_default());
    shape.methods.insert("[]", entry("[]", os));

    let update = hash_shape.methods.get("[]=", h)?;
    let mut os = overloads_of(
        r.elements
            .iter()
            .map(|(k, v)| simple(vec![Ty::Literal(k.clone()), v.clone()], v.clone()))
            .collect(),
    );
    os.extend(update.overloads.map(|o| o.to_vec()).unwrap_or_default());
    shape.methods.insert("[]=", entry("[]=", os));

    let fetch = hash_shape.methods.get("fetch", h)?;
    let mut os = overloads_of(
        r.elements
            .iter()
            .flat_map(|(k, v)| {
                fetch_overloads(Ty::Literal(k.clone()), v.clone(), all_key_type.clone())
            })
            .collect(),
    );
    os.extend(fetch.overloads.map(|o| o.to_vec()).unwrap_or_default());
    shape.methods.insert("fetch", entry("fetch", os));
    Some(shape)
}

/// `proc_shape`: the methods of `Proc`, with `[]` and `call` typed by the
/// proc.
fn proc_shape(h: &dyn Hierarchy, ty: &Ty, p: &crate::types::Proc, proc_shape: &Shape) -> Shape {
    let mut shape = Shape::new(ty.clone(), true);
    shape.methods.merge(&proc_shape.methods, None, h);
    let overload = MethodType {
        type_params: vec![],
        ty: p.ty.clone(),
        block: p.block.clone().map(Box::new),
    };
    shape
        .methods
        .insert("[]", entry("[]", overloads_of(vec![overload.clone()])));
    shape
        .methods
        .insert("call", entry("call", overloads_of(vec![overload])));
    shape
}

/// `replace_primitive_method`: the logic types Steep narrows with.
fn add_implicitly_returns_nil(enabled: bool, type_def: &TypeDef, mt: MethodType) -> MethodType {
    if !enabled {
        return mt;
    }
    if type_def
        .annotations()
        .any(|a| a.string == "implicitly-returns-nil")
    {
        let r = Ty::union(vec![mt.ty.return_type.clone(), Ty::Nil]);
        with_return(mt, r)
    } else {
        mt
    }
}

fn replace_primitive_method(name: &str, type_def: &TypeDef, mt: MethodType) -> MethodType {
    let Member::MethodDefinition { kind, .. } = type_def.member.member() else {
        return mt;
    };
    let instance = matches!(kind, MethodKind::Instance | MethodKind::SingletonInstance);
    let d = &type_def.defined_in;
    let any_of = |names: &[&str]| names.iter().any(|n| named(d, n));
    const VALUE_CLASSES: &[&str] = &[
        "BasicObject",
        "Object",
        "Kernel",
        "String",
        "Integer",
        "Symbol",
        "TrueClass",
        "FalseClass",
        "NilClass",
    ];
    let logic = match name {
        // Steep's `case` here has no subject, so its first `when` always
        // holds: these narrow wherever they are defined.
        "is_a?" | "kind_of?" | "instance_of?" if instance => Some(Logic::ReceiverIsArg),
        "nil?" if instance && any_of(&["Object", "NilClass", "Kernel"]) => {
            Some(Logic::ReceiverIsNil)
        }
        "!" if any_of(&["BasicObject", "TrueClass", "FalseClass", "NilClass"]) => Some(Logic::Not),
        "===" if any_of(&["Module"]) => Some(Logic::ArgIsReceiver),
        "===" if any_of(VALUE_CLASSES) => Some(Logic::ArgEqualsReceiver),
        "==" if any_of(VALUE_CLASSES) => Some(Logic::ReceiverIsArg),
        "<" | "<=" if any_of(&["Module"]) => Some(Logic::ArgIsAncestor),
        _ => None,
    };
    match logic {
        Some(l) => with_return(mt, Ty::Logic(l)),
        None => mt,
    }
}

/// `replace_kernel_class`: `Kernel#class` returns the class itself.
fn replace_kernel_class(name: &str, type_def: &TypeDef, mt: MethodType, class: &Ty) -> MethodType {
    if name == "class"
        && matches!(type_def.member.member(), Member::MethodDefinition { .. })
        && named(&type_def.defined_in, "Kernel")
    {
        with_return(mt, class.clone())
    } else {
        mt
    }
}
