//! `RBS::TypeAliasRegularity` of the rbs gem 4.3.0: a generic type alias
//! that refers to itself must pass its own parameters along unchanged
//! (`type t[T] = Array[t[T]]`), so that expanding it ends. An application
//! with other arguments (`type t[T] = t[Array[T]]`) is *non-regular*.
//!
//! It reads the alias declarations of an `Environment` and expands them
//! through a `DefinitionBuilder`; the error it raises is the validator's.

use crate::hashed::HashMap;

use super::ast::{Decl, Type, TypeKind, TypeName};
use super::builder::DefinitionBuilder;
use super::env::{Environment, decl_type_params};
use super::errors::RbsError;
use super::tsort;
use super::types;

/// `TypeAliasRegularity::Diagnostic`.
#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub type_name: TypeName,
    pub nonregular_type: Type,
}

pub struct TypeAliasRegularity {
    diagnostics: HashMap<TypeName, Diagnostic>,
}

impl TypeAliasRegularity {
    /// `TypeAliasRegularity.validate`.
    pub fn validate(builder: &DefinitionBuilder) -> Result<TypeAliasRegularity, Box<RbsError>> {
        let env = builder.env;
        let mut diagnostics: HashMap<TypeName, Diagnostic> = HashMap::default();
        for names in each_mutual_alias_defs(builder)? {
            // The first generic alias of a component is enough: the others
            // are reached from it.
            for name in &names {
                if let Some(t) = build_alias_type(env, name) {
                    let mut seen: HashMap<TypeName, Type> = HashMap::default();
                    validate_alias_type(builder, &t, &names, &mut seen, &mut diagnostics)?;
                    break;
                }
            }
        }
        Ok(TypeAliasRegularity { diagnostics })
    }

    /// `nonregular?`.
    pub fn nonregular(&self, env: &Environment, type_name: &TypeName) -> Option<&Diagnostic> {
        self.diagnostics.get(&env.normalize_type_name(type_name))
    }
}

fn validate_alias_type(
    builder: &DefinitionBuilder,
    alias_type: &Type,
    names: &[TypeName],
    seen: &mut HashMap<TypeName, Type>,
    diagnostics: &mut HashMap<TypeName, Diagnostic>,
) -> Result<(), Box<RbsError>> {
    let TypeKind::Alias { name, args } = &alias_type.kind else {
        return Ok(());
    };
    let Some(alias_name) = builder.env.normalize_type_name_opt(name) else {
        return Ok(());
    };
    if !names.contains(&alias_name) {
        return Ok(());
    }
    if let Some(ex) = seen.get(&alias_name) {
        let TypeKind::Alias { args: ex_args, .. } = &ex.kind else {
            unreachable!("only aliases are kept")
        };
        if !compatible_args(ex_args, args) {
            diagnostics.entry(alias_name).or_insert_with(|| Diagnostic {
                type_name: name.clone(),
                nonregular_type: alias_type.clone(),
            });
        }
        return Ok(());
    }
    seen.insert(name.clone(), alias_type.clone());
    let expanded = builder.expand_alias2(&alias_name, args)?;
    for at in alias_types(&expanded) {
        validate_alias_type(builder, at, names, seen, diagnostics)?;
    }
    Ok(())
}

fn build_alias_type(env: &Environment, name: &TypeName) -> Option<Type> {
    let entry = env.type_alias_decls.get(name)?;
    let params = decl_type_params(&entry.decl);
    if params.is_empty() {
        return None;
    }
    Some(types::mk(TypeKind::Alias {
        name: name.clone(),
        args: params.iter().map(|p| types::var(&p.name)).collect(),
    }))
}

fn compatible_args(args1: &[Type], args2: &[Type]) -> bool {
    args1.len() == args2.len()
        && args1.iter().zip(args2).all(|(t1, t2)| {
            matches!(t1.kind, TypeKind::Any { .. })
                || matches!(t2.kind, TypeKind::Any { .. })
                || types::type_eq(t1, t2)
        })
}

fn each_mutual_alias_defs(
    builder: &DefinitionBuilder,
) -> Result<Vec<Vec<TypeName>>, Box<RbsError>> {
    let env = builder.env;
    let nodes: Vec<TypeName> = env
        .type_alias_decls
        .values()
        .filter_map(|e| match e.decl.as_ref() {
            Decl::TypeAlias { name, .. } => env.normalize_type_name_opt(name),
            _ => None,
        })
        .collect();
    let mut error: Option<Box<RbsError>> = None;
    let sccs = tsort::strongly_connected_components(&nodes, |name| {
        if error.is_some() || !env.type_alias_decls.contains_key(name) {
            return vec![];
        }
        match builder.expand_alias1(name) {
            Ok(t) => alias_types(&t)
                .into_iter()
                .filter_map(|at| match &at.kind {
                    TypeKind::Alias { name, .. } => env.normalize_type_name_opt(name),
                    _ => None,
                })
                .collect(),
            Err(e) => {
                error = Some(e);
                vec![]
            }
        }
    });
    match error {
        Some(e) => Err(e),
        None => Ok(sccs),
    }
}

/// `each_alias_type`: the aliases inside a type, outermost first.
fn alias_types(t: &Type) -> Vec<&Type> {
    let mut out = Vec::new();
    fn walk<'a>(t: &'a Type, out: &mut Vec<&'a Type>) {
        if matches!(t.kind, TypeKind::Alias { .. }) {
            out.push(t);
        }
        for c in types::each_type(t) {
            walk(c, out);
        }
    }
    walk(t, &mut out);
    out
}
