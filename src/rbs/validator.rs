//! `RBS::Validator` of the rbs gem 4.3.0: the checks of a type as written
//! (every name declared, every application of the right arity), of a type
//! alias (not recursive through unions, regular, its variance honored), of
//! type parameter bounds (no cycle), and of a class or module alias.
//!
//! It reads an `Environment` through a `DefinitionBuilder`. Steep's
//! signature validator calls it; it reports by returning the gem's error.

use std::cell::OnceCell;

use super::ast::{Decl, Type, TypeKind, TypeName, TypeParam};
use super::builder::DefinitionBuilder;
use super::env::{ConstantLookup, Context, Environment, SingleEntry, decl_type_params};
use super::errors::{Location, RbsError};
use super::resolver::TypeNameResolver;
use super::type_alias_dependency::TypeAliasDependency;
use super::type_alias_regularity::TypeAliasRegularity;
use super::types;
use super::variance::VarianceCalculator;

pub struct Validator<'b, 'e> {
    pub builder: &'b DefinitionBuilder<'e>,
    resolver: TypeNameResolver,
    dependency: OnceCell<TypeAliasDependency>,
    /// The gem memoizes the regularity check only when it succeeds, so a
    /// failure is raised again by every alias that asks.
    regularity: OnceCell<TypeAliasRegularity>,
}

impl<'b, 'e> Validator<'b, 'e> {
    pub fn new(builder: &'b DefinitionBuilder<'e>) -> Validator<'b, 'e> {
        Validator {
            builder,
            resolver: builder.type_name_resolver(),
            dependency: OnceCell::new(),
            regularity: OnceCell::new(),
        }
    }

    fn env(&self) -> &'e Environment {
        self.builder.env
    }

    /// `absolute_type`: every name the resolver knows, written absolute.
    fn absolute_type(&self, t: &Type, context: &Context) -> Type {
        types::map_type_name(t, &mut |n| {
            self.resolver
                .resolve(n, context)
                .unwrap_or_else(|| n.clone())
        })
    }

    /// `DefinitionBuilder#validate_type_name`.
    pub fn validate_type_name(
        &self,
        name: &TypeName,
        location: Option<Location>,
    ) -> Result<(), Box<RbsError>> {
        let absolute = if name.absolute {
            name.clone()
        } else {
            name.absolute()
        };
        // To 4.4 a relative name is one the resolution left unresolved, and the type at the top
        // level with that name is another one.
        let resolved = name.absolute || !super::gem_version::is_4_4();
        if resolved
            && self
                .env()
                .type_name(&self.env().normalize_type_name(&absolute))
        {
            Ok(())
        } else {
            Err(RbsError::NoTypeFound {
                type_name: name.clone(),
                location,
            }
            .into())
        }
    }

    /// `validate_type`: the names a type uses are declared, and each is
    /// applied to as many arguments as it takes.
    pub fn validate_type(&self, t: &Type, context: &Context) -> Result<(), Box<RbsError>> {
        let t = match &t.kind {
            TypeKind::ClassInstance { .. }
            | TypeKind::Interface { .. }
            | TypeKind::Alias { .. } => {
                let t = self.absolute_type(t, context);
                let (TypeKind::ClassInstance { name, args }
                | TypeKind::Interface { name, args }
                | TypeKind::Alias { name, args }) = &t.kind
                else {
                    unreachable!()
                };
                self.validate_type_name(name, types::type_location(&t))?;
                if let Some(normalized) = self.env().normalize_type_name_opt(name) {
                    let params: Vec<TypeParam> = match &t.kind {
                        TypeKind::ClassInstance { .. } => self
                            .env()
                            .class_decls
                            .get(&normalized)
                            .ok_or_else(|| RbsError::Runtime(format!("not a class: {normalized}")))?
                            .type_params()?
                            .to_vec(),
                        TypeKind::Interface { .. } => {
                            single_params(self.env().interface_decls.get(&normalized), &normalized)?
                        }
                        _ => single_params(
                            self.env().type_alias_decls.get(&normalized),
                            &normalized,
                        )?,
                    };
                    super::ancestors::check_type_application(
                        name,
                        args,
                        &params,
                        types::type_location(&t),
                    )?;
                }
                t
            }
            TypeKind::ClassSingleton { .. } => {
                let t = self.absolute_type(t, context);
                self.builder.validate_type_presence(&t)?;
                t
            }
            _ => t.clone(),
        };
        for c in types::each_type(&t) {
            self.validate_type(c, context)?;
        }
        Ok(())
    }

    /// `validate_type_alias`: everything but the body's own names, which
    /// the caller validates afterwards, as the gem yields to it.
    pub fn validate_type_alias(&self, entry: &SingleEntry) -> Result<(), Box<RbsError>> {
        let Decl::TypeAlias {
            name: type_name,
            type_params,
            ty,
            loc,
            ..
        } = entry.decl.as_ref()
        else {
            unreachable!("a type alias entry holds a type alias")
        };
        let env = self.env();
        let dependency = self
            .dependency
            .get_or_init(|| TypeAliasDependency::new(env));
        if dependency.circular_definition(env, type_name) {
            return Err(RbsError::RecursiveTypeAlias {
                alias_names: vec![type_name.clone()],
                location: *loc,
            }
            .into());
        }
        let regularity = match self.regularity.get() {
            Some(r) => r,
            None => {
                let r = TypeAliasRegularity::validate(self.builder)?;
                self.regularity.get_or_init(|| r)
            }
        };
        if let Some(d) = regularity.nonregular(env, type_name) {
            return Err(RbsError::NonregularTypeAlias {
                type_name: d.type_name.clone(),
                nonregular_type: d.nonregular_type.clone(),
                location: *loc,
            }
            .into());
        }
        if !type_params.is_empty() {
            let result = VarianceCalculator { env }.in_type_alias(type_name)?;
            if let Some(set) = result.incompatible(type_params) {
                for param_name in set {
                    let param = type_params
                        .iter()
                        .find(|p| p.name == param_name)
                        .expect("an incompatible parameter is declared");
                    if param.unchecked {
                        continue;
                    }
                    return Err(RbsError::InvalidVarianceAnnotation {
                        type_name: type_name.clone(),
                        param: Box::new(param.clone()),
                        location: types::type_location(ty),
                    }
                    .into());
                }
            }
            // The gem passes the location of the parameter list, which the
            // tree does not keep; the error carries it only for its message.
            self.validate_type_params(type_params, type_name, None, None)?;
        }
        Ok(())
    }

    /// `validate_type_params`: no cycle among the parameters' bounds.
    pub fn validate_type_params(
        &self,
        params: &[TypeParam],
        type_name: &TypeName,
        method_name: Option<&str>,
        location: Option<Location>,
    ) -> Result<(), Box<RbsError>> {
        let names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let sccs = super::tsort::strongly_connected_components(&names, |name| {
            let mut out = Vec::new();
            if let Some(p) = params.iter().find(|p| &p.name == name) {
                for bound in p.upper_bound.iter().chain(p.lower_bound.iter()) {
                    types::free_variables(bound, &mut out);
                }
            }
            out
        });
        for names in sccs {
            if names.len() > 1 {
                return Err(RbsError::CyclicTypeParameterBound {
                    type_name: type_name.clone(),
                    method_name: method_name.map(str::to_string),
                    params: names
                        .iter()
                        .map(|n| params.iter().find(|p| &p.name == n).unwrap().clone())
                        .collect(),
                    location,
                }
                .into());
            }
        }
        Ok(())
    }

    /// `validate_class_alias`: the alias stands for a module of its kind.
    pub fn validate_class_alias(&self, entry: &SingleEntry) -> Result<(), Box<RbsError>> {
        let (new_name, old_name, loc, new_name_loc, old_name_loc, module_alias) =
            match entry.decl.as_ref() {
                Decl::ClassAlias {
                    new_name,
                    old_name,
                    loc,
                    new_name_loc,
                    old_name_loc,
                    ..
                } => (new_name, old_name, loc, new_name_loc, old_name_loc, false),
                Decl::ModuleAlias {
                    new_name,
                    old_name,
                    loc,
                    new_name_loc,
                    old_name_loc,
                    ..
                } => (new_name, old_name, loc, new_name_loc, old_name_loc, true),
                _ => unreachable!("a class alias entry holds a class or module alias"),
            };
        let env = self.env();
        let target = new_name.absolute();
        if env.normalize_module_name_opt(&target).is_none() {
            // The gem tells `nil` (not found) from `false` (a cycle).
            if self.alias_cycles(&target) {
                return Err(RbsError::CyclicClassAliasDefinition {
                    new_name: new_name.clone(),
                    old_name: old_name.clone(),
                    module_alias,
                    location: *loc,
                    new_name_loc: *new_name_loc,
                    old_name_loc: *old_name_loc,
                }
                .into());
            }
            return Err(RbsError::NoTypeFound {
                type_name: old_name.clone(),
                location: Some(*old_name_loc),
            }
            .into());
        }
        // `class_entry` and `module_entry`, not normalized: an alias of the
        // right kind counts as it is.
        let ok = match env.constant_entry(old_name, false) {
            Some(ConstantLookup::Class(e)) => e.is_class != module_alias,
            Some(ConstantLookup::ClassAlias(e)) => e.is_module_alias() == module_alias,
            _ => false,
        };
        if !ok {
            return Err(RbsError::InconsistentClassModuleAlias {
                new_name: new_name.clone(),
                old_name: old_name.clone(),
                module_alias,
                location: *loc,
                old_name_loc: *old_name_loc,
            }
            .into());
        }
        Ok(())
    }

    /// `normalize_module_name?` answers `false`, not `nil`, when the
    /// resolver finds the alias cyclic; `normalize_module_name_opt` folds the two.
    fn alias_cycles(&self, name: &TypeName) -> bool {
        let env = self.env();
        match env.class_alias_decls.get(name).map(|e| e.decl.as_ref()) {
            Some(Decl::ClassAlias { old_name, .. } | Decl::ModuleAlias { old_name, .. })
                if !old_name.absolute =>
            {
                self.resolver.resolve_namespace(name, &None) == super::resolver::NsResult::Cyclic
            }
            _ => false,
        }
    }
}

fn single_params(
    entry: Option<&SingleEntry>,
    name: &TypeName,
) -> Result<Vec<TypeParam>, Box<RbsError>> {
    match entry {
        Some(e) => Ok(decl_type_params(&e.decl).to_vec()),
        None => Err(RbsError::Runtime(format!("key not found: {name}")).into()),
    }
}
