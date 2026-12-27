//! `Steep::Signature::Validator`: the checks Steep runs on the declarations
//! of a signature file as they are written, and on the classes and interfaces
//! they define, on top of the rbs gem's own (`rbs::validator`): type applications
//! against parameter bounds, module self types, instance variables against
//! their parents, class variables, parameter defaults, and deprecated names.
//!
//! The boundary: it reads definitions through a `DefinitionBuilder` and
//! checks subtyping through a `Check`; it collects diagnostics and leaves
//! choosing which belong to which file to the caller.

use crate::hashed::HashSet;
use std::sync::Arc;

use crate::diagnostic::signature::{
    Kind, SignatureDiagnostic, from_rbs_error, result_detail_lines,
};
use crate::rbs::ancestors::check_type_application;
use crate::rbs::ast::{
    Annotation, Decl, Loc, Member, MethodKind, MethodType, MixinKind, Type as RbsType, TypeKind,
    TypeName, TypeParam as RbsTypeParam,
};
use crate::rbs::builder::DefinitionBuilder;
use crate::rbs::definition::{Ancestor, Definition};
use crate::rbs::env::{Environment, decl_members};
use crate::rbs::errors::RbsError;
use crate::rbs::types;
use crate::rbs::validator::Validator as RbsValidator;
use crate::types::subtyping::{Check, Constraints, Relation, Res};
use crate::types::{Substitution, Ty};

type Rescued = Result<(), Box<RbsError>>;

/// `[self_type, class_type, instance_type]` of `push_context`.
type Context = (Option<Ty>, Option<Ty>, Option<Ty>);

pub struct Validator<'c, 'h, 'b, 'e> {
    checker: &'c mut Check<'h>,
    builder: &'b DefinitionBuilder<'e>,
    rbs: RbsValidator<'b, 'e>,
    errors: Vec<SignatureDiagnostic>,
    error_keys: HashSet<(&'static str, u32, usize, usize)>,
    context: Vec<Context>,
    validated_definitions: HashSet<TypeName>,
}

impl<'c, 'h, 'b, 'e> Validator<'c, 'h, 'b, 'e> {
    pub fn new(checker: &'c mut Check<'h>, builder: &'b DefinitionBuilder<'e>) -> Self {
        Validator {
            checker,
            builder,
            rbs: RbsValidator::new(builder),
            errors: Vec::new(),
            error_keys: HashSet::default(),
            context: Vec::new(),
            validated_definitions: HashSet::default(),
        }
    }

    pub fn errors(&self) -> &[SignatureDiagnostic] {
        &self.errors
    }

    fn env(&self) -> &'e Environment {
        self.builder.env
    }

    fn ty(&self, t: &RbsType) -> Ty {
        self.checker.factory.ty(t)
    }

    fn type_opt(&self, t: Option<&RbsType>) -> Option<Ty> {
        self.checker.factory.type_opt(t)
    }

    fn latest_context(&self) -> Context {
        self.context.last().cloned().unwrap_or((None, None, None))
    }

    /// `checker.check` with no constraints. Steep may pass no self type,
    /// which it only reads for a relation on `self`; `self` stands in.
    fn check(&mut self, relation: Relation<Ty>, context: Context) -> Res {
        let mut constraints = Constraints::empty();
        self.checker.check(
            relation,
            &mut constraints,
            context.0.unwrap_or(Ty::SelfType),
            context.2,
            context.1,
        )
    }

    fn bounds_of(&self, params: &[RbsTypeParam]) -> Vec<(String, Option<Ty>)> {
        params
            .iter()
            .map(|p| (p.name.clone(), self.type_opt(p.upper_bound.as_ref())))
            .collect()
    }

    /// Adds an error unless one of its kind is at its place already: the definition finds a
    /// name that the declaration reports too.
    fn push_error(&mut self, error: SignatureDiagnostic) {
        if let Some(l) = error.location
            && !self
                .error_keys
                .insert((error.error_name(), l.file, l.start, l.end))
        {
            return;
        }
        self.errors.push(error);
    }

    /// `rescue_validation_errors`: an RBS error ends `validate` and is reported. A shape built
    /// during subtyping raises one through the hierarchy, past the check that asked for it.
    fn rescue_validation_errors(&mut self, validate: impl FnOnce(&mut Self) -> Rescued) {
        if let Err(e) = self.rescued(validate) {
            self.push_rbs_error(&e);
        }
    }

    /// `rescue_definition_errors`: the declarations report a type name nothing declares and a
    /// wrong application, at their own places.
    fn rescue_definition_errors(&mut self, validate: impl FnOnce(&mut Self) -> Rescued) {
        if let Err(e) = self.rescued(validate)
            && !matches!(
                *e,
                RbsError::NoTypeFound { .. } | RbsError::InvalidTypeApplication { .. }
            )
        {
            self.push_rbs_error(&e);
        }
    }

    fn rescued(&mut self, validate: impl FnOnce(&mut Self) -> Rescued) -> Rescued {
        let contexts = self.context.len();
        let bounds = self.checker.bounds_len();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| validate(self)));
        result.unwrap_or_else(|payload| {
            let error = match payload.downcast::<RbsError>() {
                Ok(error) => error,
                Err(other) => std::panic::resume_unwind(other),
            };
            self.context.truncate(contexts);
            self.checker.leave_unfinished(bounds);
            Err(error)
        })
    }

    fn push_rbs_error(&mut self, e: &RbsError) {
        if let RbsError::NonregularTypeAlias {
            type_name,
            nonregular_type,
            location,
        } = e
        {
            let nonregular_type = self.ty(nonregular_type).to_string();
            self.push_error(SignatureDiagnostic::new(
                Kind::NonregularTypeAlias {
                    type_name: type_name.clone(),
                    nonregular_type,
                },
                Some(*location),
            ));
        } else if let Some(d) = from_rbs_error(e) {
            self.push_error(d);
        }
    }

    // ---- types -----------------------------------------------------------

    fn validate_type_application_constraints(
        &mut self,
        type_name: &TypeName,
        type_params: &[RbsTypeParam],
        type_args: &[RbsType],
        location: Option<Loc>,
    ) {
        if type_params.len() != type_args.len() {
            return;
        }
        let names: Vec<String> = type_params.iter().map(|p| p.name.clone()).collect();
        let args: Vec<Ty> = type_args.iter().map(|t| self.ty(t)).collect();
        let subst = Substitution::build(&names, Some(args), None, None, None);
        for (param, arg) in type_params.iter().zip(type_args) {
            let Some(ub) = &param.upper_bound else {
                continue;
            };
            let upper_bound = self.ty(ub).subst(&subst);
            let arg_type = self.ty(arg);
            let context = self.latest_context();
            let result = self.check(
                Relation::new(arg_type.clone(), upper_bound.clone()),
                context,
            );
            if result.failure() {
                self.push_error(SignatureDiagnostic::new(
                    Kind::UnsatisfiableTypeApplication {
                        type_name: type_name.clone(),
                        type_arg: arg_type.to_string(),
                        upper_bound: upper_bound.to_string(),
                        detail: result_detail_lines(&result),
                    },
                    location,
                ));
            }
        }
    }

    fn validate_type_application(&mut self, t: &RbsType) -> Rescued {
        let (name, params, args) = match &t.kind {
            TypeKind::ClassInstance { name, args } => (
                name.clone(),
                self.builder.build_instance(name)?.type_params.clone(),
                args,
            ),
            TypeKind::Interface { name, args } => (
                name.clone(),
                self.builder.build_interface(name)?.type_params.clone(),
                args,
            ),
            TypeKind::Alias { name, args } => {
                let Some(n) = self.env().normalize_type_name_opt(name) else {
                    return Ok(());
                };
                let entry = self
                    .env()
                    .type_alias_decls
                    .get(&n)
                    .ok_or_else(|| RbsError::Runtime(format!("key not found: {n}")))?;
                (
                    n,
                    crate::rbs::env::decl_type_params(&entry.decl).to_vec(),
                    args,
                )
            }
            _ => return Ok(()),
        };
        if !params.is_empty() && !args.is_empty() {
            self.validate_type_application_constraints(
                &name,
                &params,
                args,
                types::type_location(t),
            );
        }
        Ok(())
    }

    pub fn validate_type(&mut self, t: &RbsType) -> Rescued {
        // The environment keeps a name it does not resolve as it is written. The gem's
        // validator would look for it at the top level, where it may be another type.
        let mut unresolved = Vec::new();
        unresolved_types(t, &mut unresolved);
        if !unresolved.is_empty() {
            for (name, location) in unresolved {
                self.push_error(SignatureDiagnostic::new(
                    Kind::UnknownTypeName { name },
                    location,
                ));
            }
            return Ok(());
        }
        self.rbs.validate_type(t, &None)?;
        self.validate_type_0(t)
    }

    fn validate_type_0(&mut self, t: &RbsType) -> Rescued {
        self.validate_type_application(t)?;
        if let TypeKind::ClassInstance { name, .. }
        | TypeKind::Interface { name, .. }
        | TypeKind::ClassSingleton { name, .. }
        | TypeKind::Alias { name, .. } = &t.kind
            && let Some(loc) = types::type_location(t)
        {
            let loc = type_name_location(self.env(), t, loc);
            self.validate_type_name_deprecation(name, loc);
        }
        for c in types::each_type(t) {
            self.validate_type_0(c)?;
        }
        Ok(())
    }

    fn validate_type_name_deprecation(&mut self, type_name: &TypeName, location: Loc) {
        if let Some(message) = deprecated_type_name(type_name, self.env()) {
            self.push_error(SignatureDiagnostic::new(
                Kind::DeprecatedTypeName {
                    type_name: type_name.clone(),
                    message,
                },
                Some(location),
            ));
        }
    }

    // ---- definitions -------------------------------------------------------

    fn ancestor_to_type(&self, a: &Ancestor) -> Option<Ty> {
        match a {
            Ancestor::Instance { name, args, .. } => {
                let args: Vec<Ty> = args.iter().map(|t| self.ty(t)).collect();
                if name.is_interface() {
                    Some(Ty::interface(name.clone(), args))
                } else if name.is_class() {
                    Some(Ty::instance(name.clone(), args))
                } else {
                    None
                }
            }
            Ancestor::Singleton { name, .. } => Some(Ty::singleton(name.clone())),
        }
    }

    fn mixin_constraints(
        &self,
        definition: &Definition,
        mixins: &[Ancestor],
        immediate_self_types: Option<&Vec<Ancestor>>,
    ) -> Result<Vec<(Relation<Ty>, Ancestor)>, Box<RbsError>> {
        let mut relations = Vec::new();
        let mut self_type = self.ty(&definition.self_type);
        if let Some(sts) = immediate_self_types
            && !sts.is_empty()
        {
            let mut tys: Vec<Ty> = sts
                .iter()
                .filter_map(|a| self.ancestor_to_type(a))
                .collect();
            tys.push(self_type);
            self_type = Ty::intersection(tys);
        }
        for ancestor in mixins {
            let Ancestor::Instance { name, args, .. } = ancestor else {
                continue;
            };
            let args: Vec<Ty> = args.iter().map(|t| self.ty(t)).collect();
            let aa = self
                .builder
                .ancestor_builder()
                .one_instance_ancestors(name)?;
            let params = aa.params.clone().unwrap_or_default();
            for st in aa.self_types.iter().flatten() {
                // Steep raises on a count mismatch; the ancestor builder
                // has already checked the application.
                if params.len() != args.len() {
                    continue;
                }
                let s = Substitution::build(&params, Some(args.clone()), None, None, None);
                if let Some(t) = self.ancestor_to_type(st) {
                    relations.push((
                        Relation::new(self_type.clone(), t.subst(&s)),
                        ancestor.clone(),
                    ));
                }
            }
        }
        Ok(relations)
    }

    fn check_mixin_constraints(
        &mut self,
        name: &TypeName,
        relations: Vec<(Relation<Ty>, Ancestor)>,
    ) {
        for (relation, ancestor) in relations {
            let context = (Some(Ty::SelfType), Some(Ty::Class), Some(Ty::Instance));
            let result = self.check(relation, context);
            if result.failure() {
                let location = ancestor.source().and_then(|s| s.location());
                self.push_error(SignatureDiagnostic::new(
                    Kind::ModuleSelfTypeError {
                        name: name.clone(),
                        relation: result.relation().to_string(),
                        detail: result_detail_lines(&result),
                    },
                    location,
                ));
            }
        }
    }

    fn validate_type_params(&mut self, type_params: &[RbsTypeParam]) -> Rescued {
        for p in type_param_default_errors(type_params) {
            let location = p.default_type.as_ref().and_then(types::type_location);
            self.push_error(SignatureDiagnostic::new(
                Kind::TypeParamDefaultReferenceError {
                    param_name: p.name.clone(),
                },
                location,
            ));
        }
        let bounds = self.bounds_of(type_params);
        self.checker.push_bounds(bounds);
        let r = self.validate_type_params_in_bounds(type_params);
        self.checker.pop_bounds();
        r
    }

    fn validate_type_params_in_bounds(&mut self, type_params: &[RbsTypeParam]) -> Rescued {
        for tp in type_params {
            let param = self.checker.factory.type_param(tp);
            if let Some(ub) = &tp.upper_bound {
                self.validate_type(ub)?;
            }
            if let Some(d) = &tp.default_type {
                self.validate_type(d)?;
            }
            let (Some(default_type), Some(upper_bound)) = (param.default_type, param.upper_bound)
            else {
                continue;
            };
            let result = self.check(Relation::new(default_type, upper_bound), (None, None, None));
            if result.failure() {
                self.push_error(SignatureDiagnostic::new(
                    Kind::UnsatisfiableGenericsDefaultType {
                        param_name: tp.name.clone(),
                        relation: result.relation().to_string(),
                        detail: result_detail_lines(&result),
                    },
                    tp.default_type.as_ref().and_then(types::type_location),
                ));
            }
        }
        Ok(())
    }

    /// The instance variables a definition redeclares must keep the type
    /// of the declaration they override, both ways.
    fn validate_parent_variables(&mut self, definition: &Definition, context: Context) {
        for var in definition.instance_variables.values() {
            let Some(parent) = &var.parent_variable else {
                continue;
            };
            let var_type = self.ty(&var.ty);
            let parent_type = self.ty(&parent.ty);
            let relation = Relation::new(var_type.clone(), parent_type.clone());
            let r1 = self.check(relation.clone(), context.clone());
            let r2 = self.check(relation.flip(), context.clone());
            if !(r1.success() && r2.success()) {
                self.push_error(SignatureDiagnostic::new(
                    Kind::InstanceVariableTypeError {
                        var_type: var_type.to_string(),
                        parent_type: parent_type.to_string(),
                    },
                    types::type_location(&var.ty),
                ));
            }
        }
    }

    // ---- declarations ------------------------------------------------------

    /// `validate_source`: the declarations of one file, in order.
    pub fn validate_source(&mut self, decls: &[Arc<Decl>]) {
        for d in decls {
            self.validate_decl(d, None);
        }
    }

    fn validate_decl(&mut self, decl: &Decl, outer: Option<&TypeName>) {
        match decl {
            Decl::Class { name, members, .. } | Decl::Module { name, members, .. } => {
                self.validate_class_decl(decl);
                self.validate_class_definition(name);
                for m in members {
                    if let Member::Decl(nested) = m {
                        self.validate_decl(nested, Some(name));
                    }
                }
            }
            Decl::Interface {
                name,
                type_params,
                members,
                loc,
                ..
            } => {
                self.validate_interface_decl(name, type_params, members, *loc);
                if self.validated_definitions.insert(name.clone()) {
                    self.rescue_definition_errors(|v| v.builder.build_interface(name).map(|_| ()));
                }
            }
            Decl::TypeAlias { .. } => self.validate_type_alias_decl(decl, outer),
            Decl::Constant { name, ty, loc, .. } => self.rescue_validation_errors(|v| {
                v.builder.ensure_namespace(&name.namespace(), *loc)?;
                v.validate_type(ty)
            }),
            Decl::Global { ty, .. } => self.rescue_validation_errors(|v| v.validate_type(ty)),
            Decl::ClassAlias { new_name, .. } | Decl::ModuleAlias { new_name, .. } => {
                self.validate_class_alias_decl(new_name, decl)
            }
        }
    }

    /// `f` with the `self`, `class`, and `instance` types of a declaration.
    fn in_context<R>(&mut self, context: Context, f: impl FnOnce(&mut Self) -> R) -> R {
        self.context.push(context);
        let r = f(self);
        self.context.pop();
        r
    }

    /// `f` with the upper bounds of `params`.
    fn in_bounds<R>(&mut self, params: &[RbsTypeParam], f: impl FnOnce(&mut Self) -> R) -> R {
        let bounds = self.bounds_of(params);
        self.checker.push_bounds(bounds);
        let r = f(self);
        self.checker.pop_bounds();
        r
    }

    /// The three types inside an instance of the class or module `name`.
    fn instance_context(name: &TypeName, params: &[RbsTypeParam]) -> Context {
        let args = params.iter().map(|p| Ty::var(&p.name)).collect();
        let any = vec![Ty::Any; params.len()];
        (
            Some(Ty::instance(name.clone(), args)),
            Some(Ty::singleton(name.clone())),
            Some(Ty::instance(name.clone(), any)),
        )
    }

    /// The three types inside the class object of `name`.
    fn singleton_context(name: &TypeName, params: &[RbsTypeParam]) -> Context {
        let (_, class_type, instance_type) = Self::instance_context(name, params);
        (class_type.clone(), class_type, instance_type)
    }

    fn validate_method_type(&mut self, method_type: &MethodType) -> Rescued {
        self.in_bounds(&method_type.type_params, |v| {
            types::method_type_each_type(method_type)
                .into_iter()
                .try_for_each(|t| v.validate_type(t))
        })
    }

    /// `validate_ancestor`: a superclass, a self type, or a mixin as it is written. A name
    /// nothing declares is left to the definition, which reports it.
    fn validate_ancestor(&mut self, name: &TypeName, args: &[RbsType], location: Loc) -> Rescued {
        self.validate_type_name_deprecation(name, location);
        let params = if name.is_class() {
            let Some(name) = self.env().normalize_module_name_opt(name) else {
                return Ok(());
            };
            self.builder.build_instance(&name)?.type_params.clone()
        } else if name.is_interface() && self.env().interface_decls.contains_key(name) {
            self.builder.build_interface(name)?.type_params.clone()
        } else {
            return Ok(());
        };
        check_type_application(name, args, &params, Some(location))?;
        if !args.is_empty() {
            self.validate_type_application_constraints(name, &params, args, Some(location));
            for arg in args {
                self.validate_type(arg)?;
            }
        }
        Ok(())
    }

    fn validate_class_decl(&mut self, decl: &Decl) {
        let (Decl::Class {
            name,
            type_params,
            members,
            annotations,
            loc,
            name_loc,
            ..
        }
        | Decl::Module {
            name,
            type_params,
            members,
            annotations,
            loc,
            name_loc,
            ..
        }) = decl
        else {
            return;
        };
        self.rescue_validation_errors(|v| {
            v.builder.ensure_namespace(&name.namespace(), *loc)?;
            if deprecated_annotation(annotations).is_none() {
                v.validate_type_name_deprecation(name, *name_loc);
            }
            v.validate_type_params(type_params)
        });
        self.in_context(Self::instance_context(name, type_params), |v| {
            v.in_bounds(type_params, |v| {
                match decl {
                    Decl::Class {
                        super_class: Some(s),
                        ..
                    } => {
                        v.rescue_validation_errors(|v| v.validate_ancestor(&s.name, &s.args, s.loc))
                    }
                    Decl::Module { self_types, .. } => {
                        for s in self_types {
                            v.rescue_validation_errors(|v| {
                                if s.singleton {
                                    // The definition reports an unknown class.
                                    v.validate_type_name_deprecation(&s.name, s.loc);
                                    Ok(())
                                } else {
                                    v.validate_ancestor(&s.name, &s.args, s.loc)
                                }
                            });
                        }
                    }
                    _ => {}
                }
                let class_side = Self::singleton_context(name, type_params);
                for member in members {
                    v.rescue_validation_errors(|v| v.validate_member(member, &class_side));
                }
            })
        });
    }

    fn validate_member(&mut self, member: &Member, class_side: &Context) -> Rescued {
        match member {
            Member::MethodDefinition {
                kind, overloads, ..
            } => {
                for o in overloads {
                    if *kind != MethodKind::Singleton {
                        self.validate_method_type(&o.method_type)?;
                    }
                    if *kind != MethodKind::Instance {
                        self.in_context(class_side.clone(), |v| {
                            v.validate_method_type(&o.method_type)
                        })?;
                    }
                }
                Ok(())
            }
            Member::Attribute {
                kind: MethodKind::Singleton,
                ty,
                ..
            } => self.in_context(class_side.clone(), |v| v.validate_type(ty)),
            Member::Attribute { ty, .. } => self.validate_type(ty),
            Member::InstanceVariable { ty, .. } | Member::ClassVariable { ty, .. } => {
                self.validate_type(ty)
            }
            Member::ClassInstanceVariable { ty, .. } => {
                self.in_context(class_side.clone(), |v| v.validate_type(ty))
            }
            Member::Mixin {
                kind: MixinKind::Extend,
                name,
                args,
                loc,
                ..
            } => self.in_context(class_side.clone(), |v| {
                v.validate_ancestor(name, args, *loc)
            }),
            Member::Mixin {
                name, args, loc, ..
            } => self.validate_ancestor(name, args, *loc),
            Member::Public(_) | Member::Private(_) | Member::Alias { .. } | Member::Decl(_) => {
                Ok(())
            }
        }
    }

    /// `validate_class_definition`: what only the whole class shows, once however many
    /// declarations it has.
    fn validate_class_definition(&mut self, name: &TypeName) {
        if !self.validated_definitions.insert(name.clone()) {
            return;
        }
        self.rescue_definition_errors(|v| {
            let definition = v.builder.build_instance(name)?;
            let params = &definition.type_params;
            v.in_context(Self::instance_context(name, params), |v| {
                v.in_bounds(params, |v| v.validate_instance_side(name, &definition))
            })?;
            let definition = v.builder.build_singleton(name)?;
            let context = Self::singleton_context(name, &definition.type_params);
            v.in_context(context, |v| v.validate_singleton_side(name, &definition))
        });
    }

    fn validate_instance_side(&mut self, name: &TypeName, definition: &Definition) -> Rescued {
        self.validate_parent_variables(definition, (None, None, None));
        let ancestors = self
            .builder
            .ancestor_builder()
            .one_instance_ancestors(name)?;
        let relations = self.mixin_constraints(
            definition,
            ancestors.included_modules.as_deref().unwrap_or(&[]),
            ancestors.self_types.as_ref(),
        )?;
        self.check_mixin_constraints(name, relations);
        Ok(())
    }

    fn validate_singleton_side(&mut self, name: &TypeName, definition: &Definition) -> Rescued {
        self.validate_parent_variables(
            definition,
            (Some(Ty::SelfType), Some(Ty::Class), Some(Ty::Instance)),
        );
        let entry = self
            .env()
            .class_decls
            .get(&definition.type_name)
            .ok_or_else(|| RbsError::Runtime(format!("key not found: {name}")))?;
        for (var_name, var) in definition.class_variables.iter() {
            if var.declared_in != definition.type_name {
                continue;
            }
            let Some(parent) = &var.parent_variable else {
                continue;
            };
            if var.declared_in == parent.declared_in {
                continue;
            }
            let member = entry.decls.iter().find_map(|d| {
                decl_members(&d.decl).iter().find_map(|m| match m {
                    Member::ClassVariable { name, loc, .. } if name == var_name => Some(*loc),
                    _ => None,
                })
            });
            if let Some(loc) = member {
                // The member starts with its name.
                let name_loc = Loc {
                    end: loc.start + var_name.len(),
                    ..loc
                };
                self.push_error(SignatureDiagnostic::new(
                    Kind::ClassVariableDuplicationError {
                        class_name: definition.type_name.clone(),
                        other_class_name: parent.declared_in.clone(),
                        variable_name: var_name.clone(),
                    },
                    Some(name_loc),
                ));
            }
        }
        let ancestors = self
            .builder
            .ancestor_builder()
            .one_singleton_ancestors(name)?;
        let relations = self.mixin_constraints(
            definition,
            ancestors.extended_modules.as_deref().unwrap_or(&[]),
            ancestors.self_types.as_ref(),
        )?;
        self.check_mixin_constraints(name, relations);
        Ok(())
    }

    fn validate_interface_decl(
        &mut self,
        name: &TypeName,
        type_params: &[RbsTypeParam],
        members: &[Member],
        loc: Loc,
    ) {
        self.rescue_validation_errors(|v| {
            v.builder.ensure_namespace(&name.namespace(), loc)?;
            v.validate_type_params(type_params)
        });
        let args = type_params.iter().map(|p| Ty::var(&p.name)).collect();
        let self_type = Ty::interface(name.clone(), args);
        self.in_context((Some(self_type), None, None), |v| {
            v.in_bounds(type_params, |v| {
                for member in members {
                    v.rescue_validation_errors(|v| match member {
                        Member::MethodDefinition { overloads, .. } => overloads
                            .iter()
                            .try_for_each(|o| v.validate_method_type(&o.method_type)),
                        Member::Mixin {
                            kind: MixinKind::Include,
                            name,
                            args,
                            loc,
                            ..
                        } => v.validate_ancestor(name, args, *loc),
                        _ => Ok(()),
                    });
                }
            })
        });
    }

    fn validate_type_alias_decl(&mut self, decl: &Decl, outer: Option<&TypeName>) {
        let Decl::TypeAlias {
            name,
            type_params,
            ty,
            name_loc,
            ..
        } = decl
        else {
            return;
        };
        let context = outer
            .and_then(|outer| self.env().normalized_module_class_entry(outer))
            .map(|entry| {
                let params = entry.type_params().unwrap_or_default();
                let (_, class_type, instance_type) = Self::instance_context(&entry.name, params);
                (None, class_type, instance_type)
            });
        self.in_context(context.unwrap_or((None, None, None)), |v| {
            v.rescue_validation_errors(|v| {
                if let Some(outer) = name.namespace().to_type_name() {
                    v.rbs.validate_type_name(&outer, Some(*name_loc))?;
                }
                v.validate_type_params(type_params)?;
                let entry = v
                    .env()
                    .type_alias_decls
                    .get(name)
                    .ok_or_else(|| RbsError::Runtime(format!("key not found: {name}")))?;
                v.rbs.validate_type_alias(entry)?;
                v.in_bounds(type_params, |v| v.validate_type(ty))
            })
        });
    }

    fn validate_class_alias_decl(&mut self, new_name: &TypeName, decl: &Decl) {
        self.rescue_validation_errors(|v| {
            let entry = v
                .env()
                .class_alias_decls
                .get(new_name)
                .ok_or_else(|| RbsError::Runtime(format!("key not found: {new_name}")))?;
            v.rbs.validate_class_alias(entry)?;
            if let Decl::ClassAlias {
                old_name,
                old_name_loc,
                ..
            }
            | Decl::ModuleAlias {
                old_name,
                old_name_loc,
                ..
            } = decl
            {
                v.validate_type_name_deprecation(old_name, *old_name_loc);
            }
            Ok(())
        });
    }
}

/// `unresolved_types`: the type and the ones in it whose name is not absolute.
fn unresolved_types(t: &RbsType, out: &mut Vec<(TypeName, Option<Loc>)>) {
    if let TypeKind::ClassInstance { name, .. }
    | TypeKind::ClassSingleton { name, .. }
    | TypeKind::Interface { name, .. }
    | TypeKind::Alias { name, .. } = &t.kind
        && !name.absolute
    {
        out.push((name.clone(), types::type_location(t)));
    }
    for c in types::each_type(t) {
        unresolved_types(c, out);
    }
}

/// `RBS::AST::TypeParam.validate`: the parameters whose default names an
/// optional parameter.
fn type_param_default_errors(params: &[RbsTypeParam]) -> Vec<&RbsTypeParam> {
    let optional: Vec<&String> = params
        .iter()
        .filter(|p| p.default_type.is_some())
        .map(|p| &p.name)
        .collect();
    params
        .iter()
        .filter(|p| {
            p.default_type.as_ref().is_some_and(|d| {
                let mut fvs = Vec::new();
                types::free_variables(d, &mut fvs);
                optional.iter().any(|n| fvs.contains(n))
            })
        })
        .collect()
}

/// The `:name` child of a type's location: the name as written, which the
/// tree does not keep apart, read from the file at the type's start.
fn type_name_location(env: &Environment, t: &RbsType, loc: Loc) -> Loc {
    let text = &env.file(loc.file as usize).text;
    let mut start = loc.start;
    if matches!(t.kind, TypeKind::ClassSingleton { .. }) {
        let rest = &text[start..loc.end];
        if let Some(open) = rest.find('(') {
            start += open + 1;
            start += text[start..].len() - text[start..].trim_start().len();
        }
    }
    let len = text[start..loc.end]
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .unwrap_or(loc.end - start);
    Loc {
        start,
        end: start + len,
        file: loc.file,
    }
}

/// `AnnotationsHelper.deprecated_annotation?`: the last annotation that
/// says `deprecated`, and the message after a colon if there is one.
pub fn deprecated_annotation(annotations: &[Annotation]) -> Option<Option<String>> {
    annotations
        .iter()
        .rev()
        .find_map(|a| deprecation_message(&a.string))
}

/// The Ruby match of `/deprecated(:\s*(?<message>.+))?/`: the first
/// `deprecated`, then the message, which `\s*` may give back to `.+`.
fn deprecation_message(s: &str) -> Option<Option<String>> {
    let i = s.find("deprecated")?;
    let rest = &s[i + "deprecated".len()..];
    let Some(after) = rest.strip_prefix(':') else {
        return Some(None);
    };
    let ws: Vec<(usize, char)> = after
        .char_indices()
        .take_while(|(_, c)| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c' | '\x0b'))
        .collect();
    let mut cut = ws.last().map(|(j, c)| j + c.len_utf8()).unwrap_or(0);
    loop {
        let message: String = after[cut..].chars().take_while(|c| *c != '\n').collect();
        if !message.is_empty() {
            return Some(Some(message));
        }
        match ws.iter().rev().find(|(j, _)| *j < cut) {
            Some((j, _)) => cut = *j,
            None => return Some(None),
        }
    }
}

/// `AnnotationsHelper.deprecated_type_name?`: whether a type name's
/// declarations carry a deprecation, with its message.
fn deprecated_type_name(type_name: &TypeName, env: &Environment) -> Option<Option<String>> {
    let annotations: Vec<Annotation> = if type_name.is_class() {
        if let Some(e) = env.class_decls.get(type_name) {
            e.decls
                .iter()
                .flat_map(|d| decl_annotations(&d.decl).to_vec())
                .collect()
        } else {
            env.class_alias_decls
                .get(type_name)
                .map(|e| decl_annotations(&e.decl).to_vec())?
        }
    } else if type_name.is_interface() {
        env.interface_decls
            .get(type_name)
            .map(|e| decl_annotations(&e.decl).to_vec())?
    } else {
        env.type_alias_decls
            .get(type_name)
            .map(|e| decl_annotations(&e.decl).to_vec())?
    };
    deprecated_annotation(&annotations)
}

fn decl_annotations(d: &Decl) -> &[Annotation] {
    match d {
        Decl::Class { annotations, .. }
        | Decl::Module { annotations, .. }
        | Decl::Interface { annotations, .. }
        | Decl::TypeAlias { annotations, .. }
        | Decl::Constant { annotations, .. }
        | Decl::Global { annotations, .. }
        | Decl::ClassAlias { annotations, .. }
        | Decl::ModuleAlias { annotations, .. } => annotations,
    }
}

#[cfg(test)]
mod tests {
    use super::deprecation_message;

    #[test]
    fn the_deprecation_message_follows_rubys_match() {
        assert_eq!(deprecation_message("deprecated"), Some(None));
        assert_eq!(
            deprecation_message("deprecated: use Foo"),
            Some(Some("use Foo".into()))
        );
        assert_eq!(
            deprecation_message("steep:deprecated:x"),
            Some(Some("x".into()))
        );
        assert_eq!(deprecation_message("deprecated: "), Some(Some(" ".into())));
        assert_eq!(deprecation_message("deprecated:"), Some(None));
        assert_eq!(deprecation_message("pure"), None);
    }
}
