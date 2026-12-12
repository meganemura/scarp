//! `Steep::Signature::Validator`: the checks Steep runs on the classes,
//! interfaces, aliases, constants, and globals a signature file declares,
//! on top of the rbs gem's own (`rbs::validator`): type applications
//! against parameter bounds, module self types, instance variables against
//! their parents, class variables, parameter defaults, and deprecated names.
//!
//! The boundary: it reads definitions through a `DefinitionBuilder` and
//! checks subtyping through a `Check`; it collects diagnostics and leaves
//! choosing which belong to which file to the caller.

use crate::diagnostic::signature::{
    Kind, SignatureDiagnostic, from_rbs_error, result_detail_lines,
};
use crate::rbs::ancestors::OneAncestors;
use crate::rbs::ast::{
    Annotation, Decl, Loc, Member, Type as RbsType, TypeKind, TypeName, TypeParam as RbsTypeParam,
};
use crate::rbs::builder::DefinitionBuilder;
use crate::rbs::definition::{Ancestor, AncestorSource, Definition};
use crate::rbs::env::{ClassEntry, ConstantLookup, Environment, SingleEntry, decl_members};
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
    context: Vec<Context>,
}

impl<'c, 'h, 'b, 'e> Validator<'c, 'h, 'b, 'e> {
    pub fn new(checker: &'c mut Check<'h>, builder: &'b DefinitionBuilder<'e>) -> Self {
        Validator {
            checker,
            builder,
            rbs: RbsValidator::new(builder),
            errors: Vec::new(),
            context: Vec::new(),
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

    /// Building a shape during subtyping can raise an RBS error through the
    /// hierarchy. Steep rescues it at the declaration, keeping later declarations
    /// independent of the unfinished check's type bounds and assumptions.
    pub(super) fn validate_declaration(&mut self, validate: impl FnOnce(&mut Self)) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| validate(self)));
        if let Err(payload) = result {
            let error = match payload.downcast::<RbsError>() {
                Ok(error) => error,
                Err(other) => std::panic::resume_unwind(other),
            };
            self.context.clear();
            let cache = std::mem::take(&mut self.checker.cache);
            *self.checker = Check::new(self.checker.factory.hierarchy);
            self.checker.cache = cache;
            self.rescue(Err(error));
        }
    }

    /// `rescue_validation_errors`: an rbs error stops the rest of one
    /// declaration's validation and becomes its diagnostic.
    fn rescue(&mut self, r: Rescued) {
        let Err(e) = r else { return };
        if let RbsError::NonregularTypeAlias {
            type_name,
            nonregular_type,
            location,
        } = &*e
        {
            let nonregular_type = self.ty(nonregular_type).to_string();
            self.errors.push(SignatureDiagnostic::new(
                Kind::NonregularTypeAlias {
                    type_name: type_name.clone(),
                    nonregular_type,
                },
                Some(*location),
            ));
            return;
        }
        if let Some(d) = from_rbs_error(&e) {
            self.errors.push(d);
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
                self.errors.push(SignatureDiagnostic::new(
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
            self.errors.push(SignatureDiagnostic::new(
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
            Ancestor::Singleton { .. } => None,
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
                self.errors.push(SignatureDiagnostic::new(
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

    fn validate_definition_type(&mut self, definition: &Definition) -> Rescued {
        let type_name = definition.type_name.clone();
        for method in definition.methods.values() {
            if *method.defined_in() != type_name {
                continue;
            }
            for mt in method.method_types() {
                let bounds = self.bounds_of(&mt.type_params);
                self.checker.push_bounds(bounds);
                let mut r = Ok(());
                for t in types::method_type_each_type(mt) {
                    r = self.validate_type(t);
                    if r.is_err() {
                        break;
                    }
                }
                self.checker.pop_bounds();
                r?;
            }
        }
        for var in definition
            .instance_variables
            .values()
            .chain(definition.class_variables.values())
        {
            if var.declared_in == type_name {
                self.validate_type(&var.ty)?;
            }
        }
        Ok(())
    }

    fn validate_type_params(&mut self, type_params: &[RbsTypeParam]) -> Rescued {
        for p in type_param_default_errors(type_params) {
            let location = p.default_type.as_ref().and_then(types::type_location);
            self.errors.push(SignatureDiagnostic::new(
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
                self.errors.push(SignatureDiagnostic::new(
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
                self.errors.push(SignatureDiagnostic::new(
                    Kind::InstanceVariableTypeError {
                        var_type: var_type.to_string(),
                        parent_type: parent_type.to_string(),
                    },
                    types::type_location(&var.ty),
                ));
            }
        }
    }

    fn ancestor_args(a: &Ancestor) -> &[RbsType] {
        match a {
            Ancestor::Instance { args, .. } => args,
            Ancestor::Singleton { .. } => &[],
        }
    }

    fn validate_ancestor_application(&mut self, name: &TypeName, ancestor: &Ancestor) -> Rescued {
        let Ancestor::Instance {
            name: aname,
            args,
            source,
        } = ancestor
        else {
            return Ok(());
        };
        if args.is_empty() {
            return Ok(());
        }
        let params = if aname.is_class() {
            self.builder.build_instance(aname)?.type_params.clone()
        } else if aname.is_interface() {
            self.builder.build_interface(aname)?.type_params.clone()
        } else {
            return Err(RbsError::Runtime(format!("{aname}")).into());
        };
        let location = match source {
            AncestorSource::Super => {
                let entry = self
                    .env()
                    .class_decls
                    .get(name)
                    .ok_or_else(|| RbsError::Runtime(format!("key not found: {name}")))?;
                match entry.primary_decl().decl.as_ref() {
                    Decl::Class {
                        super_class: Some(s),
                        ..
                    } => Some(s.loc),
                    Decl::Class { name_loc, .. } => Some(*name_loc),
                    _ => return Err(RbsError::Runtime("not a class".into()).into()),
                }
            }
            s => s.location(),
        };
        self.validate_type_application_constraints(aname, &params, args, location);
        for arg in Self::ancestor_args(ancestor).to_vec() {
            self.validate_type(&arg)?;
        }
        Ok(())
    }

    fn validate_instance_side(&mut self, name: &TypeName, entry: &ClassEntry) -> Rescued {
        let definition = self.builder.build_instance(name)?;
        let bounds = self.bounds_of(&definition.type_params);
        let own_params: Vec<RbsTypeParam> = entry.type_params()?.to_vec();
        let self_type = Ty::instance(
            name.clone(),
            own_params.iter().map(|p| Ty::var(&p.name)).collect(),
        );
        let class_type = Ty::singleton(name.clone());
        let instance_type =
            Ty::instance(name.clone(), own_params.iter().map(|_| Ty::Any).collect());
        self.context
            .push((Some(self_type), Some(class_type), Some(instance_type)));
        self.checker.push_bounds(bounds);
        let r = self.validate_instance_side_in_context(name, entry, &definition);
        self.checker.pop_bounds();
        self.context.pop();
        r
    }

    fn validate_instance_side_in_context(
        &mut self,
        name: &TypeName,
        entry: &ClassEntry,
        definition: &Definition,
    ) -> Rescued {
        self.validate_parent_variables(definition, (None, None, None));
        let ancestors: std::sync::Arc<OneAncestors> = self
            .builder
            .ancestor_builder()
            .one_instance_ancestors(name)?;
        let relations = self.mixin_constraints(
            definition,
            ancestors.included_modules.as_deref().unwrap_or(&[]),
            ancestors.self_types.as_ref(),
        )?;
        self.check_mixin_constraints(name, relations);
        for ancestor in ancestors.each_ancestor() {
            let Ancestor::Instance {
                name: aname,
                source,
                ..
            } = ancestor
            else {
                continue;
            };
            self.validate_ancestor_application(name, ancestor)?;
            let location = match source {
                AncestorSource::Super => match entry.primary_decl().decl.as_ref() {
                    Decl::Class { super_class, .. } => super_class.as_ref().map(|s| s.loc),
                    _ => None,
                },
                AncestorSource::None => None,
                s => s.location(),
            };
            if let Some(l) = location {
                self.validate_type_name_deprecation(aname, l);
            }
        }
        self.validate_definition_type(definition)
    }

    fn validate_singleton_side(&mut self, name: &TypeName, entry: &ClassEntry) -> Rescued {
        let definition = self.builder.build_singleton(name)?;
        let own_params: Vec<RbsTypeParam> = entry.type_params()?.to_vec();
        let class_type = Ty::singleton(name.clone());
        let instance_type =
            Ty::instance(name.clone(), own_params.iter().map(|_| Ty::Any).collect());
        self.context.push((
            Some(class_type.clone()),
            Some(class_type),
            Some(instance_type),
        ));
        let r = self.validate_singleton_side_in_context(name, entry, &definition);
        self.context.pop();
        r
    }

    fn validate_singleton_side_in_context(
        &mut self,
        name: &TypeName,
        entry: &ClassEntry,
        definition: &Definition,
    ) -> Rescued {
        self.validate_parent_variables(
            definition,
            (Some(Ty::SelfType), Some(Ty::Class), Some(Ty::Instance)),
        );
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
                self.errors.push(SignatureDiagnostic::new(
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
        for ancestor in ancestors.each_ancestor() {
            if matches!(ancestor, Ancestor::Instance { .. }) {
                self.validate_ancestor_application(name, ancestor)?;
            }
        }
        self.validate_definition_type(definition)
    }

    fn validate_one_class_decl(&mut self, name: &TypeName, entry: &ClassEntry) {
        for d in &entry.decls {
            let (annotations, name_loc) = match d.decl.as_ref() {
                Decl::Class {
                    annotations,
                    name_loc,
                    ..
                }
                | Decl::Module {
                    annotations,
                    name_loc,
                    ..
                } => (annotations, *name_loc),
                _ => continue,
            };
            if deprecated_annotation(annotations).is_none() {
                self.validate_type_name_deprecation(name, name_loc);
            }
        }
        let r = (|| {
            self.validate_instance_side(name, entry)?;
            self.validate_singleton_side(name, entry)?;
            self.validate_type_params(entry.type_params()?)
        })();
        self.rescue(r);
    }

    /// `validate_one_class`: a class, module, or class alias.
    pub fn validate_one_class(&mut self, name: &TypeName) {
        match self.env().constant_entry(name, false) {
            Some(ConstantLookup::Class(entry)) => self.validate_one_class_decl(name, entry),
            Some(ConstantLookup::ClassAlias(entry)) => self.validate_one_class_alias(entry),
            _ => {}
        }
    }

    pub fn validate_one_interface(&mut self, name: &TypeName) {
        let r = (|| {
            let definition = self.builder.build_interface(name)?;
            self.validate_type_params(&definition.type_params)?;
            let bounds = self.bounds_of(&definition.type_params);
            let self_type = Ty::interface(
                name.clone(),
                definition
                    .type_params
                    .iter()
                    .map(|p| Ty::var(&p.name))
                    .collect(),
            );
            self.context.push((Some(self_type), None, None));
            self.checker.push_bounds(bounds);
            let r = (|| {
                self.validate_definition_type(&definition)?;
                let ancestors = self
                    .builder
                    .ancestor_builder()
                    .one_interface_ancestors(name)?;
                for ancestor in ancestors.each_ancestor() {
                    let Ancestor::Instance {
                        name: aname,
                        args,
                        source,
                    } = ancestor
                    else {
                        continue;
                    };
                    let defn = self.builder.build_interface(aname)?;
                    self.validate_type_application_constraints(
                        aname,
                        &defn.type_params,
                        args,
                        source.location(),
                    );
                }
                Ok(())
            })();
            self.checker.pop_bounds();
            self.context.pop();
            r
        })();
        self.rescue(r);
    }

    pub fn validate_one_constant(&mut self, entry: &SingleEntry) {
        let r = (|| {
            let Decl::Constant { ty, loc, .. } = entry.decl.as_ref() else {
                return Ok(());
            };
            // `ensure_namespace!`: every module the name sits in is declared.
            for ns in entry.name.namespace().ascend() {
                if let Some(t) = ns.to_type_name()
                    && !self.env().type_name(&t)
                {
                    return Err(RbsError::NoTypeFound {
                        type_name: t,
                        location: Some(*loc),
                    }
                    .into());
                }
            }
            self.validate_type(ty)
        })();
        self.rescue(r);
    }

    pub fn validate_one_global(&mut self, entry: &SingleEntry) {
        let r = match entry.decl.as_ref() {
            Decl::Global { ty, .. } => self.validate_type(ty),
            _ => Ok(()),
        };
        self.rescue(r);
    }

    pub fn validate_one_alias(&mut self, name: &TypeName) {
        let Some(entry) = self.env().type_alias_decls.get(name) else {
            return;
        };
        let (mut class_type, mut instance_type) = (None, None);
        if let Some(node) = &entry.context
            && let Some(outer) = &node.inner
            && let Some(m) = self.env().normalized_module_class_entry(outer)
        {
            class_type = Some(Ty::singleton(m.name.clone()));
            let n = m.type_params().map(|p| p.len()).unwrap_or(0);
            instance_type = Some(Ty::instance(m.name.clone(), vec![Ty::Any; n]));
        }
        self.context.push((None, class_type, instance_type));
        let r = (|| {
            let Decl::TypeAlias {
                type_params,
                ty,
                name_loc,
                ..
            } = entry.decl.as_ref()
            else {
                return Ok(());
            };
            if let Some(outer) = name.namespace().to_type_name() {
                self.rbs.validate_type_name(&outer, Some(*name_loc))?;
            }
            self.validate_type_params(type_params)?;
            let bounds = self.bounds_of(type_params);
            self.rbs.validate_type_alias(entry)?;
            self.checker.push_bounds(bounds);
            let r = self.validate_type(ty);
            self.checker.pop_bounds();
            r
        })();
        self.rescue(r);
        self.context.pop();
    }

    fn validate_one_class_alias(&mut self, entry: &SingleEntry) {
        let r = self.rbs.validate_class_alias(entry);
        let failed = r.is_err();
        self.rescue(r);
        if failed {
            return;
        }
        if let Decl::ClassAlias {
            old_name,
            old_name_loc,
            ..
        }
        | Decl::ModuleAlias {
            old_name,
            old_name_loc,
            ..
        } = entry.decl.as_ref()
        {
            self.validate_type_name_deprecation(old_name, *old_name_loc);
        }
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
