//! `EnvHierarchy`: the `Hierarchy` the signature validator's subtyping
//! checks read, answered from an environment's `DefinitionBuilder`.
//!
//! The boundary, and why it is private and small: Steep's full
//! `Interface::Builder` is ported elsewhere and replaces this one. Here a
//! shape exists for what a signature validation compares (class,
//! singleton, interface, and alias types, `self`, `instance`, `class`,
//! literals, `nil`, bounded variables, and intersections of these), with
//! the method type rewrites of Steep's builder. Unions, tuples, records,
//! procs, and `bool` have no shape here, so a check that needs one fails
//! as a check with an unknown pair fails.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::rbs::ast::{Member, MethodKind, Type as RbsType, TypeName, TypeParam as RbsTypeParam};
use crate::rbs::builder::DefinitionBuilder;
use crate::rbs::definition::{self, Definition, TypeDef};
use crate::rbs::env::decl_type_params;
use crate::types::factory::name_kind;
use crate::types::shape::MethodOverload;
use crate::types::{
    Ancestor, BuilderConfig, Entry, Factory, FreeVar, Hierarchy, Lit, Logic, MethodType, Methods,
    NameKind, OneAncestors, Shape, Substitution, Ty, builtin,
};

pub struct EnvHierarchy<'b, 'e> {
    pub builder: &'b DefinitionBuilder<'e>,
    implicitly_returns_nil: bool,
    object_shapes: RefCell<HashMap<TypeName, Option<Shape>>>,
    singleton_shapes: RefCell<HashMap<TypeName, Option<Shape>>>,
}

impl<'b, 'e> EnvHierarchy<'b, 'e> {
    pub fn new(builder: &'b DefinitionBuilder<'e>, implicitly_returns_nil: bool) -> Self {
        EnvHierarchy {
            builder,
            implicitly_returns_nil,
            object_shapes: RefCell::default(),
            singleton_shapes: RefCell::default(),
        }
    }

    fn convert(&self, a: &definition::Ancestor) -> Ancestor {
        match a {
            definition::Ancestor::Instance { name, args, .. } => Ancestor::Instance {
                name: name.clone(),
                args: args.clone(),
            },
            definition::Ancestor::Singleton { name } => Ancestor::Singleton { name: name.clone() },
        }
    }

    fn convert_one(&self, a: &crate::rbs::ancestors::OneAncestors) -> OneAncestors {
        let list = |l: &Option<Vec<definition::Ancestor>>| -> Vec<Ancestor> {
            l.iter().flatten().map(|x| self.convert(x)).collect()
        };
        OneAncestors {
            params: a.params.clone(),
            super_class: a.super_class.as_ref().map(|x| self.convert(x)),
            self_types: list(&a.self_types),
            included_modules: list(&a.included_modules),
            included_interfaces: list(&a.included_interfaces),
            prepended_modules: list(&a.prepended_modules),
            extended_modules: list(&a.extended_modules),
            extended_interfaces: list(&a.extended_interfaces),
        }
    }

    /// The overloads of one method, as `object_shape` and
    /// `singleton_shape` make them.
    fn entry(
        &self,
        factory: &Factory,
        name: &str,
        method: &definition::Method,
        kernel_class: &Ty,
    ) -> Entry {
        let overloads = method
            .defs
            .iter()
            .map(|def| {
                let mut mt = factory.method_type(&def.ty);
                mt = replace_primitive_method(name, def, mt);
                mt = replace_kernel_class(name, def, mt, kernel_class);
                if self.implicitly_returns_nil
                    && def
                        .annotations()
                        .any(|a| a.string == "implicitly-returns-nil")
                {
                    mt.ty.return_type = Ty::union(vec![mt.ty.return_type.clone(), Ty::Nil]);
                }
                MethodOverload { method_type: mt }
            })
            .collect();
        Entry {
            method_name: name.to_string(),
            overloads: Some(overloads),
            private_method: method.is_private(),
        }
    }

    fn shape_of(&self, definition: &Definition, ty: Ty, kernel_class: &Ty) -> Shape {
        let factory = Factory::new(self);
        let mut methods = Methods::default();
        for (name, method) in definition.methods.iter() {
            methods.insert(name, self.entry(&factory, name, method, kernel_class));
        }
        Shape {
            ty,
            private: true,
            methods,
        }
    }

    fn object_shape(&self, name: &TypeName) -> Option<Shape> {
        if let Some(s) = self.object_shapes.borrow().get(name) {
            return s.clone();
        }
        let shape = if name.is_class() {
            self.builder
                .build_instance(name)
                .ok()
                .map(|d| self.shape_of(&d, Ty::Bot, &Ty::singleton(name.clone())))
        } else if name.is_interface() {
            // `replace_kernel_class` applies to class names only.
            self.builder
                .build_interface(name)
                .ok()
                .map(|d| self.shape_of(&d, Ty::Bot, &Ty::Bot))
        } else {
            None
        };
        self.object_shapes
            .borrow_mut()
            .insert(name.clone(), shape.clone());
        shape
    }

    fn singleton_shape(&self, name: &TypeName) -> Option<Shape> {
        if let Some(s) = self.singleton_shapes.borrow().get(name) {
            return s.clone();
        }
        let shape = self.builder.build_singleton(name).ok().map(|d| {
            self.shape_of(
                &d,
                Ty::singleton(name.clone()),
                &builtin::CLASS.instance_type(vec![]),
            )
        });
        self.singleton_shapes
            .borrow_mut()
            .insert(name.clone(), shape.clone());
        shape
    }

    fn app_subst(&self, ty: &Ty) -> Option<Substitution> {
        let Ty::Name { kind, name, args } = ty else {
            return Some(Substitution::empty());
        };
        if args.is_empty() {
            return Some(Substitution::empty());
        }
        let env = self.builder.env;
        let vars: Vec<String> = match kind {
            NameKind::Instance => {
                decl_type_params(&env.normalized_module_class_entry(name)?.primary_decl().decl)
                    .iter()
                    .map(|p| p.name.clone())
                    .collect()
            }
            NameKind::Interface => decl_type_params(&env.interface_decls.get(name)?.decl)
                .iter()
                .map(|p| p.name.clone())
                .collect(),
            NameKind::Alias => decl_type_params(&env.type_alias_decls.get(name)?.decl)
                .iter()
                .map(|p| p.name.clone())
                .collect(),
            NameKind::Singleton => return Some(Substitution::empty()),
        };
        // Steep raises on a count mismatch; such an application has no shape.
        (vars.len() == args.len())
            .then(|| Substitution::build(&vars, Some(args.clone()), None, None, None))
    }

    fn class_subst(&self, ty: &Ty) -> Substitution {
        let factory = Factory::new(self);
        let (module, instance) = match ty {
            Ty::Name { name, .. } => (
                Ty::singleton(name.clone()),
                factory.instance_type(name, None),
            ),
            _ => unreachable!("a class substitution is of a class type"),
        };
        Substitution::build(
            &[],
            Some(vec![]),
            Some(instance),
            Some(module),
            Some(ty.clone()),
        )
    }

    fn without_self(s: Substitution) -> Substitution {
        let (i, m) = (s.instance_type.clone(), s.module_type.clone());
        s.update(None, i, m)
    }

    fn with_self(s: Substitution, self_type: Ty) -> Substitution {
        let (i, m) = (s.instance_type.clone(), s.module_type.clone());
        s.update(Some(self_type), i, m)
    }

    /// `Literal#back_type`.
    fn back_type(lit: &Lit) -> Ty {
        match lit {
            Lit::Integer(_) => builtin::INTEGER.instance_type(vec![]),
            Lit::String(_) => builtin::STRING.instance_type(vec![]),
            Lit::Symbol(_) => builtin::SYMBOL.instance_type(vec![]),
            Lit::Bool(true) => builtin::TRUE_CLASS.instance_type(vec![]),
            Lit::Bool(false) => builtin::FALSE_CLASS.instance_type(vec![]),
        }
    }

    fn literal_shape(&self, ty: &Ty, lit: &Lit, self_type: Option<Ty>) -> Option<Shape> {
        let back = Self::back_type(lit);
        let Ty::Name { name, .. } = &back else {
            unreachable!()
        };
        let s = self.class_subst(&back);
        let s = match self_type {
            Some(t) => Self::with_self(s, t),
            None => Self::without_self(s),
        };
        Some(self.object_shape(name)?.subst(&s, Some(ty.clone())))
    }

    fn raw_shape(&self, ty: &Ty, config: &BuilderConfig) -> Option<Shape> {
        match ty {
            Ty::SelfType => {
                let st = config.self_type.clone()?;
                self.self_shape(&st, config)
            }
            Ty::Instance => {
                let it = config.instance_type.clone()?;
                self.raw_shape(&it, config)
            }
            Ty::Class => {
                let ct = config.class_type.clone()?;
                self.raw_shape(&ct, config)
            }
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => Some(
                self.singleton_shape(name)?
                    .subst(&self.class_subst(ty), None),
            ),
            Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            } => {
                let s = self.class_subst(ty).merge(&self.app_subst(ty)?);
                Some(self.object_shape(name)?.subst(&s, Some(ty.clone())))
            }
            Ty::Name {
                kind: NameKind::Interface,
                name,
                ..
            } => {
                let s = Substitution::build(&[], Some(vec![]), None, None, Some(ty.clone()))
                    .merge(&self.app_subst(ty)?);
                Some(self.object_shape(name)?.subst(&s, Some(ty.clone())))
            }
            Ty::Name {
                kind: NameKind::Alias,
                ..
            } => {
                let expanded = Factory::new(self).expand_alias(ty);
                if &expanded == ty {
                    return None;
                }
                let mut s = self.raw_shape(&expanded, config)?;
                s.ty = ty.clone();
                Some(s)
            }
            Ty::Intersection(ts) => {
                let mut shapes = Vec::new();
                for t in ts {
                    shapes.push(self.raw_shape(t, config)?);
                }
                Some(intersection_shape(ty, &shapes))
            }
            Ty::Literal(lit) => self.literal_shape(ty, lit, Some(ty.clone())),
            Ty::Nil => {
                let nil = builtin::NIL_CLASS.instance_type(vec![]);
                let s = Self::with_self(self.class_subst(&nil), ty.clone());
                Some(
                    self.object_shape(&builtin::NIL_CLASS.module_name())?
                        .subst(&s, Some(ty.clone())),
                )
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
                Some(
                    self.self_shape(&bound, &new_config)?
                        .subst(&sub, Some(ty.clone())),
                )
            }
            _ => None,
        }
    }

    fn self_shape(&self, ty: &Ty, config: &BuilderConfig) -> Option<Shape> {
        match ty {
            Ty::SelfType | Ty::Instance | Ty::Class => None,
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => Some(
                self.singleton_shape(name)?
                    .subst(&Self::without_self(self.class_subst(ty)), None),
            ),
            Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            } => {
                let s = Self::without_self(self.class_subst(ty)).merge(&self.app_subst(ty)?);
                Some(self.object_shape(name)?.subst(&s, Some(ty.clone())))
            }
            Ty::Name {
                kind: NameKind::Interface,
                name,
                ..
            } => Some(
                self.object_shape(name)?
                    .subst(&self.app_subst(ty)?, Some(ty.clone())),
            ),
            Ty::Literal(lit) => self.literal_shape(ty, lit, None),
            Ty::Var(name) => {
                let bound = config.upper_bound(name)?.clone();
                let mut s = self.self_shape(&bound, config)?;
                s.ty = ty.clone();
                Some(s)
            }
            Ty::Boolean | Ty::Proc(_) => None,
            _ => self.raw_shape(ty, config),
        }
    }
}

/// `intersection_shape`: every method of every part; a public method is
/// kept over a private one of the same name.
fn intersection_shape(ty: &Ty, shapes: &[Shape]) -> Shape {
    let mut methods = Methods::default();
    for s in shapes {
        for (name, entry) in s.methods.each() {
            let keep_old = methods
                .get(&name)
                .is_some_and(|old| old.public_method() && entry.private_method);
            if !keep_old {
                methods.insert(&name, entry);
            }
        }
    }
    Shape {
        ty: ty.clone(),
        private: true,
        methods,
    }
}

fn instance_member(def: &TypeDef) -> Option<bool> {
    match def.member.member() {
        Member::MethodDefinition { kind, .. } => Some(*kind == MethodKind::Instance),
        _ => None,
    }
}

fn with_return(mut mt: MethodType, t: Ty) -> MethodType {
    mt.ty.return_type = t;
    mt
}

/// `replace_primitive_method`: the methods whose result narrows a type.
fn replace_primitive_method(name: &str, def: &TypeDef, mt: MethodType) -> MethodType {
    let Some(instance) = instance_member(def) else {
        return mt;
    };
    let d = def.defined_in.to_s();
    let any_of = |names: &[&str]| names.iter().any(|n| *n == d);
    match name {
        // Steep's `case` there has no subject, so any instance method
        // with these names is replaced.
        "is_a?" | "kind_of?" | "instance_of?" if instance => {
            with_return(mt, Ty::Logic(Logic::ReceiverIsArg))
        }
        "nil?" if instance && any_of(&["::Object", "::NilClass", "::Kernel"]) => {
            with_return(mt, Ty::Logic(Logic::ReceiverIsNil))
        }
        "!" if any_of(&["::BasicObject", "::TrueClass", "::FalseClass", "::NilClass"]) => {
            with_return(mt, Ty::Logic(Logic::Not))
        }
        "===" if any_of(&["::Module"]) => with_return(mt, Ty::Logic(Logic::ArgIsReceiver)),
        "===" if any_of(VALUE_CLASSES) => with_return(mt, Ty::Logic(Logic::ArgEqualsReceiver)),
        "==" if any_of(VALUE_CLASSES) => with_return(mt, Ty::Logic(Logic::ReceiverIsArg)),
        "<" | "<=" if any_of(&["::Module"]) => with_return(mt, Ty::Logic(Logic::ArgIsAncestor)),
        _ => mt,
    }
}

const VALUE_CLASSES: &[&str] = &[
    "::BasicObject",
    "::Object",
    "::Kernel",
    "::String",
    "::Integer",
    "::Symbol",
    "::TrueClass",
    "::FalseClass",
    "::NilClass",
];

/// `replace_kernel_class`: `Kernel#class` answers the receiver's class.
fn replace_kernel_class(name: &str, def: &TypeDef, mt: MethodType, class: &Ty) -> MethodType {
    if name == "class"
        && instance_member(def).is_some()
        && def.defined_in.to_s() == "::Kernel"
        && *class != Ty::Bot
    {
        with_return(mt, class.clone())
    } else {
        mt
    }
}

impl Hierarchy for EnvHierarchy<'_, '_> {
    fn type_params(&self, name: &TypeName) -> Option<Vec<RbsTypeParam>> {
        let env = self.builder.env;
        match name_kind(name) {
            NameKind::Interface => env
                .interface_decls
                .get(name)
                .map(|e| decl_type_params(&e.decl).to_vec()),
            NameKind::Alias => env
                .type_alias_decls
                .get(name)
                .map(|e| decl_type_params(&e.decl).to_vec()),
            _ => env
                .normalized_module_class_entry(name)
                .and_then(|e| e.type_params().ok().map(|p| p.to_vec())),
        }
    }

    fn expand_alias2(&self, name: &TypeName, args: &[RbsType]) -> Option<RbsType> {
        self.builder.expand_alias2(name, args).ok()
    }

    fn normalize_module_name(&self, name: &TypeName) -> TypeName {
        self.builder.env.normalize_module_name(name)
    }

    fn one_instance_ancestors(&self, name: &TypeName) -> OneAncestors {
        let ab = self.builder.ancestor_builder();
        let r = if name.is_interface() {
            ab.one_interface_ancestors(name)
        } else {
            ab.one_instance_ancestors(name)
        };
        r.map(|a| self.convert_one(&a)).unwrap_or_default()
    }

    fn one_singleton_ancestors(&self, name: &TypeName) -> OneAncestors {
        self.builder
            .ancestor_builder()
            .one_singleton_ancestors(name)
            .map(|a| self.convert_one(&a))
            .unwrap_or_default()
    }

    fn shape(&self, ty: &Ty, config: &BuilderConfig) -> Option<Shape> {
        let shape = self.raw_shape(ty, config)?;
        if ty.free_variables().contains(&FreeVar::SelfType) {
            return Some(shape);
        }
        Some(match config.subst() {
            Some(s) => shape.subst(&s, None),
            None => shape,
        })
    }
}
