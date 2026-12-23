//! `EnvHierarchy`: the `Hierarchy` Steep's factory, subtyping check, and
//! interface builder read, answered from a resolved RBS environment through
//! the rbs gem's definition builder, ported in `crate::rbs`.
//!
//! The boundary: it maps each trait method to the one gem call its doc
//! names, and holds the shape builder with its caches; it decides nothing
//! about types itself. Where the gem raises, the answer is the trait's
//! "nothing": `None`, or ancestors with no entries.

use super::builder::Builder;
use crate::rbs::ancestors::OneAncestors as RbsOneAncestors;
use crate::rbs::ast::{Type as RbsType, TypeName, TypeParam as RbsTypeParam};
use crate::rbs::builder::DefinitionBuilder;
use crate::rbs::definition::Ancestor as RbsAncestor;
use crate::rbs::env::{Environment, decl_type_params};
use crate::rbs::store::DefinitionStore;
use crate::types::factory::name_kind;
use crate::types::{
    Ancestor, BuilderConfig, Factory, Hierarchy, MethodOverload, NameKind, OneAncestors, Shape, Ty,
};

pub struct EnvHierarchy<'e> {
    pub env: &'e Environment,
    pub definitions: DefinitionBuilder<'e>,
    builder: Builder,
}

impl<'e> EnvHierarchy<'e> {
    /// `implicitly_returns_nil` is the Steepfile's setting; Steep's own
    /// default is `true`.
    pub fn new(env: &'e Environment, implicitly_returns_nil: bool) -> EnvHierarchy<'e> {
        EnvHierarchy::shared(env, None, implicitly_returns_nil)
    }

    /// A hierarchy whose definitions read and add to `store`, which holds what is built of
    /// `env`; its shapes and caches are its own.
    pub fn shared(
        env: &'e Environment,
        store: Option<&'e DefinitionStore>,
        implicitly_returns_nil: bool,
    ) -> EnvHierarchy<'e> {
        EnvHierarchy {
            env,
            definitions: DefinitionBuilder::shared(env, store),
            builder: Builder::new(implicitly_returns_nil),
        }
    }

    pub fn factory(&self) -> Factory<'_> {
        Factory::new(self)
    }

    pub fn builder(&self) -> &Builder {
        &self.builder
    }
}

fn ancestor(a: &RbsAncestor) -> Ancestor {
    match a {
        RbsAncestor::Instance { name, args, .. } => Ancestor::Instance {
            name: name.clone(),
            args: args.clone(),
        },
        RbsAncestor::Singleton { name, .. } => Ancestor::Singleton { name: name.clone() },
    }
}

fn one_ancestors(a: &RbsOneAncestors) -> OneAncestors {
    let list = |l: &Option<Vec<RbsAncestor>>| -> Vec<Ancestor> {
        l.iter().flatten().map(ancestor).collect()
    };
    OneAncestors {
        params: a.params.clone(),
        super_class: a.super_class.as_ref().map(ancestor),
        self_types: list(&a.self_types),
        included_modules: list(&a.included_modules),
        included_interfaces: list(&a.included_interfaces),
        prepended_modules: list(&a.prepended_modules),
        extended_modules: list(&a.extended_modules),
        extended_interfaces: list(&a.extended_interfaces),
    }
}

impl Hierarchy for EnvHierarchy<'_> {
    // Keep the RBS error and its location intact until the caller knows whether
    // to report a Ruby node error or a signature diagnostic.
    fn build_singleton_or_raise(&self, name: &TypeName) {
        if let Err(e) = self.definitions.build_singleton(name) {
            std::panic::resume_unwind(e);
        }
    }

    fn undefined_type_name(&self, name: &TypeName) -> bool {
        !self.env.type_name(name)
    }

    fn type_params(&self, name: &TypeName) -> Option<Vec<RbsTypeParam>> {
        match name_kind(name) {
            NameKind::Instance => self
                .env
                .normalized_module_class_entry(name)?
                .type_params()
                .ok()
                .map(<[RbsTypeParam]>::to_vec),
            NameKind::Interface => {
                Some(decl_type_params(&self.env.interface_decls.get(name)?.decl).to_vec())
            }
            NameKind::Alias => {
                Some(decl_type_params(&self.env.type_alias_decls.get(name)?.decl).to_vec())
            }
            NameKind::Singleton => None,
        }
    }

    fn type_param_count(&self, name: &TypeName) -> Option<usize> {
        match name_kind(name) {
            NameKind::Instance => self
                .env
                .normalized_module_class_entry(name)?
                .type_params()
                .ok()
                .map(<[RbsTypeParam]>::len),
            NameKind::Interface => {
                Some(decl_type_params(&self.env.interface_decls.get(name)?.decl).len())
            }
            NameKind::Alias => {
                Some(decl_type_params(&self.env.type_alias_decls.get(name)?.decl).len())
            }
            NameKind::Singleton => None,
        }
    }

    fn expand_alias2(&self, name: &TypeName, args: &[RbsType]) -> Option<RbsType> {
        self.definitions.expand_alias2(name, args).ok()
    }

    fn normalize_module_name(&self, name: &TypeName) -> TypeName {
        self.env.normalize_module_name(name)
    }

    fn one_instance_ancestors(&self, name: &TypeName) -> OneAncestors {
        self.definitions
            .ancestor_builder()
            .one_instance_ancestors(name)
            .map(|a| one_ancestors(&a))
            .unwrap_or_default()
    }

    fn one_singleton_ancestors(&self, name: &TypeName) -> OneAncestors {
        self.definitions
            .ancestor_builder()
            .one_singleton_ancestors(name)
            .map(|a| one_ancestors(&a))
            .unwrap_or_default()
    }

    /// Where a definition does not build, Steep's builder raises, and the exception leaves the
    /// subtyping check or the logic interpreter for the `synthesize` that asked; so does this.
    fn shape(&self, ty: &Ty, config: &BuilderConfig) -> Option<Shape> {
        let shape = self.builder.shape(self, ty, config);
        if shape.is_none()
            && let Some(e) = self.builder.shape_error(self, ty, config)
        {
            std::panic::resume_unwind(e);
        }
        shape
    }

    fn join_overloads(&self, overloadss: Vec<Vec<MethodOverload>>) -> Option<Vec<MethodOverload>> {
        self.builder.join_lazily(self, overloadss)
    }
}
