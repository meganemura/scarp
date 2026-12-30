//! Blocks and lambdas: `type_lambda`, `optional_proc?`,
//! `type_block_without_hint`, `set_up_block_mlhs_params_env`, `for_block`,
//! and `synthesize_block`.
//!
//! The boundary: it builds the construction a block body is typed in (its
//! parameters, `self`, break and next types) and types the body; which
//! block type a call expects is `send.rs`'s business.

use std::rc::Rc;

use super::{Pair, TypeConstruction};
use crate::annotation::Collection;
use crate::diagnostic::ruby::{Kind, RubyDiagnostic};
use crate::ruby::ast::{Map, Node, Value};
use crate::ruby::node_helper::each_descendant_node;
use crate::type_inference::block_params::{AnyParam, BlockParams};
use crate::type_inference::context::{BlockContext, BreakContext, Context};
use crate::type_inference::multiple_assignment;
use crate::type_inference::node_key::StructMap;
use crate::type_inference::type_env::{SPECIAL_LVAR_NAMES, Table};
use crate::type_inference::type_env_builder::{self, Command};
use crate::types::builtin::PROC;
use crate::types::subtyping::constraints::Constraints;
use crate::types::{Block, Factory, Function, NameKind, Params, Proc, Substitution, Ty};

impl<'c, 'a> TypeConstruction<'c, 'a> {
    /// `optional_proc?(type)`: the proc of a `proc | nil` union.
    fn optional_proc(ty: &Ty) -> Option<Proc> {
        match ty {
            Ty::Union(ts) if ts.len() == 2 && ts.iter().any(|t| matches!(t, Ty::Nil)) => {
                ts.iter().find_map(|t| match t {
                    Ty::Proc(p) => Some((**p).clone()),
                    _ => None,
                })
            }
            _ => None,
        }
    }

    /// `type_lambda(node, params_node:, body_node:, type_hint:)`.
    pub fn type_lambda(
        &self,
        node: &'a Node,
        params_node: &'a Node,
        body_node: Option<&'a Node>,
        type_hint: Option<&Ty>,
    ) -> Pair<'c, 'a> {
        crate::json_results::lambda(self, node);
        let block_annotations = self.annotations_of(Some(node), self.nesting());
        let params = BlockParams::from_node(params_node, &block_annotations);

        let mut params_hint: Option<Option<Params>> = None;
        let mut return_hint: Option<Ty> = None;
        let mut block_hint: Option<Block> = None;
        let mut self_hint: Option<Ty> = None;

        if let Some(original_hint) = type_hint {
            let type_hint = self
                .deep_expand_alias(original_hint)
                .unwrap_or_else(|| original_hint.clone());
            if !matches!(type_hint, Ty::Any) {
                let procs: Vec<Ty> = Factory::flatten_union(&type_hint)
                    .into_iter()
                    .filter(|t| {
                        self.check_relation0(t, &PROC.instance_type(vec![]))
                            .success()
                            && !matches!(t, Ty::Any)
                    })
                    .collect();
                let (proc_instances, proc_types): (Vec<Ty>, Vec<Ty>) = procs
                    .into_iter()
                    .partition(|t| PROC.instance_type_of(t).is_some());
                if !proc_instances.is_empty() && proc_types.is_empty() {
                    // `::Proc` is given as a hint.
                } else if proc_types.len() == 1 {
                    if let Ty::Proc(hint_proc) = &proc_types[0] {
                        params_hint = Some(hint_proc.ty.params.clone());
                        return_hint = Some(hint_proc.ty.return_type.clone());
                        block_hint = hint_proc.block.clone();
                        self_hint = hint_proc.self_type.clone();
                    }
                } else {
                    self.add_error(RubyDiagnostic::new(
                        node,
                        Kind::ProcHintIgnored {
                            hint_type: original_hint.clone(),
                        },
                    ));
                }
            }
        }
        let params_hint: Option<Params> = params_hint.flatten();

        let mut block_constr = self.for_block(
            body_node,
            &params,
            params_hint.as_ref(),
            return_hint.clone(),
            block_hint.as_ref(),
            &block_annotations,
            None,
            self_hint.clone(),
        );
        block_constr.set_cursor_body_context(node);

        for param in params.each_single_param() {
            block_constr = block_constr
                .synthesize(param.node, param.ty.as_ref(), false)
                .constr;
        }

        let block = match &params.block_param {
            Some(block_param) => match block_param.ty() {
                Some(block_param_type) => {
                    let expanded = self
                        .deep_expand_alias(&block_param_type)
                        .unwrap_or_else(|| block_param_type.clone());
                    match &expanded {
                        Ty::Proc(p) => Some(Block {
                            ty: p.ty.clone(),
                            optional: false,
                            self_type: p.self_type.clone(),
                        }),
                        _ => match Self::optional_proc(&expanded) {
                            Some(p) => Some(Block {
                                ty: p.ty.clone(),
                                optional: true,
                                self_type: p.self_type.clone(),
                            }),
                            None => {
                                block_constr.add_error(RubyDiagnostic::new(
                                    block_param.node(),
                                    Kind::ProcTypeExpected {
                                        ty: block_param_type,
                                    },
                                ));
                                Some(Block {
                                    ty: Function::new(
                                        Some(Params::build(
                                            vec![],
                                            vec![],
                                            None,
                                            Default::default(),
                                            Default::default(),
                                            None,
                                        )),
                                        Ty::Any,
                                    ),
                                    optional: false,
                                    self_type: None,
                                })
                            }
                        },
                    }
                }
                None => block_hint.clone(),
            },
            None => None,
        };

        let return_type = match body_node {
            Some(body) => {
                let return_type = block_constr.synthesize_block(
                    node,
                    return_hint.as_ref(),
                    Some(body),
                    return_hint.as_ref(),
                    &mut Constraints::empty(),
                );
                let mut return_type = return_type.subst(&Substitution::build(
                    &[],
                    Some(vec![]),
                    None,
                    None,
                    Some(block_constr.self_type().clone()),
                ));
                if let Some(expected) = block_constr.block_context_or_raise().body_type.clone() {
                    let type_vars: Vec<String> = expected
                        .free_variables()
                        .into_iter()
                        .filter_map(|v| match v {
                            crate::types::FreeVar::Var(n) => Some(n),
                            _ => None,
                        })
                        .collect();
                    let subst = Substitution::build(
                        &type_vars,
                        Some(vec![Ty::Any; type_vars.len()]),
                        None,
                        None,
                        None,
                    );
                    let expected = expected.subst(&subst);
                    let result = self.check_relation0(&return_type, &expected);
                    if result.failure() {
                        block_constr.add_error(RubyDiagnostic::new(
                            node,
                            Kind::BlockBodyTypeMismatch {
                                expected: expected.clone(),
                                actual: return_type.clone(),
                                result,
                            },
                        ));
                        return_type = expected;
                    }
                }
                return_type
            }
            None => Ty::Any,
        };

        let block_type = Ty::Proc(Box::new(Proc {
            ty: Function::new(
                Some(params_hint.unwrap_or_else(|| params.params_type(None))),
                return_type,
            ),
            block,
            self_type: block_annotations.self_type().or(self_hint),
        }));
        self.add_typing(node, block_type)
    }

    /// `type_block_without_hint(node:, block_annotations:, block_params:,
    /// block_body:) { |error| }`: with `errors`, each error goes there
    /// instead of the typing.
    pub fn type_block_without_hint(
        &self,
        node: &'a Node,
        block_annotations: &Collection<'a>,
        block_params: Option<&BlockParams<'a>>,
        block_body: Option<&'a Node>,
        mut errors: Option<&mut Vec<RubyDiagnostic>>,
    ) {
        let empty;
        let block_params = match block_params {
            Some(p) => p,
            None => {
                let error = RubyDiagnostic::new(
                    node.child_node(1).unwrap_or(node),
                    Kind::UnsupportedSyntax {
                        message: Some(
                            "Unsupported block params pattern, probably masgn?".to_string(),
                        ),
                    },
                );
                match errors.as_deref_mut() {
                    Some(es) => es.push(error),
                    None => self.add_error(error),
                }
                empty = BlockParams {
                    leading_params: vec![],
                    optional_params: vec![],
                    rest_param: None,
                    trailing_params: vec![],
                    block_param: None,
                };
                &empty
            }
        };

        let mut block_constr = self.for_block(
            block_body,
            block_params,
            None,
            None,
            None,
            block_annotations,
            None,
            None,
        );
        block_constr.set_cursor_body_context(node);

        for param in block_params.params() {
            for p in param.each_param() {
                block_constr = block_constr.synthesize(p.node, p.ty.as_ref(), false).constr;
            }
        }

        let block_type =
            block_constr.synthesize_block(node, None, block_body, None, &mut Constraints::empty());

        if let Some(expected) = block_constr.block_context_or_raise().body_type.clone() {
            let result = block_constr.check_relation0(&block_type, &expected);
            if result.failure() {
                let error = RubyDiagnostic::new(
                    node,
                    Kind::BlockBodyTypeMismatch {
                        expected,
                        actual: block_type,
                        result,
                    },
                );
                match errors {
                    Some(es) => es.push(error),
                    None => block_constr.add_error(error),
                }
            }
        }
    }

    /// `set_up_block_mlhs_params_env(node, type, hash) { |node, type| }`.
    fn set_up_block_mlhs_params_env(
        &self,
        node: &'a Node,
        ty: &Ty,
        hash: &mut ParamTypes,
        on_non_array: &mut dyn FnMut(&'a Node, &mut ParamTypes),
    ) {
        match self.try_convert_to_array(ty) {
            Some(arrayish) => {
                // Steep raises when the array-ish type does not expand; it
                // always does.
                let Some(assignments) = multiple_assignment::expand(node, &arrayish, false) else {
                    return;
                };
                // Steep 2.2.0 only iterated `leading_assignments` and crashed
                // with `Symbol#type` when `mlhs` contained a `restarg`; we
                // bind leading, splat (`restarg`), and trailing targets.
                for (n, t) in assignments.each() {
                    if n.ty == "arg" || n.ty == "restarg" {
                        let name = n.children.first().and_then(Value::sym).map(str::to_string);
                        insert(hash, name, t.clone());
                    } else {
                        self.set_up_block_mlhs_params_env(n, t, hash, on_non_array);
                    }
                }
            }
            None => on_non_array(node, hash),
        }
    }

    /// `for_block(body_node, block_params:, block_param_hint:,
    /// block_next_type:, block_block_hint:, block_annotations:,
    /// node_type_hint:, block_self_hint:)`.
    #[allow(clippy::too_many_arguments)]
    pub fn for_block(
        &self,
        body_node: Option<&'a Node>,
        block_params: &BlockParams<'a>,
        block_param_hint: Option<&Params>,
        block_next_type: Option<Ty>,
        block_block_hint: Option<&Block>,
        block_annotations: &Collection<'a>,
        node_type_hint: Option<Ty>,
        block_self_hint: Option<Ty>,
    ) -> TypeConstruction<'c, 'a> {
        let mut param_types_hash: ParamTypes = Vec::new();
        if let Some(hint) = block_param_hint {
            for (param, ty) in block_params.zip(Some(hint), block_block_hint, self.factory()) {
                match &param {
                    AnyParam::Single(p) => insert(&mut param_types_hash, p.var.clone(), ty),
                    AnyParam::Multiple(m) => {
                        let annotation_types = m.variable_types();
                        self.set_up_block_mlhs_params_env(
                            m.node,
                            &ty,
                            &mut param_types_hash,
                            &mut |error_node, hash| {
                                for n in each_descendant_node(error_node) {
                                    if n.ty == "arg" || n.ty == "restarg" {
                                        let name = n
                                            .children
                                            .first()
                                            .and_then(Value::sym)
                                            .map(str::to_string);
                                        let t = annotation_types
                                            .iter()
                                            .find(|(k, _)| Some(k) == name.as_ref())
                                            .and_then(|(_, t)| t.clone())
                                            .unwrap_or_else(|| {
                                                if n.ty == "restarg" {
                                                    crate::types::builtin::ARRAY
                                                        .instance_type(vec![Ty::Any])
                                                } else {
                                                    Ty::Any
                                                }
                                            });
                                        insert(hash, name, t);
                                    }
                                }
                            },
                        );
                    }
                }
            }
        } else {
            for param in block_params.params() {
                match param {
                    AnyParam::Single(p) => insert(
                        &mut param_types_hash,
                        p.var.clone(),
                        p.ty.clone().unwrap_or(Ty::Any),
                    ),
                    AnyParam::Multiple(m) => {
                        for p in m.each_param() {
                            insert(
                                &mut param_types_hash,
                                p.var.clone(),
                                p.ty.clone().unwrap_or(Ty::Any),
                            );
                        }
                    }
                }
            }
        }
        param_types_hash.retain(|(name, _)| {
            name.as_ref()
                .is_none_or(|n| !SPECIAL_LVAR_NAMES.contains(&n.as_str()))
        });

        let mut param_types = Table::default();
        for (name, ty) in &param_types_hash {
            if let Some(name) = name {
                param_types.insert(name, (ty.clone(), None));
            }
        }

        let pins = self.type_env().pin_local_variables(None);
        let mut type_env = self.type_env().clone();
        if block_self_hint.is_some() || block_annotations.self_type().is_some() {
            type_env = type_env.invalidate_pure_node(&Node::new("self", vec![], Map::none()));
        }
        type_env = type_env.merge_locals(&pins, &StructMap::new());
        if crate::narrow_ivars::enabled() {
            // A block with a self of its own reads the variables of that object.
            type_env = if block_self_hint.is_some() || block_annotations.self_type().is_some() {
                type_env.with_ivars(Table::default())
            } else {
                type_env.widen_ivars(&crate::narrow_ivars::flow::at_block(body_node))
            };
        }
        type_env = type_env.merge_locals(&param_types, &StructMap::new());

        let self_binding = block_annotations
            .self_type()
            .or_else(|| block_self_hint.clone());
        let definitions = &self.hierarchy().definitions;
        let definition = match &self_binding {
            Some(Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            }) => Some(self.raise_on(definitions.build_instance(name))),
            Some(Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            }) => Some(self.raise_on(definitions.build_singleton(name))),
            _ => None,
        };
        let factory = self.factory();
        let on_duplicate = |name: &str, outer_type: &Ty, inner_type: &Ty| {
            if matches!(outer_type, Ty::Var(_)) || matches!(inner_type, Ty::Var(_)) {
                return;
            }
            let Some(body) = body_node else { return };
            if let Some(result) = self.no_subtyping(outer_type, inner_type) {
                let relation = super::relation_of(&result);
                self.add_error(RubyDiagnostic::new(
                    body,
                    Kind::IncompatibleAnnotation {
                        var_name: name.to_string(),
                        result,
                        relation,
                    },
                ));
            }
        };
        let type_env = type_env_builder::build(
            vec![
                definition
                    .as_deref()
                    .map(|d| Command::ImportInstanceVariableDefinition {
                        definition: Some(d),
                        factory,
                    }),
                Some(Command::ImportLocalVariableAnnotations {
                    annotations: block_annotations,
                    merge: true,
                    on_duplicate: Some(Box::new(on_duplicate)),
                }),
            ],
            type_env,
        );

        let break_type = block_annotations.break_type();
        let block_context = BlockContext {
            body_type: block_annotations.block_type(),
        };
        let break_context = BreakContext {
            break_hint: break_type.clone().or(node_type_hint),
            break_type,
            next_type: Some(block_next_type.unwrap_or(Ty::Any)),
        };

        let mut self_type = block_self_hint.unwrap_or_else(|| self.self_type().clone());
        let mut module_context = self.module_context().clone();
        let mut instance_type = self.context.instance_type.clone();
        let mut class_type = self.context.class_type.clone();
        if let Some(implements) = block_annotations.implement_module_annotation() {
            module_context = Rc::new(self.default_module_context(Some(implements), self.nesting()));
            self_type = module_context.module_type.clone();
            instance_type = module_context.instance_type.clone();
            class_type = module_context.module_type.clone();
        }
        if let Some(t) = block_annotations.self_type() {
            self_type = t;
        }
        let self_type = self.expand_self(self_type);

        let context = Context::new(
            self.context.method_context.clone(),
            Some(block_context),
            Some(break_context),
            module_context,
            self_type,
            instance_type,
            class_type,
            type_env,
            self.context.call_context.clone(),
            self.context.variable_context.clone(),
        );
        TypeConstruction {
            shared: self.shared,
            annotations: Rc::new(self.annotations.merge_block_annotations(block_annotations)),
            typing: self.typing.clone(),
            context: Rc::new(context),
        }
    }

    /// `synthesize_block(node:, block_type_hint:, block_body:, next_type:, constraints:)`: the
    /// type of a block's value, which `next` in the body gives too. With `next_type`, a value of
    /// `next` that does not fit it is reported there and left out of the type.
    pub fn synthesize_block(
        &self,
        node: &'a Node,
        block_type_hint: Option<&Ty>,
        block_body: Option<&'a Node>,
        next_type: Option<&Ty>,
        constraints: &mut Constraints,
    ) -> Ty {
        let Some(block_body) = block_body else {
            return Ty::Nil;
        };
        let annotated = self
            .context
            .block_context
            .as_ref()
            .and_then(|b| b.body_type.clone());
        let pair = self.synthesize(block_body, annotated.as_ref().or(block_type_hint), false);
        let mut body_type = pair.ty();
        crate::json_results::block(self, node, block_body, &body_type);
        let mut types = vec![body_type];
        for (next_node, ty) in self.jump_values(Some(block_body), "next") {
            if let Some(next_type) = next_type {
                let result = self.check_relation(&ty, next_type, constraints);
                if result.failure() {
                    self.add_error(RubyDiagnostic::new(
                        next_node,
                        Kind::BreakTypeMismatch {
                            expected: next_type.clone(),
                            actual: ty,
                            result,
                        },
                    ));
                    continue;
                }
            }
            types.push(ty);
        }
        body_type = Self::union_type(types);
        if let Some(annotated_body_type) = annotated {
            if let Some(result) = self.no_subtyping(&body_type, &annotated_body_type) {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::BlockBodyTypeMismatch {
                        expected: annotated_body_type.clone(),
                        actual: body_type,
                        result,
                    },
                ));
            }
            body_type = annotated_body_type;
        }
        body_type
    }
}

/// A block's parameter types by name, in the order Steep's hash keeps them;
/// an unnamed `*`, `**`, or `&` has no name.
type ParamTypes = Vec<(Option<String>, Ty)>;

/// `hash[name] = type`, keeping the first position of a name.
fn insert(hash: &mut ParamTypes, name: Option<String>, ty: Ty) {
    match hash.iter_mut().find(|(k, _)| *k == name) {
        Some(e) => e.1 = ty,
        None => hash.push((name, ty)),
    }
}
