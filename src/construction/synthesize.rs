//! `TypeConstruction#synthesize`: the type of one node, by its type, in the
//! order of Steep's `case node.type`, with the control-flow forms (`if`,
//! `case`, `while`, `rescue`, `and`, `or`) and the definitions (`def`,
//! `class`, `module`) that set up their own constructions.
//!
//! The boundary: calls, blocks, assignments, constants, and collections
//! are delegated to their own files, as Steep delegates them to methods.

use super::helpers::literal_of;
use super::{Pair, TypeConstruction, ivar_flow};
use crate::diagnostic::ruby::{ConstantKind, Kind, RubyDiagnostic};
use crate::narrow_ivars::flow;
use crate::ruby::ast::{Node, Value};
use crate::ruby::node_helper::{deconstruct_if_node, each_child_node};
use crate::type_inference::case_when::{self, Construction};
use crate::type_inference::context::BreakContext;
use crate::type_inference::logic_type_interpreter::LogicTypeInterpreter;
use crate::type_inference::method_call::MethodCall;
use crate::type_inference::send_args::SendArgs;
use crate::type_inference::type_env::{SPECIAL_LVAR_NAMES, TypeEnv};
use crate::types::builtin::{ARRAY, FLOAT, HASH, INTEGER, RANGE, REGEXP, STRING, SYMBOL};
use crate::types::subtyping::Constraints;
use crate::types::subtyping::result::Res;
use crate::types::{Entry, Lit, MethodOverload, NameKind, Proc, Ty};
use crate::typing::{NodeType, Typing};

fn sym(node: &Node, i: usize) -> Option<&str> {
    node.children.get(i).and_then(Value::sym)
}

/// Steep keeps a right-hand `Logic::Env` inside the outer condition's
/// `Logic::Env`. Its union partition treats that nested logic type as
/// both truthy and falsy, even when the wrapped value is only false.
/// The branch environments come from the interpreter. Outside a
/// condition the expression still needs its actual value type, and with
/// `exact_joins::FLAG` also inside one: `a || (b || (c && 1))` may give 1,
/// which a bool leaves out.
fn logical_operand_type(right: &NodeType<'_>, condition: bool) -> Ty {
    match right {
        NodeType::Env { .. } if condition && !crate::exact_joins::enabled() => Ty::Boolean,
        _ => right.ty().clone(),
    }
}

fn special(name: &str) -> bool {
    SPECIAL_LVAR_NAMES.contains(&name)
}

impl<'c, 'a> TypeConstruction<'c, 'a> {
    /// A `LogicTypeInterpreter` over this construction's typing.
    pub fn interpreter(&self) -> LogicTypeInterpreter<'c, 'a> {
        LogicTypeInterpreter {
            subtyping: &self.shared.check,
            factory: self.factory(),
            hierarchy: self.hierarchy(),
            typing: self.typing.clone(),
            config: self.builder_config(),
            arena: &self.shared.sub.nodes,
        }
    }

    /// `node.updated(type, children)`: a node with `base`'s location.
    pub fn make_node(&self, base: &Node, ty: &'static str, children: Vec<Value>) -> &'a Node {
        self.alloc(Node::new(ty, children, base.loc.clone()))
    }

    /// `synthesize(node, hint:, condition:)`. An error raised while the
    /// node is typed becomes an `UnexpectedError` on it, and the node and
    /// its descendants become `untyped`, as Steep rescues `RBS::BaseError`
    /// and `StandardError` there. A panic of the port itself is reported
    /// the same way, as a `RuntimeError`, rather than ending the check.
    pub fn synthesize(&self, node: &'a Node, hint: Option<&Ty>, condition: bool) -> Pair<'c, 'a> {
        match crate::every_overload::assumed(node) {
            Some(ty) if node.ty == crate::every_overload::ELEMENT => Pair::new(ty, self.clone()),
            Some(ty) => self.synthesize_any(node, None, condition).with_type(ty),
            None => self.synthesize_any(node, hint, condition),
        }
    }

    fn synthesize_any(&self, node: &'a Node, hint: Option<&Ty>, condition: bool) -> Pair<'c, 'a> {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if crate::narrow_ivars::enabled() {
                self.synthesize_flow(node, hint, condition)
            } else {
                self.synthesize_node(node, hint, condition)
            }
        }));
        match result {
            Ok(pair) => pair,
            Err(payload) => {
                let (message, class) = match payload.downcast::<super::Unexpected>() {
                    Ok(u) => (u.message, u.class),
                    Err(payload) => {
                        if let Some(error) = payload.downcast_ref::<crate::rbs::errors::RbsError>()
                        {
                            let u = super::Unexpected::of_rbs(error, self.hierarchy().env);
                            (u.message, u.class)
                        } else {
                            let message = payload
                                .downcast_ref::<String>()
                                .cloned()
                                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                                .unwrap_or_default();
                            (message, "RuntimeError".to_string())
                        }
                    }
                };
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::UnexpectedError {
                        message,
                        class,
                        backtrace: None,
                    },
                ));
                self.type_any_rec(node, false)
            }
        }
    }

    pub(super) fn synthesize_node(
        &self,
        node: &'a Node,
        hint: Option<&Ty>,
        condition: bool,
    ) -> Pair<'c, 'a> {
        match node.ty {
            "begin" | "kwbegin" => {
                let children: Vec<&'a Node> = each_child_node(node).collect();
                match children.split_last() {
                    Some((last, mids)) => {
                        let mut pair = Pair::new(Ty::Nil, self.clone());
                        for n in mids {
                            let p = pair.constr.synthesize(n, None, false);
                            pair = pair.plus(p);
                        }
                        let p = pair.constr.synthesize(last, hint, condition);
                        let last_pair = pair.plus(p);
                        last_pair.constr.add_node_type(node, last_pair.ty.clone())
                    }
                    None => self.add_typing(node, Ty::Nil),
                }
            }

            "lvasgn" => {
                let name = sym(node, 0).unwrap_or("");
                let rhs = node.child_node(1);
                match name {
                    "_" | "__any__" => match rhs {
                        Some(rhs) => {
                            let pair = self.synthesize(rhs, Some(&Ty::Any), false);
                            pair.constr.add_typing(node, Ty::Any)
                        }
                        None => self.add_typing(node, Ty::Any),
                    },
                    "__skip__" => self.add_typing(node, Ty::Any),
                    _ => {
                        let mut hint = hint.cloned();
                        let enforced_type = self.type_env().enforced_type(name);
                        if let Some(enforced) = &enforced_type {
                            match &hint {
                                None => hint = Some(enforced.clone()),
                                Some(h) => {
                                    if self.check_relation0(enforced, h).success() {
                                        hint = Some(enforced.clone());
                                    }
                                }
                            }
                        }
                        match rhs {
                            Some(rhs) => {
                                let pair = self.synthesize(rhs, hint.as_ref(), false);
                                let rhs_type = pair.ty();
                                let rhs_constr = pair.constr;
                                crate::json_results::local(&rhs_constr, node, name, &rhs_type);
                                let type_env = rhs_constr.type_env();
                                let mut var_type = rhs_type.clone();
                                let enforced = type_env.enforced_type(name);
                                if let Some(enforced) = &enforced {
                                    if let Some(result) =
                                        rhs_constr.no_subtyping(&rhs_type, enforced)
                                    {
                                        self.add_error(RubyDiagnostic::new(
                                            node,
                                            Kind::IncompatibleAssignment {
                                                lhs_type: enforced.clone(),
                                                rhs_type: rhs_type.clone(),
                                                result,
                                            },
                                        ));
                                        var_type = enforced.clone();
                                    }
                                    if let Ty::Any = rhs_type {
                                        var_type = enforced.clone();
                                    }
                                }
                                let env = type_env.assign_local_variable(name, var_type, enforced);
                                rhs_constr.update_type_env(env).add_typing(node, rhs_type)
                            }
                            None => self.add_typing(node, enforced_type.unwrap_or(Ty::Any)),
                        }
                    }
                }
            }

            "lvar" => {
                let var = sym(node, 0).unwrap_or("");
                if special(var) {
                    self.add_typing(node, Ty::Any)
                } else {
                    match self.type_env().var(var) {
                        Some(t) => self.add_typing(node, t),
                        None => self.fallback_to_any(node, None),
                    }
                }
            }

            "ivasgn" => {
                let name = sym(node, 0).unwrap_or("");
                let rhs = node.child_node(1).expect("ivasgn value");
                let hint = self.type_env().var(name);
                let pair = self.synthesize(rhs, hint.as_ref(), false);
                let ty = pair.ty();
                pair.constr.ivasgn(node, ty)
            }

            "ivar" => {
                let name = sym(node, 0).unwrap_or("");
                if crate::narrow_ivars::enabled()
                    && !flow::shared(&self.hierarchy().definitions, self.self_type(), name)
                {
                    flow::see(node, name);
                }
                match self.type_env().ivar(name) {
                    Some(t) => self.add_typing(node, t),
                    None => self.fallback_to_any(node, None),
                }
            }

            "match_with_lvasgn" => {
                for child in each_child_node(node) {
                    self.synthesize(child, None, false);
                }
                self.add_typing(node, Ty::Any)
            }

            "op_asgn" => self.synthesize_op_asgn(node, hint),

            "super" => self.synthesize_super(node, hint),

            "def" | "defs" if crate::every_overload::passes_over(node) => {
                self.add_typing(node, Ty::Any)
            }
            "def" => self.synthesize_def(node),

            "defs" => self.synthesize_defs(node),

            "return" => {
                let method_return_type = self
                    .method_context()
                    .and_then(|m| m.return_type.as_ref())
                    .map(|t| self.expand_alias(t));
                let mut values = node;
                let (value_type, constr) = match node.children.len() {
                    0 => (Ty::Nil, self.clone()),
                    1 => {
                        let p = self.synthesize(
                            node.child_node(0).expect("return value"),
                            method_return_type.as_ref(),
                            false,
                        );
                        (p.ty(), p.constr)
                    }
                    _ => {
                        let array = self.make_node(node, "array", node.children.clone());
                        values = array;
                        let p = self.synthesize(array, method_return_type.as_ref(), false);
                        (p.ty(), p.constr)
                    }
                };
                crate::json_results::returned(self, node, values, &value_type);
                if let Some(method_return_type) = &method_return_type
                    && let Some(mc) = self.method_context()
                    && !matches!(method_return_type, Ty::Void)
                {
                    let result = constr.check_relation0(&value_type, method_return_type);
                    if result.failure() {
                        if mc.attribute_setter() {
                            self.add_error(RubyDiagnostic::new(
                                node,
                                Kind::SetterReturnTypeMismatch {
                                    method_name: mc
                                        .name
                                        .as_ref()
                                        .map(|n| n.method_name().to_string())
                                        .unwrap_or_default(),
                                    expected: method_return_type.clone(),
                                    actual: value_type,
                                    result,
                                },
                            ));
                        } else {
                            self.add_error(RubyDiagnostic::new(
                                node,
                                Kind::ReturnTypeMismatch {
                                    expected: method_return_type.clone(),
                                    actual: value_type,
                                    result,
                                },
                            ));
                        }
                    }
                }
                constr.add_typing(node, Ty::Bot)
            }

            "break" => {
                let value = node.child_node(0);
                match &self.context.break_context {
                    Some(bc) => {
                        // The value is a part of what the block call or the loop gives, which
                        // takes its type after the body. Only an annotation is checked here.
                        let mismatch = |expected: &Ty, actual: &Ty, result: Res| {
                            self.add_error(RubyDiagnostic::new(
                                node,
                                Kind::BreakTypeMismatch {
                                    expected: expected.clone(),
                                    actual: actual.clone(),
                                    result,
                                },
                            ));
                        };
                        match (&bc.break_type, value) {
                            (Some(break_type), Some(value)) => {
                                self.check_node(
                                    value,
                                    break_type,
                                    &mut Constraints::empty(),
                                    mismatch,
                                );
                            }
                            (Some(break_type), None) => {
                                let result = self.check_relation0(&Ty::Nil, break_type);
                                if result.failure() {
                                    mismatch(break_type, &Ty::Nil, result);
                                }
                            }
                            (None, Some(value)) => {
                                self.synthesize(value, bc.break_hint.as_ref(), false);
                            }
                            (None, None) => {}
                        }
                    }
                    None => {
                        if let Some(v) = value {
                            self.synthesize(v, None, false);
                        }
                        self.add_error(RubyDiagnostic::new(node, Kind::UnexpectedJump));
                    }
                }
                self.add_typing(node, Ty::Bot)
            }

            "next" => {
                let value = node.child_node(0);
                match &self.context.break_context {
                    Some(bc) => match &bc.next_type {
                        Some(next_type) => {
                            // `synthesize_block` checks the value after the body.
                            if let Some(value) = value {
                                let next_type = self
                                    .deep_expand_alias(next_type)
                                    .unwrap_or_else(|| next_type.clone());
                                self.synthesize(value, Some(&next_type), false);
                            }
                        }
                        None => {
                            if let Some(v) = value {
                                self.synthesize(v, None, false);
                                self.add_error(RubyDiagnostic::new(
                                    node,
                                    Kind::UnexpectedJumpValue,
                                ));
                            }
                        }
                    },
                    None => {
                        if let Some(v) = value {
                            self.synthesize(v, None, false);
                        }
                        self.add_error(RubyDiagnostic::new(node, Kind::UnexpectedJump));
                    }
                }
                self.add_typing(node, Ty::Bot)
            }

            "retry" => self.add_typing(node, Ty::Bot),

            "procarg0" => {
                let mut constr = self.clone();
                for arg in &node.children {
                    match arg {
                        Value::Sym(name) => {
                            if special(name) {
                                constr = self.add_typing(node, Ty::Any).constr;
                            } else {
                                match self.type_env().var(name) {
                                    Some(t) => constr = self.add_typing(node, t).constr,
                                    None => constr = self.lvasgn(node, Ty::Any).constr,
                                }
                            }
                        }
                        Value::Node(n) => constr = constr.synthesize(n, None, false).constr,
                        _ => {}
                    }
                }
                Pair::new(Ty::Any, constr)
            }

            "mlhs" => {
                let mut constr = self.clone();
                for arg in each_child_node(node) {
                    constr = constr.synthesize(arg, None, false).constr;
                }
                Pair::new(Ty::Any, constr)
            }

            "arg" | "kwarg" => {
                let var = sym(node, 0).unwrap_or("");
                if special(var) {
                    self.add_typing(node, Ty::Any)
                } else {
                    match self.type_env().var(var) {
                        Some(t) => self.add_typing(node, t),
                        None => self.lvasgn(node, Ty::Any),
                    }
                }
            }

            "optarg" | "kwoptarg" => {
                let var = sym(node, 0).unwrap_or("");
                let rhs = node.child_node(1).expect("default value");
                if special(var) {
                    self.synthesize(rhs, None, false);
                    self.add_typing(node, Ty::Any)
                } else {
                    let pair = match self.type_env().var(var) {
                        Some(var_type) => self.check_node(
                            rhs,
                            &var_type,
                            &mut Constraints::empty(),
                            |expected, actual, result| {
                                self.add_error(RubyDiagnostic::new(
                                    node,
                                    Kind::IncompatibleAssignment {
                                        lhs_type: expected.clone(),
                                        rhs_type: actual.clone(),
                                        result,
                                    },
                                ));
                            },
                        ),
                        None => self.synthesize(rhs, None, false),
                    };
                    let ty = pair.ty();
                    self.typing.bind(node, || {
                        self.type_env().var(var).unwrap_or_else(|| ty.clone())
                    });
                    pair.constr.add_typing(node, ty)
                }
            }

            "restarg" | "kwrestarg" => {
                let var = sym(node, 0);
                match var {
                    None => self.add_typing(node, Ty::Any),
                    Some(v) if special(v) => self.add_typing(node, Ty::Any),
                    Some(v) => {
                        let ty = match self.type_env().var(v) {
                            Some(t) => t,
                            None => {
                                self.add_error(RubyDiagnostic::new(node, Kind::FallbackAny));
                                if node.ty == "restarg" {
                                    ARRAY.instance_type(vec![Ty::Any])
                                } else {
                                    HASH.instance_type(vec![SYMBOL.instance_type(vec![]), Ty::Any])
                                }
                            }
                        };
                        self.add_typing(node, ty)
                    }
                }
            }

            "float" => self.add_typing(node, FLOAT.instance_type(vec![])),
            "rational" => self.add_typing(
                node,
                Ty::instance(crate::rbs::ast::TypeName::parse("::Rational"), vec![]),
            ),
            "complex" => self.add_typing(
                node,
                Ty::instance(crate::rbs::ast::TypeName::parse("::Complex"), vec![]),
            ),
            "nil" => self.add_typing(node, Ty::Nil),

            "int" | "sym" | "str" => {
                let lit = node.children.first().and_then(literal_of);
                let literal_type = lit.and_then(|l| self.test_literal_type(l, hint));
                match literal_type {
                    Some(t) => self.add_typing(node, t),
                    None => {
                        let b = match node.ty {
                            "int" => INTEGER,
                            "sym" => SYMBOL,
                            _ => STRING,
                        };
                        self.add_typing(node, b.instance_type(vec![]))
                    }
                }
            }

            "true" | "false" => {
                let ty = Ty::Literal(Lit::Bool(node.ty == "true"));
                match hint {
                    Some(h)
                        if self.check_relation0(&ty, h).success()
                            && !matches!(h, Ty::Any | Ty::Top) =>
                    {
                        self.add_typing(node, self.unwrap(h))
                    }
                    _ if condition => self.add_typing(node, ty),
                    _ => self.add_typing(node, Ty::Boolean),
                }
            }

            "hash" | "kwargs" => {
                let pair = self.type_hash(node, hint);
                if pair.ty() == HASH.instance_type(vec![Ty::Any, Ty::Any]) {
                    match hint {
                        Some(Ty::Any | Ty::Top | Ty::Void) => {}
                        _ => {
                            if hint != Some(&pair.ty()) {
                                pair.constr.add_error(RubyDiagnostic::new(
                                    node,
                                    Kind::UnannotatedEmptyCollection,
                                ));
                            }
                        }
                    }
                }
                pair
            }

            "dstr" | "xstr" => {
                for child in each_child_node(node) {
                    self.synthesize(child, None, false);
                }
                self.add_typing(node, STRING.instance_type(vec![]))
            }

            "dsym" => {
                for child in each_child_node(node) {
                    self.synthesize(child, None, false);
                }
                self.add_typing(node, SYMBOL.instance_type(vec![]))
            }

            "class" => self.synthesize_class(node),
            "module" => self.synthesize_module(node),
            "sclass" => self.synthesize_sclass(node),

            "self" => self.add_typing(node, Ty::SelfType),
            "cbase" => self.add_typing(node, Ty::Void),

            "const" => {
                let (ty, constr, name) = self.synthesize_constant(
                    Some(node),
                    node.child_node(0),
                    sym(node, 1).unwrap_or(""),
                    None,
                );
                if let Some(name) = &name {
                    constr.check_deprecation_constant(name, node, node.expression());
                }
                Pair::new(ty, constr)
            }

            "casgn" => self.synthesize_casgn(node),

            "yield" => self.synthesize_yield(node),

            "zsuper" => match self.method_context().filter(|m| m.method.is_some()) {
                Some(mc) => match &mc.super_method {
                    Some(sm) => {
                        let types: Vec<Ty> = sm
                            .method_types()
                            .map(|mt| self.factory().method_type(mt).ty.return_type)
                            .collect();
                        self.add_typing(node, Ty::union(types))
                    }
                    None => {
                        let method = mc.name.as_ref().map(|n| n.method_name().to_string());
                        self.fallback_to_any(
                            node,
                            Some(RubyDiagnostic::new(node, Kind::UnexpectedSuper { method })),
                        )
                    }
                },
                None => self.fallback_to_any(node, None),
            },

            "array" => self.synthesize_array(node, hint),

            "and" => self.synthesize_and(node, hint, condition),
            "or" => self.synthesize_or(node, hint, condition),
            "if" => self.synthesize_if(node, hint),
            "case" => self.synthesize_case(node, hint, condition),
            "rescue" => self.synthesize_rescue(node, hint),

            "resbody" => {
                if let Some(k) = node.child_node(0) {
                    self.synthesize(k, None, false);
                }
                if let Some(a) = node.child_node(1) {
                    self.synthesize(a, None, false);
                }
                match node.child_node(2) {
                    Some(body) => {
                        let t = self.synthesize(body, hint, false).ty();
                        self.add_typing(node, t)
                    }
                    None => self.add_typing(node, Ty::Nil),
                }
            }

            "ensure" => {
                let mut body_ivars = None;
                let body_type = node.child_node(0).map(|b| {
                    let pair = self.synthesize(b, None, false);
                    body_ivars = Some(pair.constr.type_env().narrowed_ivars.clone());
                    pair.ty()
                });
                if let Some(ensure_body) = node.child_node(1) {
                    let ensure_constr = self.widened_by(node.child_node(0)).for_branch(node, None);
                    ensure_constr.synthesize(ensure_body, None, false);
                }
                self.after_ensure(body_ivars, node.child_node(1))
                    .add_typing(node, body_type.unwrap_or(Ty::Nil))
            }

            "masgn" => self.type_masgn(node),

            "for" => self.synthesize_for(node, hint),

            "while" | "until" => self.synthesize_while(node, hint),

            "while_post" | "until_post" => {
                let cond = node.child_node(0).expect("condition");
                let cond_constr = self.synthesize(cond, None, false).constr;
                match node.child_node(1) {
                    Some(body) => {
                        let env = cond_constr.type_env();
                        let env =
                            env.merge_locals(&env.pin_local_variables(None), &Default::default());
                        // The body runs before the condition.
                        let env = env.with_ivars(self.type_env().narrowed_ivars.clone());
                        let for_loop = cond_constr
                            .update_type_env(env)
                            .for_branch(body, Some(Some(BreakContext::of_loop(hint))));
                        let body_pair = for_loop.synthesize(body, None, false);
                        let env = cond_constr.type_env().join(&[
                            cond_constr.type_env().clone(),
                            body_pair.constr.type_env().clone(),
                        ]);
                        let constr = cond_constr.update_type_env(env);
                        let ty = constr.loop_type(Ty::Nil, Some(body));
                        constr.add_typing(node, ty)
                    }
                    None => cond_constr.add_typing(node, Ty::Nil),
                }
            }

            "irange" | "erange" => {
                let mut constr = self.clone();
                let begin_type = match node.child_node(0) {
                    Some(b) => {
                        let p = constr.synthesize(b, None, false);
                        constr = p.constr.clone();
                        p.ty()
                    }
                    None => Ty::Nil,
                };
                let end_type = match node.child_node(1) {
                    Some(e) => {
                        let p = constr.synthesize(e, None, false);
                        constr = p.constr.clone();
                        p.ty()
                    }
                    None => Ty::Nil,
                };
                let ty = RANGE.instance_type(vec![Ty::union(vec![begin_type, end_type])]);
                constr.add_typing(node, ty)
            }

            "regexp" => {
                for child in each_child_node(node) {
                    self.synthesize(child, None, false);
                }
                self.add_typing(node, REGEXP.instance_type(vec![]))
            }

            "regopt" => self.add_typing(node, Ty::Any),

            "nth_ref" => {
                self.add_typing(node, Ty::union(vec![STRING.instance_type(vec![]), Ty::Nil]))
            }

            "back_ref" => {
                let gvar = self.make_node(node, "gvar", node.children.clone());
                self.synthesize(gvar, hint, false)
            }

            "or_asgn" | "and_asgn" => self.synthesize_or_and_asgn(node, hint),

            "defined?" => {
                self.type_any_rec(node, true);
                self.add_typing(node, Ty::union(vec![STRING.instance_type(vec![]), Ty::Nil]))
            }

            "gvasgn" => {
                let name = sym(node, 0).unwrap_or("");
                let rhs = node.child_node(1).expect("gvasgn value");
                let lhs_type = self.type_env().var(name);
                let pair = self.synthesize(rhs, lhs_type.as_ref(), false);
                let rhs_type = pair.ty();
                pair.constr
                    .check_deprecation_global(name, node, node.loc.get("name"));
                let p = pair.constr.gvasgn(node, rhs_type);
                let ty = p.ty();
                p.constr.add_typing(node, ty)
            }

            "gvar" => {
                let name = sym(node, 0).unwrap_or("");
                self.check_deprecation_global(name, node, node.expression());
                match self.type_env().var(name) {
                    Some(t) => self.add_typing(node, t),
                    None => self.fallback_to_any(
                        node,
                        Some(RubyDiagnostic::new(
                            node,
                            Kind::UnknownGlobalVariable {
                                name: name.to_string(),
                            },
                        )),
                    ),
                }
            }

            "block_pass" => self.synthesize_block_pass(node, hint),

            "blockarg" => {
                for child in each_child_node(node) {
                    self.synthesize(child, None, false);
                }
                self.typing.bind(node, || {
                    sym(node, 0)
                        .and_then(|name| self.type_env().var(name))
                        .unwrap_or(Ty::Any)
                });
                self.add_typing(node, Ty::Any)
            }

            "cvasgn" => {
                let name = sym(node, 0).unwrap_or("");
                let rhs = node.child_node(1).expect("cvasgn value");
                let pair = self.synthesize(rhs, hint, false);
                let ty = pair.ty();
                match self.class_variable_type(name) {
                    Some(var_type) => {
                        let result = pair.constr.check_relation0(&ty, &var_type);
                        if result.success() {
                            pair.constr.add_typing(node, ty)
                        } else {
                            self.fallback_to_any(
                                node,
                                Some(RubyDiagnostic::new(
                                    node,
                                    Kind::IncompatibleAssignment {
                                        lhs_type: var_type,
                                        rhs_type: ty,
                                        result,
                                    },
                                )),
                            )
                        }
                    }
                    None => self.fallback_to_any(node, None),
                }
            }

            "cvar" => {
                let name = sym(node, 0).unwrap_or("");
                match self.class_variable_type(name) {
                    Some(t) => self.add_typing(node, t),
                    None => self.fallback_to_any(node, None),
                }
            }

            "alias" => self.add_typing(node, Ty::Nil),

            "splat" => {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::UnsupportedSyntax {
                        message: Some("Unsupported splat node occurrence".to_string()),
                    },
                ));
                for child in each_child_node(node) {
                    self.synthesize(child, None, false);
                }
                self.add_typing(node, Ty::Any)
            }

            "args" => {
                let mut constr = self.clone();
                for child in each_child_node(node) {
                    constr = constr.synthesize(child, None, false).constr;
                }
                constr.add_typing(node, Ty::Any)
            }

            "assertion" => {
                let asserted_node = node.child_node(0).expect("asserted node");
                let comment = match node.children.get(1) {
                    Some(Value::TypeComment(c)) => c,
                    _ => return self.synthesize(asserted_node, hint, false),
                };
                match self.comment_types(comment, false) {
                    Some(Ok(types)) => {
                        let ty = types.into_iter().next().expect("one type").0;
                        let pair = self.synthesize(asserted_node, Some(&ty), false);
                        let actual = pair.ty();
                        if self.no_subtyping(&ty, &actual).is_some()
                            && self.no_subtyping(&actual, &ty).is_some()
                        {
                            self.add_error(RubyDiagnostic::new(
                                node,
                                Kind::FalseAssertion {
                                    assertion_type: ty.clone(),
                                    node_type: actual,
                                },
                            ));
                        }
                        pair.constr.add_typing(node, ty)
                    }
                    Some(Err(errors)) => {
                        self.add_rbs_errors(node, errors);
                        self.synthesize(asserted_node, hint, false)
                    }
                    None => self.synthesize(asserted_node, hint, false),
                }
            }

            "tapp" => {
                let sendish = node.child_node(0).expect("tapp call");
                let tapp = match node.children.get(1) {
                    Some(Value::TypeComment(c)) => {
                        if let Some(Err(errors)) = self.comment_types(c, true) {
                            self.add_rbs_errors(node, errors);
                        }
                        Some((c, node))
                    }
                    _ => None,
                };
                let pair = self.synthesize_sendish(sendish, hint, tapp);
                let ty = pair.ty();
                pair.constr.add_typing(node, ty)
            }

            "block" | "numblock" | "itblock" | "send" | "csend" => {
                self.synthesize_sendish(node, hint, None)
            }

            "forwarded_args" | "forward_arg" => self.add_typing(node, Ty::Any),

            _ => {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::UnsupportedSyntax { message: None },
                ));
                crate::json_results::unread(self, node);
                self.add_typing(node, Ty::Any)
            }
        }
    }

    /// The type of the class variable `name`, from the module definition.
    fn class_variable_type(&self, name: &str) -> Option<Ty> {
        let cvs = self.module_context().class_variables()?;
        cvs.iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| self.factory().ty(t))
    }

    fn synthesize_op_asgn(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        let lhs = node.child_node(0).expect("op_asgn lhs");
        let op = node.children[1].clone();
        let rhs = node.child_node(2).expect("op_asgn rhs");
        let var_kind = match lhs.ty {
            "lvasgn" => Some("lvar"),
            "ivasgn" => Some("ivar"),
            "cvasgn" => Some("cvar"),
            "gvasgn" => Some("gvar"),
            _ => None,
        };
        if let Some(var_kind) = var_kind {
            let var_node = Node::new(var_kind, lhs.children.clone(), lhs.loc.clone());
            let send_node = Node::new(
                "send",
                vec![var_node.into(), op, rhs.clone().into()],
                rhs.loc.clone(),
            );
            let new_node = self.make_node(
                node,
                lhs.ty,
                vec![lhs.children[0].clone(), send_node.into()],
            );
            let pair = self.synthesize(new_node, hint, false);
            let ty = pair.ty();
            return pair.constr.add_typing(node, ty);
        }
        if lhs.ty == "send" {
            let new_rhs = Node::new(
                "send",
                vec![lhs.clone().into(), op, rhs.clone().into()],
                rhs.loc.clone(),
            );
            let mut children = vec![
                lhs.children[0].clone(),
                Value::Sym(format!("{}=", sym(lhs, 1).unwrap_or(""))),
            ];
            children.extend(lhs.children.iter().skip(2).cloned());
            children.push(new_rhs.into());
            let new_node = self.make_node(lhs, "send", children);
            let pair = self.synthesize(new_node, hint, false);
            let ty = pair.ty();
            return pair.constr.add_typing(node, ty);
        }
        let pair = self.synthesize(rhs, None, false);
        pair.constr.add_typing(node, Ty::Any)
    }

    fn synthesize_or_and_asgn(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        let asgn = node.child_node(0).expect("asgn");
        let rhs = node.child_node(1).expect("rhs");
        match asgn.ty {
            // Steep reads `x ||= y` on a local as `x = y`, which leaves out
            // the value that x keeps. The local's type is what a caller of
            // `--exact-joins` reads, so it is the one of `x = x || y` there.
            "lvasgn" if crate::exact_joins::enabled() => {
                let name = asgn.children[0].clone();
                let value = if self.type_env().var(sym(asgn, 0).unwrap_or("")).is_some() {
                    let read = self.make_node(asgn, "lvar", vec![name.clone()]);
                    let ty = if node.ty == "or_asgn" { "or" } else { "and" };
                    self.make_node(node, ty, vec![read.clone().into(), rhs.clone().into()])
                } else {
                    rhs
                };
                let write = self.make_node(asgn, "lvasgn", vec![name, value.clone().into()]);
                let pair = self.synthesize(write, hint, false);
                let ty = pair.ty();
                pair.constr.add_typing(asgn, ty)
            }
            "lvasgn" | "ivasgn" | "gvasgn" => {
                let pair = self.synthesize(rhs, hint, false);
                let ty = pair.ty();
                match asgn.ty {
                    "lvasgn" => pair.constr.lvasgn(asgn, ty),
                    "ivasgn" if crate::narrow_ivars::enabled() => {
                        let kept = self.type_env().ivar(sym(asgn, 0).unwrap_or(""));
                        let unsaid = ivar_flow::may_be_unsaid_nil(&self.typing, rhs);
                        pair.constr.ivar_op_asgn(node.ty, asgn, kept, ty, unsaid)
                    }
                    "ivasgn" => pair.constr.ivasgn(asgn, ty),
                    _ => pair.constr.gvasgn(asgn, ty),
                }
            }
            "send" => {
                let mut children = asgn.children.clone();
                children[1] = Value::Sym(format!("{}=", sym(asgn, 1).unwrap_or("")));
                children.push(rhs.clone().into());
                let rhs_ = Node::new("send", children, node.loc.clone());
                let ty = if node.ty == "or_asgn" { "or" } else { "and" };
                let node_ = self.make_node(node, ty, vec![asgn.clone().into(), rhs_.into()]);
                self.synthesize(node_, hint, false)
            }
            _ => self.fallback_to_any(node, None),
        }
    }

    fn synthesize_super(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        let args: Vec<&'a Node> = node.children.iter().filter_map(Value::node).collect();
        // Steep asks `self_type && method_context!.method`, so a `super`
        // outside any method raises rather than falling back to `untyped`.
        let mc = self.method_context_or_raise().clone();
        match Some(mc).filter(|m| m.method.is_some()) {
            Some(mc) => match &mc.super_method {
                Some(super_def) => {
                    let method_name = mc
                        .name
                        .as_ref()
                        .map(|n| n.method_name().to_string())
                        .unwrap_or_else(|| {
                            Self::raise_runtime_error("method context must have a name")
                        });
                    let super_method = Entry {
                        method_name: method_name.clone(),
                        private_method: true,
                        overloads: Some(
                            super_def
                                .defs
                                .iter()
                                .map(|d| MethodOverload {
                                    method_type: self.factory().method_type(&d.ty),
                                    method_defs: vec![d.clone()],
                                })
                                .collect::<Vec<_>>()
                                .into(),
                        ),
                    };
                    let self_type = self.self_type().clone();
                    match self.type_method_call(
                        node,
                        &method_name,
                        &self_type,
                        &super_method,
                        &args,
                        None,
                        None,
                        None,
                        hint,
                    ) {
                        Some((call, constr)) => constr.add_call(call, None),
                        None => {
                            let error = RubyDiagnostic::new(
                                node,
                                Kind::UnresolvedOverloading {
                                    receiver_type: self_type,
                                    method_name,
                                    method_types: super_method.method_types(),
                                },
                            );
                            let constr = self.synthesize_children(node, &[]);
                            constr.fallback_to_any(node, Some(error))
                        }
                    }
                }
                None => {
                    let method = mc.name.as_ref().map(|n| n.method_name().to_string());
                    self.type_check_untyped_args(&args).fallback_to_any(
                        node,
                        Some(RubyDiagnostic::new(node, Kind::UnexpectedSuper { method })),
                    )
                }
            },
            None => self
                .type_check_untyped_args(&args)
                .fallback_to_any(node, None),
        }
    }

    fn method_body_error(
        &self,
        node: &'a Node,
        expected: Ty,
        actual: Ty,
        result: crate::types::subtyping::result::Res,
        new: &TypeConstruction<'c, 'a>,
    ) {
        let mc = new.method_context().expect("method context");
        if mc.attribute_setter() {
            self.add_error(RubyDiagnostic::new(
                node,
                Kind::SetterBodyTypeMismatch {
                    expected,
                    actual,
                    result,
                    method_name: mc
                        .name
                        .as_ref()
                        .map(|n| n.method_name().to_string())
                        .unwrap_or_default(),
                },
            ));
        } else {
            self.add_error(RubyDiagnostic::new(
                node,
                Kind::MethodBodyTypeMismatch {
                    expected,
                    actual,
                    result,
                },
            ));
        }
    }

    fn synthesize_def(&self, node: &'a Node) -> Pair<'c, 'a> {
        let name = sym(node, 0).unwrap_or("").to_string();
        let args_node = node.child_node(1).expect("def args");
        let body_node = node.child_node(2);
        let mc = self.module_context().clone();
        let new = self.for_new_method(
            &name,
            node,
            Some(mc.instance_type.clone()),
            mc.instance_definition.clone(),
        );
        new.set_cursor_contexts(node);
        new.with_bounds(|| {
            let new = new.synthesize_children(args_node, &[]);
            let return_type_declared = new
                .method_context()
                .and_then(|m| m.return_type.clone())
                .unwrap_or(Ty::Any);
            let return_type = self.expand_alias(&return_type_declared);
            match body_node {
                Some(body) => {
                    if !matches!(return_type, Ty::Void) {
                        new.check_node(
                            body,
                            &return_type,
                            &mut Constraints::empty(),
                            |_, actual, result| {
                                self.method_body_error(
                                    node,
                                    return_type_declared.clone(),
                                    actual.clone(),
                                    result,
                                    &new,
                                );
                            },
                        );
                    } else {
                        new.synthesize(body, None, false);
                    }
                }
                None => {
                    if !matches!(return_type, Ty::Void) {
                        let result = self.check_relation0(&Ty::Nil, &return_type);
                        if result.failure() {
                            self.method_body_error(
                                node,
                                return_type_declared.clone(),
                                Ty::Nil,
                                result,
                                &new,
                            );
                        }
                    }
                }
            }
        });
        crate::json_results::body(&new, node, body_node);
        mc.add_instance_method(&name);
        self.add_typing(node, SYMBOL.instance_type(vec![]))
    }

    fn synthesize_defs(&self, node: &'a Node) -> Pair<'c, 'a> {
        let receiver = node.child_node(0).expect("defs receiver");
        let name = sym(node, 1).unwrap_or("").to_string();
        let self_type = self.expand_self(self.synthesize(receiver, None, false).ty());
        let definitions = &self.hierarchy().definitions;
        let definition = match &self_type {
            Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            } => Some(self.raise_on(definitions.build_instance(name))),
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => Some(self.raise_on(definitions.build_singleton(name))),
            _ => None,
        };
        let args_node = node.child_node(2).expect("defs args");
        let new = self.for_new_method(&name, node, Some(self_type), definition);
        new.set_cursor_contexts(node);
        let new = new.synthesize_children(args_node, &[]);
        for arg in each_child_node(args_node) {
            new.synthesize(arg, None, false);
        }
        if let Some(body) = node.child_node(3) {
            let declared = new
                .method_context()
                .and_then(|m| m.return_type.clone())
                .unwrap_or(Ty::Any);
            let return_type = self.expand_alias(&declared);
            if !matches!(return_type, Ty::Void) {
                new.check_node(
                    body,
                    &return_type,
                    &mut Constraints::empty(),
                    |expected, actual, result| {
                        self.add_error(RubyDiagnostic::new(
                            node,
                            Kind::MethodBodyTypeMismatch {
                                expected: expected.clone(),
                                actual: actual.clone(),
                                result,
                            },
                        ));
                    },
                );
            } else {
                new.synthesize(body, None, false);
            }
        }
        crate::json_results::body(&new, node, node.child_node(3));
        if receiver.ty == "self" {
            self.module_context().add_module_method(&name);
        }
        self.add_typing(node, SYMBOL.instance_type(vec![]))
    }

    fn synthesize_class(&self, node: &'a Node) -> Pair<'c, 'a> {
        let name_node = node.child_node(0).expect("class name");
        let super_node = node.child_node(1);
        let mut constr = self.clone();
        let mut class_name = None;
        if name_node.ty == "const" {
            let (_, c, n) = self.synthesize_constant_decl(
                Some(name_node),
                name_node.child_node(0),
                sym(name_node, 1).unwrap_or(""),
                Some(&|| {
                    self.add_error(RubyDiagnostic::new(
                        name_node,
                        Kind::UnknownConstant {
                            name: const_name(name_node),
                            kind: ConstantKind::Class,
                        },
                    ))
                }),
            );
            constr = c;
            class_name = n;
            if let Some(n) = &class_name {
                self.check_deprecation_constant(n, name_node, name_node.expression());
            }
        } else {
            constr = constr.synthesize(name_node, None, false).constr;
        }

        let mut super_name = None;
        if let Some(super_node) = super_node {
            if super_node.ty == "const" {
                let (_, c, n) = constr.synthesize_constant(
                    Some(super_node),
                    super_node.child_node(0),
                    sym(super_node, 1).unwrap_or(""),
                    Some(&|| {
                        self.add_error(RubyDiagnostic::new(
                            super_node,
                            Kind::UnknownConstant {
                                name: const_name(super_node),
                                kind: ConstantKind::Class,
                            },
                        ))
                    }),
                );
                let _ = c;
                super_name = n;
            } else {
                constr.synthesize(super_node, None, false);
            }
        }

        let constructor = self.for_class(node, class_name.as_ref(), super_name.as_ref());
        constructor.with_bounds(|| {
            let module_type = constructor.module_context().module_type.clone();
            let constructor = constructor.add_typing(name_node, module_type).constr;
            constructor.set_cursor_contexts(node);
            if let Some(body) = node.child_node(2) {
                constructor.synthesize(body, None, false);
            }
            if let Some(implement) = &constructor.module_context().implement_name
                && !Self::namespace_module(node)
            {
                constructor.validate_method_definitions(node, &implement.name);
            }
        });
        self.add_typing(node, Ty::Nil)
    }

    fn synthesize_module(&self, node: &'a Node) -> Pair<'c, 'a> {
        let name_node = node.child_node(0).expect("module name");
        let mut module_name = None;
        if name_node.ty == "const" {
            let (_, _, n) = self.synthesize_constant_decl(
                Some(name_node),
                name_node.child_node(0),
                sym(name_node, 1).unwrap_or(""),
                Some(&|| {
                    self.add_error(RubyDiagnostic::new(
                        name_node,
                        Kind::UnknownConstant {
                            name: const_name(name_node),
                            kind: ConstantKind::Module,
                        },
                    ))
                }),
            );
            module_name = n;
            if let Some(n) = &module_name {
                self.check_deprecation_constant(n, name_node, name_node.expression());
            }
        } else {
            self.synthesize(name_node, None, false);
        }

        let constructor = self.for_module(node, module_name.as_ref());
        constructor.with_bounds(|| {
            let module_type = constructor.module_context().module_type.clone();
            let constructor = constructor.add_typing(name_node, module_type).constr;
            constructor.set_cursor_contexts(node);
            if let Some(body) = node.child_node(1) {
                constructor.synthesize(body, None, false);
            }
            if let Some(implement) = &constructor.module_context().implement_name
                && !Self::namespace_module(node)
            {
                constructor.validate_method_definitions(node, &implement.name);
            }
        });
        self.add_typing(node, Ty::Nil)
    }

    fn synthesize_sclass(&self, node: &'a Node) -> Pair<'c, 'a> {
        let pair = self.synthesize(node.child_node(0).expect("sclass receiver"), None, false);
        let ty = pair.ty();
        let constr = pair.constr;
        match self.for_sclass(node, &ty) {
            None => {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::UnsupportedSyntax {
                        message: Some(format!(
                            "sclass receiver must be instance type or singleton type, but type given `{ty}`"
                        )),
                    },
                ));
                constr.add_typing(node, Ty::Nil)
            }
            Some(constructor) => {
                constructor.set_cursor_contexts(node);
                constructor.with_bounds(|| {
                    if let Some(body) = node.child_node(1) {
                        constructor.synthesize(body, None, false);
                    }
                    let inner = constructor.module_context();
                    if let (Some(idef), Some(mdef)) = (
                        &inner.instance_definition,
                        &self.module_context().module_definition,
                    ) && idef.type_name == mdef.type_name
                    {
                        let names: Vec<String> = inner.defined_instance_methods.borrow().clone();
                        for n in names {
                            self.module_context().add_module_method(&n);
                        }
                    }
                });
                constr.add_typing(node, Ty::Nil)
            }
        }
    }

    fn synthesize_yield(&self, node: &'a Node) -> Pair<'c, 'a> {
        let args: Vec<&'a Node> = node.children.iter().filter_map(Value::node).collect();
        let Some(mc) = self.method_context().cloned() else {
            return self.fallback_to_any(node, None);
        };
        let Some(method_type) = &mc.method_type else {
            return self.fallback_to_any(node, None);
        };
        if let Some(block_type) = mc.block_type() {
            if block_type.ty.params.is_some() {
                let proc_type = Proc {
                    ty: block_type.ty.clone(),
                    block: None,
                    self_type: block_type.self_type.clone(),
                };
                let send_args = SendArgs::of_proc(node, args.clone(), &proc_type).expect("params");
                let mut errors = Vec::new();
                let constr =
                    self.type_check_args(None, &send_args, &mut Constraints::new(&[]), &mut errors);
                for e in errors {
                    self.add_error(e);
                }
                let _ = constr;
            } else {
                self.type_check_untyped_args(&args);
            }
            self.add_typing(node, block_type.ty.return_type.clone())
        } else if method_type.ty.params.is_some() {
            self.add_error(RubyDiagnostic::new(node, Kind::UnexpectedYield));
            self.fallback_to_any(node, None)
        } else {
            self.type_check_untyped_args(&args);
            self.add_typing(node, Ty::Any)
        }
    }

    fn synthesize_and(&self, node: &'a Node, hint: Option<&Ty>, condition: bool) -> Pair<'c, 'a> {
        let left_node = node.child_node(0).expect("left");
        let right_node = node.child_node(1).expect("right");
        let left = self.synthesize(left_node, hint, true);
        let constr = left.constr.clone();
        let interpreter = self.interpreter();
        let (left_truthy, left_falsy) = interpreter.eval(constr.type_env(), left_node);

        let right = constr
            .update_type_env(left_truthy.env.clone())
            .for_branch(right_node, None)
            .synthesize(right_node, hint, true);
        let right_type = logical_operand_type(&right.ty, condition);
        let constr = right.constr;
        let (right_truthy, right_falsy) = interpreter.eval(constr.type_env(), right_node);

        let (env, mut ty) = if left_truthy.unreachable {
            (left_falsy.env.clone(), left_falsy.ty.clone())
        } else if left_falsy.unreachable {
            (constr.type_env().clone(), right_type)
        } else if right_truthy.unreachable && right_falsy.unreachable {
            (left_falsy.env.clone(), left_falsy.ty.clone())
        } else {
            let env = self
                .type_env()
                .join(&[left_falsy.env.clone(), constr.type_env().clone()]);
            let mut ty = Ty::union(vec![left_falsy.ty.clone(), right_type]);
            if !matches!(ty, Ty::Any) && self.check_relation0(&ty, &Ty::Boolean).success() {
                ty = Ty::Boolean;
            }
            (env, ty)
        };
        let node_type = if condition {
            NodeType::Env {
                truthy: right_truthy.env.clone(),
                falsy: self
                    .type_env()
                    .join(&[left_falsy.env.clone(), right_falsy.env.clone()]),
                ty: std::mem::replace(&mut ty, Ty::Any),
            }
        } else {
            NodeType::Plain(ty)
        };
        constr.update_type_env(env).add_node_type(node, node_type)
    }

    fn synthesize_or(&self, node: &'a Node, hint: Option<&Ty>, condition: bool) -> Pair<'c, 'a> {
        let left_node = node.child_node(0).expect("left");
        let right_node = node.child_node(1).expect("right");
        let left_hint = hint.map(|h| {
            self.union_type_unify(vec![h.clone(), Ty::Nil, Ty::Literal(Lit::Bool(false))])
        });
        let left = self.synthesize(left_node, left_hint.as_ref(), true);
        let constr = left.constr.clone();
        let interpreter = self.interpreter();
        let (left_truthy, left_falsy) = interpreter.eval(constr.type_env(), left_node);

        let right = constr
            .update_type_env(left_falsy.env.clone())
            .for_branch(right_node, None)
            .synthesize(right_node, Some(&left_truthy.ty), true);
        let right_type = logical_operand_type(&right.ty, condition);
        let constr = right.constr;
        let (right_truthy, right_falsy) = interpreter.eval(constr.type_env(), right_node);

        let (env, ty) = if left_falsy.unreachable {
            (left_truthy.env.clone(), left_truthy.ty.clone())
        } else if left_truthy.unreachable {
            (constr.type_env().clone(), right_type)
        } else if right_truthy.unreachable && right_falsy.unreachable {
            (left_truthy.env.clone(), left_truthy.ty.clone())
        } else {
            let env = self
                .type_env()
                .join(&[left_truthy.env.clone(), constr.type_env().clone()]);
            let mut ty = Ty::union(vec![left_truthy.ty.clone(), right_type]);
            if !matches!(ty, Ty::Any) && self.check_relation0(&ty, &Ty::Boolean).success() {
                ty = Ty::Boolean;
            }
            (env, ty)
        };
        let node_type = if condition {
            NodeType::Env {
                truthy: self
                    .type_env()
                    .join(&[left_truthy.env.clone(), right_truthy.env.clone()]),
                falsy: right_falsy.env.clone(),
                ty,
            }
        } else {
            NodeType::Plain(ty)
        };
        constr.update_type_env(env).add_node_type(node, node_type)
    }

    fn synthesize_if(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        let cond = node.child_node(0).expect("if condition");
        let true_clause = node.child_node(1);
        let false_clause = node.child_node(2);
        let constr = self.synthesize(cond, None, true).constr;
        let interpreter = constr.interpreter();
        let (truthy, falsy) = interpreter.eval(constr.type_env(), cond);

        let true_pair = true_clause.map(|c| {
            constr
                .update_type_env(truthy.env.clone())
                .for_branch(c, None)
                .synthesize(c, hint, false)
        });
        let false_pair = false_clause.map(|c| {
            constr
                .update_type_env(falsy.env.clone())
                .for_branch(c, None)
                .synthesize(c, hint, false)
        });

        let mut envs: Vec<TypeEnv<'a>> = Vec::new();
        if !truthy.unreachable {
            match &true_pair {
                Some(p) => {
                    if !matches!(p.ty.ty(), Ty::Bot) {
                        envs.push(p.constr.type_env().clone());
                    }
                }
                None => envs.push(truthy.env.clone()),
            }
        }
        match &false_pair {
            Some(p) => {
                if !falsy.unreachable && !matches!(p.ty.ty(), Ty::Bot) {
                    envs.push(p.constr.type_env().clone());
                }
            }
            None => envs.push(falsy.env.clone()),
        }
        let env = constr.type_env().join(&envs);
        let constr = constr.update_type_env(env);

        let text = &self.source().text;
        let keyword_source = |loc: &crate::ruby::ast::Map| -> Option<String> {
            loc.get("keyword")
                .map(|r| String::from_utf8_lossy(&text[r.start..r.end]).into_owned())
        };
        if truthy.unreachable
            && let Some(tc) = true_clause
        {
            let (_, _, _, loc) = deconstruct_if_node(node).expect("if");
            let location = match keyword_source(loc).as_deref() {
                Some("if") | Some("elsif") => loc.get("begin").or(loc.get("keyword")),
                Some("unless") => loc.get("else"),
                Some(_) => None,
                None => tc.expression(),
            };
            self.add_error(RubyDiagnostic::at(
                Some(tc),
                location,
                Kind::UnreachableBranch,
            ));
        }
        if falsy.unreachable
            && let Some(fc) = false_clause
        {
            let (_, _, _, loc) = deconstruct_if_node(node).expect("if");
            let location = match keyword_source(loc).as_deref() {
                Some("if") | Some("elsif") => loc.get("else"),
                Some("unless") => loc.get("begin").or(loc.get("keyword")),
                Some(_) => None,
                None => fc.expression(),
            };
            self.add_error(RubyDiagnostic::at(
                Some(fc),
                location,
                Kind::UnreachableBranch,
            ));
        }

        let node_type = self.union_type_unify(vec![
            true_pair.as_ref().map(|p| p.ty()).unwrap_or(Ty::Nil),
            false_pair.as_ref().map(|p| p.ty()).unwrap_or(Ty::Nil),
        ]);
        constr.add_typing(node, node_type)
    }

    fn synthesize_case(&self, node: &'a Node, hint: Option<&Ty>, condition: bool) -> Pair<'c, 'a> {
        let cond = node.child_node(0);
        let n = node.children.len();
        let whens: Vec<&'a Node> = node.children[1..n - 1]
            .iter()
            .filter_map(Value::node)
            .collect();
        let els = node.children[n - 1].node();
        let constr = self.clone();
        let interpreter = self.interpreter();

        let (types, envs) = if cond.is_some() {
            case_when::type_check(&constr, node, &interpreter, hint, condition).unwrap_or_default()
        } else {
            let mut branch_results: Vec<Pair<'c, 'a>> = Vec::new();
            let mut condition_constr = constr.clone();
            for when_clause in &whens {
                let when_clause_constr = condition_constr.clone();
                let mut body_envs: Vec<TypeEnv<'a>> = Vec::new();
                let wn = when_clause.children.len();
                let tests: Vec<&'a Node> = when_clause.children[..wn - 1]
                    .iter()
                    .filter_map(Value::node)
                    .collect();
                let body = when_clause.children[wn - 1].node();
                let mut branch_reachable = false;
                for test in tests {
                    condition_constr = condition_constr.synthesize(test, None, true).constr;
                    let (truthy, falsy) = interpreter.eval(condition_constr.type_env(), test);
                    condition_constr = condition_constr.update_type_env(falsy.env.clone());
                    body_envs.push(truthy.env.clone());
                    branch_reachable = branch_reachable || !truthy.unreachable;
                }
                let branch_result = match body {
                    Some(body) => {
                        let env = when_clause_constr.type_env().join(&body_envs);
                        when_clause_constr
                            .update_type_env(env)
                            .for_branch(body, None)
                            .synthesize(body, hint, false)
                    }
                    None => Pair::new(Ty::Nil, when_clause_constr.clone()),
                };
                if !branch_reachable && !matches!(branch_result.ty.ty(), Ty::Bot) {
                    self.add_error(RubyDiagnostic::at(
                        Some(when_clause),
                        when_clause.loc.get("keyword"),
                        Kind::UnreachableValueBranch {
                            ty: branch_result.ty(),
                        },
                    ));
                }
                branch_results.push(branch_result);
            }
            match els {
                Some(e) => branch_results.push(condition_constr.synthesize(e, hint, false)),
                None => branch_results.push(Pair::new(Ty::Nil, condition_constr.clone())),
            }
            branch_results.retain(|r| !matches!(r.ty.ty(), Ty::Bot));
            (
                branch_results.iter().map(|r| r.ty()).collect(),
                branch_results
                    .iter()
                    .map(|r| r.constr.type_env().clone())
                    .collect(),
            )
        };
        let env = constr.type_env().join(&envs);
        let constr = constr.update_type_env(env);
        let ty = self.union_type_unify(types);
        constr.add_typing(node, ty)
    }

    fn synthesize_rescue(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        let n = node.children.len();
        let body = node.child_node(0);
        let resbodies: Vec<&'a Node> = node.children[1..n - 1]
            .iter()
            .filter_map(Value::node)
            .collect();
        let else_node = node.children[n - 1].node();
        let body_pair = body.map(|b| self.synthesize(b, hint, false));
        let body_constr = match &body_pair {
            Some(p) => self.update_type_env(
                self.type_env()
                    .join(&[self.type_env().clone(), p.constr.type_env().clone()]),
            ),
            None => self.clone(),
        }
        .widened_by(body);

        let mut resbody_pairs: Vec<Pair<'c, 'a>> = Vec::new();
        for resbody in resbodies {
            let exn_classes = resbody.child_node(0);
            let assignment = resbody.child_node(1);
            let rbody = resbody.child_node(2);
            let exn_types: Option<Vec<Ty>> = exn_classes.and_then(|e| {
                (e.ty == "array").then(|| {
                    each_child_node(e)
                        .map(|c| self.synthesize(c, None, false).ty())
                        .collect()
                })
            });
            let var_name = assignment
                .and_then(|a| (a.ty == "lvasgn").then(|| sym(a, 0).unwrap_or("").to_string()));
            let branch = body_constr.for_branch(resbody, None);
            let mut assignments: Vec<(String, Ty)> = Vec::new();
            match (&exn_classes, &var_name, &exn_types) {
                (Some(_), Some(v), Some(types)) => {
                    let instance_types: Vec<Ty> = types
                        .iter()
                        .map(|t| {
                            let t = self.expand_alias(t);
                            match t {
                                Ty::Name {
                                    kind: NameKind::Singleton,
                                    ..
                                } => self.to_instance_type(&t),
                                _ => Ty::Any,
                            }
                        })
                        .collect();
                    assignments.push((v.clone(), Ty::union(instance_types)));
                }
                (_, Some(v), _) => assignments.push((v.clone(), Ty::Any)),
                _ => {}
            }
            if let (Some(node), Some((_, ty))) = (assignment, assignments.first()) {
                self.typing.bind(node, || ty.clone());
            }
            let env = branch.type_env().assign_local_variables(&assignments);
            let resbody_construction = branch.update_type_env(env);
            let pair = match rbody {
                Some(b) => resbody_construction.synthesize(b, hint, false),
                None => Pair::new(Ty::Nil, body_constr.clone()),
            };
            resbody_pairs.push(pair);
        }
        // Steep means the arms that raise, and takes untyped for one of them.
        let untyped_arms: Vec<TypeEnv<'a>> = resbody_pairs
            .iter()
            .filter(|p| crate::narrow_ivars::enabled() && matches!(p.ty(), Ty::Any))
            .map(|p| p.constr.type_env().clone())
            .collect();
        resbody_pairs.retain(|p| {
            crate::exact_joins::enabled() && matches!(p.ty(), Ty::Any)
                || self.no_subtyping(&p.ty(), &Ty::Bot).is_some()
        });
        let resbody_types: Vec<Ty> = resbody_pairs.iter().map(|p| p.ty()).collect();
        let resbody_envs: Vec<TypeEnv<'a>> = resbody_pairs
            .iter()
            .map(|p| p.constr.type_env().clone())
            .collect();
        let else_constr = body_pair
            .as_ref()
            .map(|p| p.constr.clone())
            .unwrap_or_else(|| self.clone());

        match else_node {
            Some(e) => {
                let p = else_constr.for_branch(e, None).synthesize(e, hint, false);
                let else_type = p.ty();
                let else_constr = p.constr;
                let mut envs = resbody_envs.clone();
                envs.push(else_constr.type_env().clone());
                let env = else_constr
                    .type_env()
                    .join(&envs)
                    .with_ivars_of_all(&untyped_arms);
                let mut types = vec![else_type];
                types.extend(resbody_types);
                else_constr
                    .update_type_env(env)
                    .add_typing(node, Ty::union(types))
            }
            None => {
                if resbody_types.is_empty() {
                    let constr = body_pair
                        .as_ref()
                        .map(|p| p.constr.clone())
                        .unwrap_or_else(|| self.clone());
                    let env = constr.type_env().with_ivars_of_all(&untyped_arms);
                    let constr = constr.update_type_env(env);
                    constr.add_typing(node, body_pair.as_ref().map(|p| p.ty()).unwrap_or(Ty::Nil))
                } else {
                    let mut envs = resbody_envs.clone();
                    envs.push(else_constr.type_env().clone());
                    let env = self
                        .type_env()
                        .join(&envs)
                        .with_ivars_of_all(&untyped_arms);
                    let mut types: Vec<Ty> =
                        body_pair.as_ref().map(|p| p.ty()).into_iter().collect();
                    types.extend(resbody_types);
                    self.update_type_env(env).add_typing(node, Ty::union(types))
                }
            }
        }
    }

    fn synthesize_for(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        let asgn = node.child_node(0).expect("for variable");
        let collection = node.child_node(1).expect("for collection");
        let body = node.child_node(2);
        let pair = self.synthesize(collection, None, false);
        let collection_type = self.expand_self(pair.ty());
        let constr = pair.constr;
        let collection_env = constr.type_env().clone();

        let mut var_type: Option<Ty> = None;
        if let Ty::Any = collection_type {
            var_type = Some(Ty::Any);
        } else if let Some(each) = self.calculate_method(&collection_type, "each", true) {
            let method_type = each.method_types().into_iter().find(|t| match &t.block {
                Some(b) => match &b.ty.params {
                    Some(p) => !p.flat_unnamed_params().is_empty(),
                    None => true,
                },
                None => false,
            });
            if let Some(mt) = method_type
                && let Some(block) = &mt.block
            {
                var_type =
                    Some(
                        match block.ty.params.as_ref().and_then(|p| {
                            p.flat_unnamed_params().first().map(|(_, t)| (*t).clone())
                        }) {
                            Some(t) => t,
                            None => Ty::Any,
                        },
                    );
            }
        }
        let var_name = sym(asgn, 0).unwrap_or("").to_string();
        let loop_context = Some(BreakContext::of_loop(hint));

        match var_type {
            Some(var_type) => {
                self.typing.bind(asgn, || var_type.clone());
                let constr = match body {
                    Some(body) => {
                        let env = constr
                            .type_env()
                            .assign_local_variables(&[(var_name, var_type)]);
                        let pins = env.pin_local_variables(None);
                        let env = env.merge_locals(&pins, &Default::default());
                        let body_constr = constr.update_type_env(env);
                        let body_constr = body_constr
                            .with_context(body_constr.context.with_break_context(loop_context));
                        body_constr.set_cursor_body_context(node);
                        let body_pair = body_constr.synthesize(body, None, false);
                        let env = constr
                            .type_env()
                            .join(&[collection_env, body_pair.constr.type_env().clone()]);
                        constr.update_type_env(env)
                    }
                    None => self.clone(),
                };
                let ty = constr.loop_type(collection_type, body);
                constr.add_typing(node, ty)
            }
            None => {
                let constr = constr
                    .with_context(constr.context.with_break_context(loop_context))
                    .synthesize_children(node, &[Some(collection)]);
                let constr = constr.with_context(
                    constr
                        .context
                        .with_break_context(self.context.break_context.clone()),
                );
                constr.fallback_to_any(
                    node,
                    Some(RubyDiagnostic::new(
                        node,
                        Kind::NoMethod {
                            ty: collection_type,
                            method: "each".to_string(),
                        },
                    )),
                )
            }
        }
    }

    fn synthesize_while(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        let cond = node.child_node(0).expect("while condition");
        let body = node.child_node(1);
        let constr = self.synthesize(cond, None, true).constr;
        let interpreter = self.interpreter();
        let (truthy, falsy) = interpreter.eval(constr.type_env(), cond);
        let (body_env, exit_env) = if node.ty == "while" {
            (truthy.env.clone(), falsy.env.clone())
        } else {
            (falsy.env.clone(), truthy.env.clone())
        };
        let constr = match body {
            Some(body) => {
                let pins = body_env.pin_local_variables(None);
                let body_env = body_env.merge_locals(&pins, &Default::default());
                let body_pair = constr
                    .update_type_env(body_env)
                    .for_branch(body, Some(Some(BreakContext::of_loop(hint))))
                    .synthesize(body, None, false);
                let env = constr
                    .type_env()
                    .join(&[exit_env, body_pair.constr.type_env().clone()]);
                constr.update_type_env(env)
            }
            None => constr.update_type_env(exit_env),
        };
        let ty = constr.loop_type(Ty::Nil, body);
        constr.add_typing(node, ty)
    }

    fn synthesize_block_pass(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        let value_node = node.child_node(0);
        let mut constr = self.clone();
        let ty = match value_node {
            Some(value_node) => {
                let pair = self.synthesize(value_node, hint, false);
                let mut ty = pair.ty();
                constr = pair.constr;
                let method_instance = crate::types::builtin::METHOD
                    .instance_type_of(&ty)
                    .is_some();
                if let Some(Ty::Proc(hint_proc)) = hint {
                    if value_node.ty == "send"
                        && sym(value_node, 1) == Some("method")
                        && method_instance
                    {
                        let receiver_type = match value_node.child_node(0) {
                            Some(r) => self.typing.type_of(r).unwrap_or(Ty::Any),
                            None => self.self_type().clone(),
                        };
                        let method_name = value_node
                            .child_node(2)
                            .and_then(|n| n.children.first())
                            .and_then(|v| match v {
                                Value::Sym(s) => Some(s.clone()),
                                Value::Str(b) => Some(String::from_utf8_lossy(b).into_owned()),
                                _ => None,
                            })
                            .unwrap_or_default();
                        if let Some(method) =
                            self.calculate_method(&receiver_type, &method_name, true)
                            && let Some(mt) = method
                                .method_types()
                                .into_iter()
                                .find(|m| m.accept_one_arg())
                            && mt.type_params.is_empty()
                        {
                            ty = Ty::Proc(Box::new(Proc {
                                ty: mt.ty.clone(),
                                block: mt.block.as_deref().cloned(),
                                self_type: None,
                            }));
                        }
                    } else if value_node.ty == "sym"
                        && Ty::proc_one_arg(hint_proc)
                        && let Some(params) = &hint_proc.ty.params
                    {
                        {
                            {
                                let param_type = params.required()[0].clone();
                                match param_type {
                                    Ty::Any => ty = Ty::Any,
                                    _ => {
                                        let name = sym(value_node, 0).unwrap_or("");
                                        if let Some(method) =
                                            self.calculate_method(&param_type, name, true)
                                        {
                                            let return_types: Vec<Ty> = method
                                                .method_types()
                                                .into_iter()
                                                .filter(|mt| {
                                                    mt.ty
                                                        .params
                                                        .as_ref()
                                                        .is_none_or(|p| p.all_optional())
                                                })
                                                .map(|mt| mt.ty.return_type)
                                                .collect();
                                            if let Some(rt) = return_types.into_iter().next() {
                                                ty = Ty::Proc(Box::new(Proc {
                                                    ty: crate::types::Function::new(
                                                        Some(crate::types::Params::build(
                                                            vec![param_type.clone()],
                                                            vec![],
                                                            None,
                                                            vec![],
                                                            vec![],
                                                            None,
                                                        )),
                                                        rt,
                                                    ),
                                                    block: None,
                                                    self_type: None,
                                                }));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if !matches!(ty, Ty::Proc(_))
                    && crate::types::builtin::PROC.instance_type_of(&ty).is_none()
                {
                    ty = self.try_convert(&ty, "to_proc").unwrap_or(ty);
                }
                ty
            }
            None => {
                if let Some(t) = self.type_env().var(super::ANONYMOUS_BLOCK_PASSABLE_LVAR) {
                    t
                } else if let Some(block_type) =
                    self.method_context_or_raise().block_type().cloned()
                {
                    let t = Ty::Proc(Box::new(Proc {
                        ty: block_type.ty.clone(),
                        block: None,
                        self_type: block_type.self_type.clone(),
                    }));
                    if block_type.optional {
                        Ty::union(vec![t, Ty::Nil])
                    } else {
                        t
                    }
                } else {
                    Ty::Nil
                }
            }
        };
        let _ = constr;
        self.add_typing(node, ty)
    }

    fn synthesize_casgn(&self, node: &'a Node) -> Pair<'c, 'a> {
        let (constant_type, constr, constant_name) = self.synthesize_constant_decl(
            None,
            node.child_node(0),
            sym(node, 1).unwrap_or(""),
            Some(&|| {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::UnknownConstant {
                        name: crate::rbs::ast::TypeName::parse(sym(node, 1).unwrap_or("")),
                        kind: ConstantKind::Constant,
                    },
                ))
            }),
        );
        if let Some(name) = &constant_name {
            constr.check_deprecation_constant(name, node, node.loc.get("name"));
        }
        let value = node
            .children
            .last()
            .and_then(Value::node)
            .expect("casgn value");
        let pair = constr.synthesize(value, Some(&constant_type), false);
        let value_type = pair.ty();
        let constr = pair.constr;
        let result = self.check_relation0(&value_type, &constant_type);
        if result.failure() {
            self.add_error(RubyDiagnostic::new(
                node,
                Kind::IncompatibleAssignment {
                    lhs_type: constant_type.clone(),
                    rhs_type: value_type,
                    result,
                },
            ));
            constr.add_typing(node, constant_type)
        } else {
            constr.add_typing(node, value_type)
        }
    }
}

/// The name an `UnknownConstant` on a `const` node carries: the constant's
/// own name, which Steep passes as a symbol.
fn const_name(node: &Node) -> crate::rbs::ast::TypeName {
    crate::rbs::ast::TypeName::parse(sym(node, 1).unwrap_or(""))
}

impl<'c, 'a> Construction<'a> for TypeConstruction<'c, 'a> {
    fn type_env(&self) -> TypeEnv<'a> {
        self.context.type_env.clone()
    }

    fn with_type_env(&self, env: TypeEnv<'a>) -> Self {
        self.update_type_env(env)
    }

    fn synthesize(&self, node: &'a Node, hint: Option<&Ty>, condition: bool) -> (Ty, Self) {
        let p = TypeConstruction::synthesize(self, node, hint, condition);
        (p.ty(), p.constr)
    }

    fn for_branch(&self, node: &'a Node) -> Self {
        TypeConstruction::for_branch(self, node, None)
    }

    fn no_subtyping(&self, sub: &Ty, sup: &Ty) -> bool {
        TypeConstruction::no_subtyping(self, sub, sup).is_some()
    }

    fn typing(&self) -> Typing<'a> {
        self.typing.clone()
    }
}

/// A placeholder to keep the call record type in scope for the send file.
#[allow(dead_code)]
type Call<'a> = MethodCall<'a>;
