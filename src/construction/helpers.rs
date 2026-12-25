//! The small methods of Steep's `TypeConstruction` the node case leans on:
//! relations, typing records, type helpers (`unwrap`, `union_type_unify`,
//! `try_convert`, ...), method definition validation, and deprecation
//! checks.
//!
//! The boundary: each function follows the Steep method of the same name;
//! none of them walks the tree beyond the node it is given.

use std::rc::Rc;

use super::{Pair, TypeConstruction};
use crate::diagnostic::ruby::{Kind, MethodKind, RubyDiagnostic};
use crate::rbs::ast::TypeName;
use crate::ruby::ast::{Node, Range, TypeComment, Value};
use crate::ruby::node_helper::each_child_node;
use crate::type_inference::method_call::{CallKind, MethodCall};
use crate::type_inference::type_env::TypeEnv;
use crate::types::builtin::{ARRAY, HASH, PROC};
use crate::types::subtyping::relation::Relation;
use crate::types::subtyping::result::Res;
use crate::types::subtyping::variable_variance::VariableVariance;
use crate::types::subtyping::{Constraints, UnsatisfiableConstraint};
use crate::types::{
    BuilderConfig, Entry, Factory, FreeVar, Lit, MethodType, NameKind, Shape, Substitution, Ty,
};
use crate::typing::NodeType;

impl<'c, 'a> TypeConstruction<'c, 'a> {
    /// `check_relation(sub_type:, super_type:, constraints:)`.
    pub fn check_relation(&self, sub: &Ty, sup: &Ty, constraints: &mut Constraints) -> Res {
        let mut check = self.shared.check.borrow_mut();
        check.push_bounds(self.upper_bounds());
        let r = check.check(
            Relation::new(sub.clone(), sup.clone()),
            constraints,
            self.self_type().clone(),
            Some(self.context.instance_type.clone()),
            Some(self.context.class_type.clone()),
        );
        check.pop_bounds();
        r
    }

    /// `check_relation` with empty constraints.
    pub fn check_relation0(&self, sub: &Ty, sup: &Ty) -> Res {
        self.check_relation(sub, sup, &mut Constraints::empty())
    }

    /// `no_subtyping?(sub_type:, super_type:)`: the failure, if it fails.
    pub fn no_subtyping(&self, sub: &Ty, sup: &Ty) -> Option<Res> {
        let r = self.check_relation0(sub, sup);
        r.failure().then_some(r)
    }

    pub fn no_subtyping_with(
        &self,
        sub: &Ty,
        sup: &Ty,
        constraints: &mut Constraints,
    ) -> Option<Res> {
        let r = self.check_relation(sub, sup, constraints);
        r.failure().then_some(r)
    }

    /// `add_typing(node, type:)`.
    pub fn add_typing(&self, node: &'a Node, ty: Ty) -> Pair<'c, 'a> {
        self.typing.add_typing(node, ty.clone());
        Pair::new(ty, self.clone())
    }

    /// `add_typing` with a type that may be a `Logic::Env`.
    pub fn add_node_type(&self, node: &'a Node, ty: NodeType<'a>) -> Pair<'c, 'a> {
        self.typing.add_node_type(node, ty.clone());
        Pair {
            ty,
            constr: self.clone(),
        }
    }

    /// `add_call(call)`. `env` is the truthy and falsy envs of a call whose
    /// return type Steep made a `Logic::Env` (`block_given?`).
    pub fn add_call(
        &self,
        call: MethodCall<'a>,
        env: Option<(TypeEnv<'a>, TypeEnv<'a>)>,
    ) -> Pair<'c, 'a> {
        match &call.kind {
            CallKind::NoMethod { error } => self.add_error((**error).clone()),
            CallKind::Error { errors, .. } => {
                for e in errors {
                    self.add_error(e.clone());
                }
            }
            _ => {}
        }
        let ty = match env {
            Some((truthy, falsy)) => NodeType::Env {
                truthy,
                falsy,
                ty: call.return_type.clone(),
            },
            None => NodeType::Plain(call.return_type.clone()),
        };
        self.typing.add_node_type(call.node, ty.clone());
        self.typing.add_call(call.node, call);
        Pair {
            ty,
            constr: self.clone(),
        }
    }

    /// `fallback_to_any(node) { error }`; without an error, `FallbackAny`.
    pub fn fallback_to_any(&self, node: &'a Node, error: Option<RubyDiagnostic>) -> Pair<'c, 'a> {
        self.add_error(error.unwrap_or_else(|| RubyDiagnostic::new(node, Kind::FallbackAny)));
        crate::json_results::unread(self, node);
        self.add_typing(node, Ty::Any)
    }

    /// `check(node, type, constraints:) { |expected, actual, result| }`.
    pub fn check_node(
        &self,
        node: &'a Node,
        ty: &Ty,
        constraints: &mut Constraints,
        mut on_failure: impl FnMut(&Ty, &Ty, Res),
    ) -> Pair<'c, 'a> {
        let pair = self.synthesize(node, Some(ty), false);
        let result = self.check_relation(&pair.ty(), ty, constraints);
        if result.failure() {
            on_failure(ty, &pair.ty(), result);
            pair.with_type(ty.clone())
        } else {
            pair
        }
    }

    /// `synthesize_children(node, skips:)`. Steep keeps the skips in a set compared by
    /// identity, so a child equal to a skipped receiver, as in `m(x) + m(x)`, is still typed.
    pub fn synthesize_children(
        &self,
        node: &'a Node,
        skips: &[Option<&'a Node>],
    ) -> TypeConstruction<'c, 'a> {
        let mut constr = self.clone();
        for child in each_child_node(node) {
            if !skips.iter().flatten().any(|s| std::ptr::eq(*s, child)) {
                constr = constr.synthesize(child, None, false).constr;
            }
        }
        constr
    }

    /// `type_any_rec(node, only_children:)`.
    pub fn type_any_rec(&self, node: &'a Node, only_children: bool) -> Pair<'c, 'a> {
        if !only_children {
            self.add_typing(node, Ty::Any);
        }
        for child in each_child_node(node) {
            self.type_any_rec(child, false);
        }
        Pair::new(Ty::Any, self.clone())
    }

    /// `bypass_splat(node) { |n| }`: types a `splat`/`kwsplat` through its
    /// child.
    pub fn bypass_splat(
        &self,
        node: &'a Node,
        f: impl FnOnce(&'a Node) -> Pair<'c, 'a>,
    ) -> Pair<'c, 'a> {
        if matches!(node.ty, "splat" | "kwsplat") {
            let pair = f(node.child_node(0).expect("splat child"));
            pair.constr.add_typing(node, pair.ty());
            pair
        } else {
            f(node)
        }
    }

    /// `builder_config`.
    pub fn builder_config(&self) -> BuilderConfig {
        BuilderConfig {
            self_type: Some(self.self_type().clone()),
            class_type: Some(self.context.class_type.clone()),
            instance_type: Some(self.context.instance_type.clone()),
            variable_bounds: self.upper_bounds(),
        }
    }

    /// `calculate_interface(type, private:)`. Where Steep's builder raises
    /// because a definition does not build, so does this; the port's
    /// builder answers no shape there.
    pub fn calculate_interface(&self, ty: &Ty, private: bool) -> Option<Shape> {
        let config = self.builder_config();
        if let Some(shape) = self
            .hierarchy()
            .builder()
            .kept_interface(ty, &config, private)
        {
            return Some(shape);
        }
        let Some(shape) = self
            .hierarchy()
            .builder()
            .shape(self.hierarchy(), ty, &config)
        else {
            if let Some(e) = self
                .hierarchy()
                .builder()
                .shape_error(self.hierarchy(), ty, &config)
            {
                super::Unexpected::of_rbs(&e, self.hierarchy().env).raise();
            }
            return None;
        };
        let shape = if private { shape } else { shape.public_shape() };
        self.hierarchy()
            .builder()
            .keep_interface(ty, &config, private, &shape);
        Some(shape)
    }

    /// `calculate_interface(type, method_name, private:)`.
    pub fn calculate_method(&self, ty: &Ty, method_name: &str, private: bool) -> Option<Entry> {
        self.calculate_interface(ty, private)?
            .methods
            .get(method_name, self.hierarchy())
    }

    /// `expand_self(type)`.
    pub fn expand_self(&self, ty: Ty) -> Ty {
        if let Ty::SelfType = ty {
            self.self_type().clone()
        } else {
            ty
        }
    }

    /// `absolute_name(name)`.
    pub fn absolute_name(&self, name: &TypeName) -> Option<TypeName> {
        self.shared.sub.names.resolve(name, &self.nesting())
    }

    /// `union_type(*types)`.
    pub fn union_type(types: Vec<Ty>) -> Ty {
        Ty::union(types)
    }

    /// `jump_values(body, type)`: each `break` or `next` that leaves `body` itself, with the type
    /// of its value. Only the jumps this typing has reached count.
    pub fn jump_values(&self, body: Option<&'a Node>, jump: &str) -> Vec<(&'a Node, Ty)> {
        let Some(body) = body else { return Vec::new() };
        crate::ruby::node_helper::jump_nodes(body)
            .into_iter()
            .filter(|n| n.ty == jump && self.typing.has_type(n))
            .map(|n| {
                let ty = match n.child_node(0) {
                    Some(value) => self.typing.type_of(value).unwrap_or_else(|e| e.raise()),
                    None => Ty::Nil,
                };
                (n, ty)
            })
            .collect()
    }

    /// `loop_type(result_type, body)`: a loop is its result, or the value of a `break`.
    pub fn loop_type(&self, result_type: Ty, body: Option<&'a Node>) -> Ty {
        let mut types = vec![result_type];
        types.extend(self.jump_values(body, "break").into_iter().map(|(_, t)| t));
        Self::union_type(types)
    }

    /// `union_type_unify(*types)`.
    pub fn union_type_unify(&self, types: Vec<Ty>) -> Ty {
        let types: Vec<Ty> = types
            .into_iter()
            .filter(|t| !matches!(t, Ty::Bot))
            .collect();
        if crate::exact_joins::enabled()
            && let Some(joined) =
                crate::exact_joins::join(&types, |a, b| self.no_subtyping(a, b).is_none())
        {
            return joined;
        }
        let mut it = types.into_iter();
        let Some(mut acc) = it.next() else {
            return Ty::Bot;
        };
        for t2 in it {
            let t1 = acc;
            acc = if let Ty::Any = t1 {
                t2
            } else if let Ty::Any = t2 {
                t1
            } else if self.no_subtyping(&t1, &t2).is_none() {
                t2
            } else if self.no_subtyping(&t2, &t1).is_none() {
                t1
            } else {
                Ty::union(vec![t1, t2])
            };
        }
        acc
    }

    /// `union_of_tuple_to_tuple_of_union(type)` of a union's members.
    pub fn union_of_tuple_to_tuple_of_union(&self, types: &[Ty]) -> Option<Ty> {
        let tuples: Vec<&crate::types::ty::Tys> = types
            .iter()
            .map(|t| match t {
                Ty::Tuple(ts) => Some(ts),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let max = tuples.iter().map(|t| t.len()).max()?;
        let padded: Vec<Vec<Ty>> = tuples
            .iter()
            .map(|t| {
                let mut v = t.to_vec();
                v.resize(max, Ty::Nil);
                v
            })
            .collect();
        Some(Ty::Tuple(
            (0..max)
                .map(|i| self.union_type_unify(padded.iter().map(|v| v[i].clone()).collect()))
                .collect(),
        ))
    }

    /// `unwrap(type)`.
    pub fn unwrap(&self, ty: &Ty) -> Ty {
        self.factory().unwrap_optional(ty).unwrap_or(Ty::Bot)
    }

    /// `deep_expand_alias(type)`.
    pub fn deep_expand_alias(&self, ty: &Ty) -> Option<Ty> {
        self.factory().deep_expand_alias(ty)
    }

    /// `expand_alias(type)`.
    pub fn expand_alias(&self, ty: &Ty) -> Ty {
        self.factory().expand_alias(ty)
    }

    /// `flatten_union(deep_expand_alias(type) || type)`, which
    /// `select_flatten_types` and `partition_flatten_types` filter.
    pub fn flatten_types(&self, ty: &Ty) -> Vec<Ty> {
        Factory::flatten_union(&self.deep_expand_alias(ty).unwrap_or_else(|| ty.clone()))
    }

    /// `flatten_array_elements(type)`.
    pub fn flatten_array_elements(&self, ty: &Ty) -> Vec<Ty> {
        self.flatten_types(ty)
            .into_iter()
            .flat_map(|t| match ARRAY.instance_type_of(&t) {
                Some(Ty::Name { args, .. }) => args.to_vec(),
                _ => vec![t],
            })
            .collect()
    }

    /// `test_literal_type(literal, hint)`.
    pub fn test_literal_type(&self, literal: Lit, hint: Option<&Ty>) -> Option<Ty> {
        let hint = hint?;
        if let Ty::Any = hint {
            return None;
        }
        let literal_type = Ty::Literal(literal);
        self.check_relation0(&literal_type, hint)
            .success()
            .then(|| self.unwrap(hint))
    }

    /// `to_instance_type(type)`: the instance of a singleton type, with
    /// `untyped` for each parameter.
    pub fn to_instance_type(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => {
                let n = self
                    .hierarchy()
                    .env
                    .normalized_module_class_entry(name)
                    .and_then(|e| e.type_params().ok().map(|p| p.len()))
                    .unwrap_or(0);
                Ty::instance(name.clone(), vec![Ty::Any; n])
            }
            _ => panic!("unexpected type to to_instance_type: {ty}"),
        }
    }

    /// `try_convert(type, method)`.
    pub fn try_convert(&self, ty: &Ty, method: &str) -> Option<Ty> {
        let shape = self.calculate_interface(ty, false)?;
        let entry = shape.methods.get(method, self.hierarchy())?;
        entry
            .method_types()
            .into_iter()
            .find(|mt| mt.ty.params.as_ref().is_none_or(|p| p.all_optional()))
            .map(|mt| mt.ty.return_type)
    }

    /// `try_convert_to_array(type)`.
    pub fn try_convert_to_array(&self, ty: &Ty) -> Option<Ty> {
        if let Some(a) = self
            .arrayish_type(ty, true)
            .or_else(|| self.semantically_arrayish_type(ty))
        {
            return Some(a);
        }
        match self.try_convert(ty, "to_ary") {
            Some(converted) => {
                if self.arrayish_type(&converted, true).is_some()
                    || self.semantically_arrayish_type(ty).is_some()
                {
                    Some(converted)
                } else {
                    None
                }
            }
            None => Some(Ty::Tuple(vec![ty.clone()].into())),
        }
    }

    /// `arrayish_type?(type, untyped_is:)`.
    pub fn arrayish_type(&self, ty: &Ty, untyped_is: bool) -> Option<Ty> {
        match ty {
            Ty::Any => untyped_is.then(|| ty.clone()),
            Ty::Name {
                kind: NameKind::Instance,
                ..
            } => ARRAY.instance_type_of(ty).cloned(),
            Ty::Tuple(_) => Some(ty.clone()),
            Ty::Name {
                kind: NameKind::Alias,
                ..
            } => {
                let t = self.deep_expand_alias(ty)?;
                self.arrayish_type(&t, false)
            }
            _ => None,
        }
    }

    /// `semantically_arrayish_type?(type)`.
    pub fn semantically_arrayish_type(&self, ty: &Ty) -> Option<Ty> {
        let union = Ty::union(Factory::flatten_union(ty));
        if let Ty::Union(ts) = &union
            && let Some(tuple) = self.union_of_tuple_to_tuple_of_union(ts)
        {
            return Some(tuple);
        }
        let var_name = Ty::fresh_name("Elem");
        let var = Ty::var(&var_name);
        let array = ARRAY.instance_type(vec![var.clone()]);
        let mut constraints = Constraints::new(&[]);
        constraints.add_var(std::slice::from_ref(&var_name));
        let result = self.check_relation(ty, &array, &mut constraints);
        if !result.success() {
            return None;
        }
        let variance = VariableVariance::from_type(&Ty::union(vec![ty.clone(), var]));
        let mut variables: Vec<String> = ty
            .free_variables()
            .into_iter()
            .filter_map(|v| match v {
                FreeVar::Var(n) => Some(n),
                _ => None,
            })
            .collect();
        variables.push(var_name);
        let subst = self.solve(&constraints, &variance, &variables).ok()?;
        Some(ty.subst(&subst))
    }

    /// `constraints.solution(checker, variables:, context:)` with this
    /// construction's self, instance, and class types.
    pub fn solve(
        &self,
        constraints: &Constraints,
        variance: &VariableVariance,
        variables: &[String],
    ) -> Result<Substitution, Box<UnsatisfiableConstraint>> {
        let mut check = self.shared.check.borrow_mut();
        constraints.solution(
            &mut check,
            variance,
            variables,
            self.self_type().clone(),
            Some(self.context.instance_type.clone()),
            Some(self.context.class_type.clone()),
        )
    }

    /// `apply_solution(errors, node:, method_type:) { subst }`.
    pub fn apply_solution(
        errors: &mut Vec<RubyDiagnostic>,
        node: &'a Node,
        method_type: MethodType,
        solution: Result<Substitution, Box<UnsatisfiableConstraint>>,
    ) -> (MethodType, bool, Substitution) {
        match solution {
            Ok(subst) => (method_type.subst(&subst), true, subst),
            Err(e) => {
                errors.push(RubyDiagnostic::new(
                    node,
                    Kind::UnsatisfiableConstraint {
                        method_type: method_type.clone(),
                        var: e.var,
                        sub_type: e.sub_type,
                        super_type: e.super_type,
                        result: e.result,
                    },
                ));
                (method_type, false, Substitution::empty())
            }
        }
    }

    /// `eliminate_vars(type, variables)`.
    pub fn eliminate_vars(method_type: MethodType, variables: &[String]) -> MethodType {
        if variables.is_empty() {
            method_type
        } else {
            method_type.subst(&Self::vars_as_any(variables))
        }
    }

    /// `eliminate_vars` of a type.
    pub fn eliminate_vars_in(ty: Ty, variables: &[String]) -> Ty {
        if variables.is_empty() {
            ty
        } else {
            ty.subst(&Self::vars_as_any(variables))
        }
    }

    fn vars_as_any(variables: &[String]) -> Substitution {
        let types = vec![Ty::Any; variables.len()];
        Substitution::build(variables, Some(types), None, None, None)
    }

    /// `type_name(type)`.
    fn type_name_of(ty: &Ty) -> Option<TypeName> {
        match ty {
            Ty::Name {
                kind: NameKind::Instance | NameKind::Singleton,
                name,
                ..
            } => Some(name.clone()),
            Ty::Literal(l) => Self::type_name_of(&Ty::literal_back_type(l)),
            Ty::Tuple(_) => Some(ARRAY.module_name()),
            Ty::Record(_) => Some(HASH.module_name()),
            Ty::Proc(_) => Some(PROC.module_name()),
            _ => None,
        }
    }

    /// `singleton_type(type)`.
    pub fn singleton_type(&self, ty: &Ty) -> Option<Ty> {
        match ty {
            Ty::Union(ts) => Some(Ty::union(
                ts.iter()
                    .map(|t| self.singleton_type(t))
                    .collect::<Option<_>>()?,
            )),
            Ty::Intersection(ts) => Some(Ty::intersection(
                ts.iter()
                    .map(|t| self.singleton_type(t))
                    .collect::<Option<_>>()?,
            )),
            _ => Self::type_name_of(ty).map(Ty::singleton),
        }
    }

    /// `instance_type(type)`.
    pub fn instance_type_of(&self, ty: &Ty) -> Option<Ty> {
        match ty {
            Ty::Union(ts) => Some(Ty::union(
                ts.iter()
                    .map(|t| self.instance_type_of(t))
                    .collect::<Option<_>>()?,
            )),
            Ty::Intersection(ts) => Some(Ty::intersection(
                ts.iter()
                    .map(|t| self.instance_type_of(t))
                    .collect::<Option<_>>()?,
            )),
            _ => Self::type_name_of(ty).map(|n| self.factory().instance_type(&n, None)),
        }
    }

    /// `namespace_module?(node)`.
    pub fn namespace_module(node: &Node) -> bool {
        let nodes: Vec<&Node> = match node.ty {
            "class" | "module" => match node.children.last().and_then(Value::node) {
                Some(child) if child.ty == "begin" => {
                    child.children.iter().filter_map(Value::node).collect()
                }
                Some(child) => vec![child],
                None => vec![],
            },
            _ => return false,
        };
        !nodes.is_empty() && nodes.iter().all(|c| matches!(c.ty, "class" | "module"))
    }

    /// `validate_method_definitions(node, module_name)`.
    pub fn validate_method_definitions(&self, node: &'a Node, module_name: &TypeName) {
        let env = self.hierarchy().env;
        let Some(entry) = env.normalized_module_class_entry(module_name) else {
            return;
        };
        let member_decl_count = entry
            .decls
            .iter()
            // `each_member`, which passes over nested declarations.
            .filter(|d| {
                crate::rbs::env::decl_members(&d.decl)
                    .iter()
                    .any(|m| !matches!(m, crate::rbs::ast::Member::Decl(_)))
            })
            .count();
        if member_decl_count != 1 {
            return;
        }
        let mc = self.module_context().clone();
        let mut expected_instance: Vec<String> = Vec::new();
        if let Some(def) = &mc.instance_definition {
            for (name, method) in def.methods.iter() {
                if method.implemented_in() == Some(&def.type_name)
                    && !expected_instance.iter().any(|e| **e == **name)
                {
                    expected_instance.push(name.to_string());
                }
            }
        }
        let mut expected_module: Vec<String> = Vec::new();
        if let Some(def) = &mc.module_definition {
            for (name, method) in def.methods.iter() {
                if &**name != "new"
                    && method.implemented_in() == Some(&def.type_name)
                    && !expected_module.iter().any(|e| **e == **name)
                {
                    expected_module.push(name.to_string());
                }
            }
        }
        let instance_dynamics = self.annotations.instance_dynamics();
        let module_dynamics = self.annotations.module_dynamics();

        for method_name in &expected_instance {
            if mc.defined_instance_methods.borrow().contains(method_name)
                || instance_dynamics.contains(method_name)
            {
                continue;
            }
            if *module_name == mc.class_name {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::MethodDefinitionMissing {
                        module_name: module_name.clone(),
                        kind: MethodKind::Instance,
                        missing_method: method_name.clone(),
                    },
                ));
            }
        }
        for method_name in &expected_module {
            if mc.defined_module_methods.borrow().contains(method_name)
                || module_dynamics.contains(method_name)
            {
                continue;
            }
            if *module_name == mc.class_name {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::MethodDefinitionMissing {
                        module_name: module_name.clone(),
                        kind: MethodKind::Module,
                        missing_method: method_name.clone(),
                    },
                ));
            }
        }
        for method_name in &instance_dynamics {
            if !expected_instance.contains(method_name) {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::UnexpectedDynamicMethod {
                        module_name: module_name.clone(),
                        method_name: method_name.clone(),
                    },
                ));
            }
        }
        for method_name in &module_dynamics {
            if !expected_module.contains(method_name) {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::UnexpectedDynamicMethod {
                        module_name: module_name.clone(),
                        method_name: method_name.clone(),
                    },
                ));
            }
        }
    }

    /// `check_deprecation_global(name, node, location)`.
    pub fn check_deprecation_global(&self, name: &str, node: &'a Node, location: Option<Range>) {
        if let Some(entry) = self.hierarchy().env.global_decls.get(&name.to_string())
            && let crate::rbs::ast::Decl::Global { annotations, .. } = entry.decl.as_ref()
            && let Some(message) = crate::signature::validator::deprecated_annotation(annotations)
        {
            self.add_error(RubyDiagnostic::at(
                Some(node),
                location,
                Kind::DeprecatedReference { message },
            ));
        }
    }

    /// `check_deprecation_constant(name, node, location)`.
    pub fn check_deprecation_constant(
        &self,
        name: &TypeName,
        node: &'a Node,
        location: Option<Range>,
    ) {
        use crate::rbs::env::ConstantLookup;
        let annotations: Vec<crate::rbs::ast::Annotation> =
            match self.hierarchy().env.constant_entry(name, false) {
                Some(ConstantLookup::Class(e)) => e
                    .decls
                    .iter()
                    .flat_map(|d| decl_annotations(&d.decl).to_vec())
                    .collect(),
                Some(ConstantLookup::ClassAlias(e)) | Some(ConstantLookup::Constant(e)) => {
                    decl_annotations(&e.decl).to_vec()
                }
                None => return,
            };
        if let Some(message) = crate::signature::validator::deprecated_annotation(&annotations) {
            self.add_error(RubyDiagnostic::at(
                Some(node),
                location,
                Kind::DeprecatedReference { message },
            ));
        }
    }

    /// The `Rc` of the module context, for the sets a body adds to.
    /// The types of a type comment, as Steep's `TypeAssertion#type` (one
    /// type, to the end) and `TypeApplication#types` (a list split at
    /// commas) read them: names resolved in the current nesting, each type
    /// validated, with its range in the source. `None` when the text does
    /// not parse; the errors of the first type that does not validate,
    /// each as an `RBSError` header and range, when one does not.
    pub fn comment_types(&self, comment: &TypeComment, list: bool) -> Option<CommentTypes> {
        use crate::annotation::rbs_text::{TYPE_TEXT_OFFSET, parse_type};
        let text = comment.type_str();
        let base = comment.location.end - text.len();
        let mut out = Vec::new();
        let mut offset = 0;
        loop {
            let rest = &text[offset..];
            let parsed = parse_type(rest, !list).ok()??;
            let ty = self.resolve_comment_type(&parsed.value);
            let to_source = |loc: crate::rbs::ast::Loc| {
                Range::new(
                    base + offset + loc.start.saturating_sub(TYPE_TEXT_OFFSET),
                    base + offset + loc.end.saturating_sub(TYPE_TEXT_OFFSET),
                )
            };
            let errors = {
                let mut check = self.shared.check.borrow_mut();
                let mut validator = crate::signature::validator::Validator::new(
                    &mut check,
                    &self.hierarchy().definitions,
                );
                let rescued = validator.validate_type(&ty);
                let mut errors: Vec<(String, Option<Range>)> = validator
                    .errors()
                    .iter()
                    .map(|e| (e.header_line(), e.location.map(to_source)))
                    .collect();
                if let Err(e) = rescued
                    && let Some(d) = crate::diagnostic::signature::from_rbs_error(&e)
                {
                    errors.push((d.header_line(), d.location.map(to_source)));
                }
                errors
            };
            if !errors.is_empty() {
                return Some(Err(errors));
            }
            let (start, end) = parsed.range;
            out.push((
                self.factory().ty(&ty),
                Range::new(base + offset + start, base + offset + end),
            ));
            if !list {
                break;
            }
            let after = &rest[end..];
            let Some(after_comma) = after.trim_start().strip_prefix(',') else {
                break;
            };
            offset += end + (after.len() - after_comma.trim_start().len());
        }
        Some(Ok(out))
    }

    /// `RBSError`s of a type comment's types, on `node` at each error's
    /// range. Steep raises on an error with no location; such an error is
    /// not reported.
    pub fn add_rbs_errors(&self, node: &'a Node, errors: Vec<(String, Option<Range>)>) {
        for (header_line, range) in errors {
            if let Some(range) = range {
                self.add_error(RubyDiagnostic::at(
                    Some(node),
                    Some(range),
                    Kind::RbsError { header_line },
                ));
            }
        }
    }

    /// `map_type_name` with the type name resolver of the current nesting,
    /// as a type comment's names are resolved.
    pub fn resolve_comment_type(&self, ty: &crate::rbs::ast::Type) -> crate::rbs::ast::Type {
        let nesting = self.nesting();
        let names = &self.shared.sub.names;
        crate::rbs::types::map_type_name(ty, &mut |name| {
            names
                .resolve(name, &nesting)
                .unwrap_or_else(|| name.absolute())
        })
    }

    pub fn module_context_rc(&self) -> Rc<crate::type_inference::context::ModuleContext> {
        self.context.module_context.clone()
    }
}

/// `decl.annotations` of a declaration that has them.
fn decl_annotations(decl: &crate::rbs::ast::Decl) -> &[crate::rbs::ast::Annotation] {
    use crate::rbs::ast::Decl;
    match decl {
        Decl::Class { annotations, .. }
        | Decl::Module { annotations, .. }
        | Decl::Interface { annotations, .. }
        | Decl::Constant { annotations, .. }
        | Decl::Global { annotations, .. }
        | Decl::ClassAlias { annotations, .. }
        | Decl::ModuleAlias { annotations, .. } => annotations,
        _ => &[],
    }
}

/// The literal of a `str`, `sym`, or `int` node's value.
pub fn literal_of(v: &Value) -> Option<Lit> {
    match v {
        Value::Int(s) => Some(Lit::Integer(s.as_str().into())),
        Value::Sym(s) => Some(Lit::Symbol(s.as_str().into())),
        Value::Str(b) => Some(Lit::String(String::from_utf8_lossy(b).into_owned().into())),
        _ => None,
    }
}

/// The types of a type comment with their ranges, or the `RBSError`s of
/// the first that does not validate, each a header and a range.
pub type CommentTypes = Result<Vec<(Ty, Range)>, Vec<(String, Option<Range>)>>;
