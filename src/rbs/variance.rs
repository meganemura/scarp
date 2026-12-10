//! `RBS::VarianceCalculator` of the rbs gem 4.2.0: in which positions
//! (covariant, contravariant, invariant) a type uses each type variable.
//! The definition builder checks the result against the declared variance
//! of a class's parameters. It reads the parameters' variance from the
//! environment and nothing else.

use super::ast::{Function, MethodType, Type, TypeKind, TypeName, Variance};
use super::env::{Environment, decl_type_params};
use super::errors::RbsError;
use super::types;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Usage {
    Unused,
    Covariant,
    Contravariant,
    Invariant,
}

/// `VarianceCalculator::Result`.
pub struct VarianceResult {
    result: Vec<(String, Usage)>,
}

impl VarianceResult {
    fn new(variables: &[String]) -> VarianceResult {
        let mut result: Vec<(String, Usage)> = Vec::new();
        for v in variables {
            if !result.iter().any(|(n, _)| n == v) {
                result.push((v.clone(), Usage::Unused));
            }
        }
        VarianceResult { result }
    }

    fn slot(&mut self, x: &str) -> Option<&mut Usage> {
        self.result.iter_mut().find(|(n, _)| n == x).map(|(_, u)| u)
    }

    fn mark(&mut self, x: &str, context: Variance) {
        let Some(u) = self.slot(x) else { return };
        *u = match (context, *u) {
            (Variance::Covariant, Usage::Unused) => Usage::Covariant,
            (Variance::Covariant, Usage::Contravariant) => Usage::Invariant,
            (Variance::Contravariant, Usage::Unused) => Usage::Contravariant,
            (Variance::Contravariant, Usage::Covariant) => Usage::Invariant,
            (Variance::Invariant, _) => Usage::Invariant,
            (_, u) => u,
        };
    }

    /// `incompatible?`: the parameters whose annotation the usage breaks,
    /// in the parameters' order, or `None` when there is none.
    pub fn incompatible(&self, params: &[super::ast::TypeParam]) -> Option<Vec<String>> {
        let mut set: Vec<String> = Vec::new();
        for p in params {
            if !self.compatible(&p.name, p.variance) && !set.contains(&p.name) {
                set.push(p.name.clone());
            }
        }
        (!set.is_empty()).then_some(set)
    }

    pub fn includes(&self, name: &str) -> bool {
        self.result.iter().any(|(n, _)| n == name)
    }

    pub fn usage(&self, name: &str) -> Option<Usage> {
        self.result.iter().find(|(n, _)| n == name).map(|(_, u)| *u)
    }

    /// `compatible?`: a variable not in the result is compatible only with
    /// an invariant annotation, as the gem compares `nil` with each.
    pub fn compatible(&self, var: &str, annotation: Variance) -> bool {
        match self.usage(var) {
            Some(Usage::Unused) => true,
            _ if annotation == Variance::Invariant => true,
            Some(Usage::Covariant) => annotation == Variance::Covariant,
            Some(Usage::Contravariant) => annotation == Variance::Contravariant,
            _ => false,
        }
    }
}

fn negate(v: Variance) -> Variance {
    match v {
        Variance::Invariant => Variance::Invariant,
        Variance::Covariant => Variance::Contravariant,
        Variance::Contravariant => Variance::Covariant,
    }
}

pub struct VarianceCalculator<'e> {
    pub env: &'e Environment,
}

impl VarianceCalculator<'_> {
    pub fn in_method_type(
        &self,
        method_type: &MethodType,
        variables: &[String],
    ) -> Result<VarianceResult, Box<RbsError>> {
        let mut result = VarianceResult::new(variables);
        self.function(&method_type.func, &mut result, Variance::Covariant)?;
        if let Some(b) = &method_type.block {
            self.function(&b.func, &mut result, Variance::Contravariant)?;
        }
        Ok(result)
    }

    /// `in_type_alias`: the alias body, read in a covariant position.
    pub fn in_type_alias(&self, name: &TypeName) -> Result<VarianceResult, Box<RbsError>> {
        let entry = self
            .env
            .type_alias_decls
            .get(name)
            .ok_or_else(|| RbsError::Runtime(format!("not an alias: {name}")))?;
        let super::ast::Decl::TypeAlias {
            type_params, ty, ..
        } = entry.decl.as_ref()
        else {
            unreachable!("a type alias entry holds a type alias")
        };
        let variables: Vec<String> = type_params.iter().map(|p| p.name.clone()).collect();
        let mut result = VarianceResult::new(&variables);
        self.ty(ty, &mut result, Variance::Covariant)?;
        Ok(result)
    }

    pub fn in_inherit(
        &self,
        name: &TypeName,
        args: &[Type],
        variables: &[String],
    ) -> Result<VarianceResult, Box<RbsError>> {
        let kind = if name.is_class() {
            TypeKind::ClassInstance {
                name: name.clone(),
                args: args.to_vec(),
            }
        } else {
            TypeKind::Interface {
                name: name.clone(),
                args: args.to_vec(),
            }
        };
        let mut result = VarianceResult::new(variables);
        self.ty(&types::mk(kind), &mut result, Variance::Covariant)?;
        Ok(result)
    }

    fn ty(
        &self,
        t: &Type,
        result: &mut VarianceResult,
        context: Variance,
    ) -> Result<(), Box<RbsError>> {
        match &t.kind {
            TypeKind::Variable(v) => result.mark(v, context),
            TypeKind::ClassInstance { name, args }
            | TypeKind::Interface { name, args }
            | TypeKind::Alias { name, args } => {
                let Some(n) = self.env.normalize_type_name_opt(name) else {
                    return Err(RbsError::NoTypeFound {
                        type_name: name.clone(),
                        location: types::type_location(t),
                    }
                    .into());
                };
                let params = match &t.kind {
                    TypeKind::ClassInstance { .. } => self
                        .env
                        .class_decls
                        .get(&n)
                        .ok_or_else(|| RbsError::Runtime(format!("not a class: {n}")))?
                        .type_params()?
                        .to_vec(),
                    TypeKind::Interface { .. } => decl_type_params(
                        &self
                            .env
                            .interface_decls
                            .get(&n)
                            .ok_or_else(|| RbsError::Runtime(format!("not an interface: {n}")))?
                            .decl,
                    )
                    .to_vec(),
                    _ => decl_type_params(
                        &self
                            .env
                            .type_alias_decls
                            .get(&n)
                            .ok_or_else(|| RbsError::Runtime(format!("not an alias: {n}")))?
                            .decl,
                    )
                    .to_vec(),
                };
                for (i, a) in args.iter().enumerate() {
                    if let Some(p) = params.get(i) {
                        let c = match p.variance {
                            Variance::Invariant => Variance::Invariant,
                            Variance::Covariant => context,
                            Variance::Contravariant => negate(context),
                        };
                        self.ty(a, result, c)?;
                    }
                }
            }
            TypeKind::Proc { func, .. } => self.function(func, result, context)?,
            _ => {
                for c in types::each_type(t) {
                    self.ty(c, result, context)?;
                }
            }
        }
        Ok(())
    }

    fn function(
        &self,
        f: &Function,
        result: &mut VarianceResult,
        context: Variance,
    ) -> Result<(), Box<RbsError>> {
        for p in types::func_each_param(f) {
            self.ty(&p.ty, result, negate(context))?;
        }
        self.ty(f.return_type(), result, context)
    }
}
