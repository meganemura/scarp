//! `Hierarchy`: what Steep's factory and subtyping check ask the RBS
//! environment and its definition builders. `crate::interface::EnvHierarchy`
//! answers it from the ported environment; this trait is the seam, and each
//! method names the gem or Steep call it stands for, so an
//! implementation answers exactly that.
//!
//! The boundary: the trait speaks in RBS types where the gem does (alias
//! bodies, ancestor arguments, type parameters), and in Steep types only
//! for `shape`, which is Steep's own builder.

use super::shape::{BuilderConfig, MethodOverload, Shape};
use super::ty::Ty;
use crate::rbs::ast::{Type as RbsType, TypeName, TypeParam as RbsTypeParam};

/// One entry of `RBS::DefinitionBuilder::AncestorBuilder::OneAncestors`:
/// `RBS::Definition::Ancestor::Instance` or `::Singleton`.
#[derive(Clone, Debug, PartialEq)]
pub enum Ancestor {
    /// A class, module, or interface (`name.class?` or `name.interface?`)
    /// applied to arguments, which may name the type parameters of the
    /// class whose ancestor this is.
    Instance {
        name: TypeName,
        args: Vec<RbsType>,
    },
    Singleton {
        name: TypeName,
    },
}

/// `OneAncestors`: the direct ancestors of one class, module, or interface.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OneAncestors {
    /// The type parameter names (`params`). `None` for a singleton.
    pub params: Option<Vec<String>>,
    pub super_class: Option<Ancestor>,
    pub self_types: Vec<Ancestor>,
    pub included_modules: Vec<Ancestor>,
    pub included_interfaces: Vec<Ancestor>,
    pub prepended_modules: Vec<Ancestor>,
    pub extended_modules: Vec<Ancestor>,
    pub extended_interfaces: Vec<Ancestor>,
}

pub trait Hierarchy {
    /// The declared type parameters of the class, module, interface, or
    /// type alias `name`, or `None` when there is no such declaration.
    ///
    /// Stands for two lookups that read the same declarations:
    /// - `Factory#normalize_args`: for a class name,
    ///   `env.module_class_entry(name, normalized: true)&.type_params`; for an
    ///   interface name, `env.interface_decls.fetch(name, nil)&.decl.type_params`;
    ///   for an alias name, `env.type_alias_decls.fetch(name, nil)&.decl.type_params`.
    ///   The gem looks a class name up through its normalisation (so a class
    ///   alias, and a relative name, are found); interfaces and aliases by
    ///   the name as it is.
    /// - `Check#check_type_arg`: `definition_builder.build_instance(name)` or
    ///   `build_interface(name)`, then `.type_params_decl`.
    fn type_params(&self, name: &TypeName) -> Option<Vec<RbsTypeParam>>;

    /// How many type parameters `type_params` would answer, without copying them.
    fn type_param_count(&self, name: &TypeName) -> Option<usize> {
        self.type_params(name).map(|ps| ps.len())
    }

    /// Whether no declaration has the name (`Factory#undefined_type_name?`), so the factory
    /// reads it as `untyped`. A hierarchy that lists no declared names answers no.
    fn undefined_type_name(&self, _name: &TypeName) -> bool {
        false
    }

    /// `DefinitionBuilder#build_singleton(name)` where `Factory#instance_type` calls it for
    /// the type parameters: a definition that does not build raises there. A hierarchy
    /// without definitions has nothing to raise.
    fn build_singleton_or_raise(&self, _name: &TypeName) {}

    /// `DefinitionBuilder#expand_alias2(name, args)`: the alias body with
    /// its parameters replaced by `args`. `None` where the gem raises (an
    /// unknown alias, or a wrong argument count).
    fn expand_alias2(&self, name: &TypeName, args: &[RbsType]) -> Option<RbsType>;

    /// `Environment#normalize_module_name(name)`: the class or module a
    /// (possibly aliased) module name stands for, or `name` itself.
    fn normalize_module_name(&self, name: &TypeName) -> TypeName;

    /// `AncestorBuilder#one_instance_ancestors(name)`.
    fn one_instance_ancestors(&self, name: &TypeName) -> OneAncestors;

    /// `AncestorBuilder#one_singleton_ancestors(name)`.
    fn one_singleton_ancestors(&self, name: &TypeName) -> OneAncestors;

    /// `Interface::Builder#shape(ty, config)`: the methods `ty` answers, or
    /// `None` when Steep's builder has no shape for it. The check calls it
    /// with `config.self_type` set to `ty` and the bounds of the type
    /// variables in scope.
    fn shape(&self, ty: &Ty, config: &BuilderConfig) -> Option<Shape>;

    /// The block of a lazy entry of `Interface::Builder#union_shape`: the overloads of each
    /// member's entry joined in turn, or `None` where two have nothing in common. Only the
    /// builder makes lazy entries, so a hierarchy without one is never asked.
    fn join_overloads(&self, _overloadss: Vec<Vec<MethodOverload>>) -> Option<Vec<MethodOverload>> {
        unreachable!("a lazy entry comes only from Interface::Builder#union_shape")
    }
}
