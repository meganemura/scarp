//! Steep's `TypeInference::ConstantEnv` (`constant_env.rb`): the constants
//! one lexical context sees, as Steep types.
//!
//! The boundary: it reads `rbs::resolver::ConstantResolver` and converts
//! each constant's type with the factory; it caches nothing of its own.

use std::collections::HashMap;

use crate::rbs::ast::TypeName;
use crate::rbs::env::Context;
use crate::rbs::errors::RbsError;
use crate::rbs::resolver::{Constant, ConstantEntryRef, ConstantResolver};
use crate::types::{Factory, Ty};

/// `decompose_constant`: the type, the absolute name, and the entry.
pub type Decomposed = (Ty, TypeName, ConstantEntryRef);

type Res<T> = Result<T, Box<RbsError>>;

pub struct ConstantEnv<'a> {
    pub factory: &'a Factory<'a>,
    pub context: Context,
    pub resolver: &'a ConstantResolver<'a>,
}

impl<'a> ConstantEnv<'a> {
    pub fn new(
        factory: &'a Factory<'a>,
        context: Context,
        resolver: &'a ConstantResolver<'a>,
    ) -> ConstantEnv<'a> {
        ConstantEnv {
            factory,
            context,
            resolver,
        }
    }

    fn decompose(&self, c: Option<Constant>) -> Option<Decomposed> {
        c.map(|c| (self.factory.ty(&c.ty), c.name, c.entry))
    }

    /// `resolve(name)`.
    pub fn resolve(&self, name: &str) -> Res<Option<Decomposed>> {
        Ok(self.decompose(self.resolver.resolve(name, &self.context)?))
    }

    /// `toplevel(name)`: `resolver.table.toplevel[name]`. The resolver keeps
    /// that table private, so this reads the constants of the toplevel
    /// context, which are Object's ancestors' constants overlaid by the
    /// toplevel table, and keeps only a constant declared at the top: a
    /// constant of `Object` or of a module it includes is named under that
    /// module, so the filter leaves exactly the toplevel table's entries.
    pub fn toplevel(&self, name: &str) -> Res<Option<Decomposed>> {
        let cs = self.resolver.constants(&None)?.unwrap_or_default();
        let c = cs
            .get(name)
            .filter(|c| c.name.path.is_empty())
            .map(|c| Constant::clone(c));
        Ok(self.decompose(c))
    }

    /// `constants`: every constant the context sees, by name.
    pub fn constants(&self) -> Res<HashMap<String, Decomposed>> {
        let cs = self
            .resolver
            .constants(&self.context)?
            .ok_or_else(|| RbsError::Runtime("Broken context is given".into()))?;
        Ok(cs
            .into_iter()
            .map(|(k, c)| {
                (
                    k.to_string(),
                    (self.factory.ty(&c.ty), c.name.clone(), c.entry.clone()),
                )
            })
            .collect())
    }

    /// `resolve_child(module_name, constant_name)`.
    pub fn resolve_child(&self, module_name: &TypeName, name: &str) -> Res<Option<Decomposed>> {
        Ok(self.decompose(self.resolver.resolve_child(module_name, name)?))
    }

    /// `children(module_name)`.
    pub fn children(&self, module_name: &TypeName) -> Res<HashMap<String, Decomposed>> {
        Ok(self
            .resolver
            .children(module_name)?
            .into_iter()
            .map(|(k, c)| {
                (
                    k.to_string(),
                    (self.factory.ty(&c.ty), c.name.clone(), c.entry.clone()),
                )
            })
            .collect())
    }
}
