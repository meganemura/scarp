//! Steep's `TypeInference::TypeEnvBuilder` (`type_env_builder.rb`): the
//! commands that fill a `TypeEnv` from annotations and declarations when
//! TypeConstruction enters a method, a block, or a module.
//!
//! The boundary: each command reads its source and writes one table of the
//! env. Commands run in order, each on the result of the one before.

use crate::annotation::collection::Collection;
use crate::rbs::ast::Decl;
use crate::rbs::definition::Definition;
use crate::rbs::env::Environment;
use crate::types::{Factory, Ty};

use super::type_env::{Table, TypeEnv};

/// A callback `on_duplicate!` sets: the variable name, its current type,
/// and the annotation's type.
pub type OnDuplicate<'c> = Box<dyn FnMut(&str, &Ty, &Ty) + 'c>;

pub enum Command<'c, 'a> {
    /// `ImportLocalVariableAnnotations`; `merge` is `merge!`.
    ImportLocalVariableAnnotations {
        annotations: &'c Collection<'a>,
        merge: bool,
        on_duplicate: Option<OnDuplicate<'c>>,
    },
    /// `ImportInstanceVariableAnnotations`.
    ImportInstanceVariableAnnotations {
        annotations: &'c Collection<'a>,
        merge: bool,
    },
    /// `ImportGlobalDeclarations`.
    ImportGlobalDeclarations {
        factory: &'c Factory<'a>,
        environment: &'c Environment,
    },
    /// `ImportInstanceVariableDefinition`; a `None` definition leaves the
    /// env as it is.
    ImportInstanceVariableDefinition {
        definition: Option<&'c Definition>,
        factory: &'c Factory<'a>,
    },
    /// `ImportConstantAnnotations`.
    ImportConstantAnnotations { annotations: &'c Collection<'a> },
}

impl<'a> Command<'_, 'a> {
    pub fn call(&mut self, env: TypeEnv<'a>) -> TypeEnv<'a> {
        match self {
            Command::ImportLocalVariableAnnotations {
                annotations,
                merge,
                on_duplicate,
            } => {
                let mut locals = Table::default();
                for (name, annotation_type) in annotations.lvar_types() {
                    if let Some(current) = env.var(&name)
                        && let Some(f) = on_duplicate
                    {
                        f(&name, &current, &annotation_type);
                    }
                    locals.insert(&name, (annotation_type.clone(), Some(annotation_type)));
                }
                if *merge {
                    env.merge_locals(&locals, &Default::default())
                } else {
                    env.update(Some(locals), None, None, None, None)
                }
            }
            Command::ImportInstanceVariableAnnotations { annotations, merge } => {
                let ivars = Table::new(annotations.ivar_types());
                if *merge {
                    env.merge_ivars(&ivars)
                } else {
                    env.update(None, Some(ivars), None, None, None)
                }
            }
            Command::ImportGlobalDeclarations {
                factory,
                environment,
            } => {
                let globals = Table::new(
                    environment
                        .global_decls
                        .iter()
                        .filter_map(|(name, entry)| match entry.decl.as_ref() {
                            Decl::Global { ty, .. } => Some((name.clone(), factory.ty(ty))),
                            _ => None,
                        })
                        .collect(),
                );
                env.update(None, None, Some(globals), None, None)
            }
            Command::ImportInstanceVariableDefinition {
                definition,
                factory,
            } => match definition {
                None => env,
                Some(d) => {
                    let ivars = Table::new(
                        d.instance_variables
                            .iter()
                            .map(|(name, v)| (name.clone(), factory.ty(&v.ty)))
                            .collect(),
                    );
                    env.update(None, Some(ivars), None, None, None)
                }
            },
            Command::ImportConstantAnnotations { annotations } => {
                env.update(None, None, None, Some(annotations.const_types()), None)
            }
        }
    }
}

/// `TypeEnvBuilder.new(*commands).build(type_env)`; `None` commands are
/// dropped, as `compact` drops `nil`.
pub fn build<'a>(commands: Vec<Option<Command<'_, 'a>>>, type_env: TypeEnv<'a>) -> TypeEnv<'a> {
    commands
        .into_iter()
        .flatten()
        .fold(type_env, |env, mut c| c.call(env))
}
