//! Steep's `TypeInference::LogicTypeInterpreter`
//! (`logic_type_interpreter.rb`): from a test expression and the types
//! its parts were given, the type environments on its truthy and falsy
//! branches, narrowed by `nil?`, `is_a?`, `===`, `==`, `<`, `!`, and the
//! truthiness of variables and pure calls.
//!
//! The boundary: it reads the types a `Typing` already holds and narrows
//! `TypeEnv`s; it types no node. A node Steep makes with `updated` is made
//! in the `NodeArena`.

use std::cell::RefCell;

use crate::ruby::ast::{Node, Value};
use crate::types::builtin::{FALSE_CLASS, NIL_CLASS, TRUE_CLASS};
use crate::types::subtyping::{Check, Constraints, Relation};
use crate::types::{BuilderConfig, Factory, Hierarchy, Lit, Logic, NameKind, Ty};
use crate::typing::{NodeType, Typing};

use super::multiple_assignment;
use super::node_arena::NodeArena;
use super::type_env::{SPECIAL_LVAR_NAMES, TypeEnv};

/// `LogicTypeInterpreter::Result`.
#[derive(Clone)]
pub struct LogicResult<'a> {
    pub env: TypeEnv<'a>,
    pub ty: Ty,
    pub unreachable: bool,
}

impl<'a> LogicResult<'a> {
    pub fn new(ty: Ty, env: TypeEnv<'a>, unreachable: bool) -> LogicResult<'a> {
        LogicResult {
            env,
            ty,
            unreachable,
        }
    }

    /// `update_env { ... }`.
    pub fn update_env(&self, env: TypeEnv<'a>) -> LogicResult<'a> {
        LogicResult {
            env,
            ty: self.ty.clone(),
            unreachable: self.unreachable,
        }
    }

    /// `update_type { ... }`.
    pub fn update_type(&self, ty: Ty) -> LogicResult<'a> {
        LogicResult {
            ty,
            env: self.env.clone(),
            unreachable: self.unreachable,
        }
    }

    /// `unreachable!`.
    pub fn unreachable(mut self) -> LogicResult<'a> {
        self.unreachable = true;
        self
    }
}

pub type Pair<'a> = (LogicResult<'a>, LogicResult<'a>);

const SINGLE: fn(Ty) -> Vec<Ty> = |t| vec![t];

fn sym0(node: &Node) -> Option<&str> {
    node.children.first().and_then(Value::sym)
}

fn union_or_bot(types: Vec<Ty>) -> Ty {
    if types.is_empty() {
        Ty::Bot
    } else {
        Ty::union(types)
    }
}

/// `LogicTypeInterpreter::RecordDiscriminant`: a variable whose type is a union, read by a literal
/// key as `value[:kind]`, with the types each member of the union holds under the key. `None` for
/// a member the key does not tell apart.
pub struct RecordDiscriminant {
    name: String,
    entries: Vec<(Ty, Option<Vec<Ty>>)>,
}

/// `LogicTypeInterpreter`.
pub struct LogicTypeInterpreter<'c, 'a> {
    pub subtyping: &'c RefCell<Check<'a>>,
    pub factory: &'a Factory<'a>,
    /// `subtyping.builder`, for `shape`.
    pub hierarchy: &'a dyn Hierarchy,
    pub typing: Typing<'a>,
    pub config: BuilderConfig,
    pub arena: &'a NodeArena,
}

impl<'c, 'a> LogicTypeInterpreter<'c, 'a> {
    /// `typing.type_of(node:)`. Steep raises `UnknownNodeError` on a node
    /// that was not typed, which is a bug in the caller; so does this.
    fn type_of(&self, node: &Node) -> Ty {
        self.typing.type_of(node).unwrap_or_else(|e| e.raise())
    }

    /// `guess_type_from_method(node)`.
    pub fn guess_type_from_method(node: &Node) -> Option<Ty> {
        if node.ty != "send" {
            return None;
        }
        let logic = match node.children.get(1).and_then(Value::sym)? {
            "is_a?" | "kind_of?" | "instance_of?" => Logic::ReceiverIsArg,
            "nil?" => Logic::ReceiverIsNil,
            "!" => Logic::Not,
            "===" => Logic::ArgIsReceiver,
            _ => return None,
        };
        Some(Ty::Logic(logic))
    }

    /// Whether the name alone says what a call gives: it is untyped, or its receiver is and
    /// `untyped_answers` gave the call a type. A `bool` from there says as much of the receiver
    /// as the untyped call that Steep reads.
    fn answered_by_name(&self, node: &Node, ty: &Ty) -> bool {
        matches!(ty, Ty::Any)
            || node
                .child_node(0)
                .is_some_and(|r| matches!(self.typing.type_of(r), Ok(Ty::Any)))
    }

    /// `eval(env:, node:)`.
    pub fn eval(&self, env: &TypeEnv<'a>, node: &'a Node) -> Pair<'a> {
        self.evaluate_node(env, node, None)
    }

    /// `evaluate_node(env:, node:, type:)`; `None` reads the typing.
    pub fn evaluate_node(
        &self,
        env: &TypeEnv<'a>,
        node: &'a Node,
        ty: Option<NodeType<'a>>,
    ) -> Pair<'a> {
        let ty = ty.unwrap_or_else(|| self.typing.node_type_of(node).unwrap_or_else(|e| e.raise()));
        let mut ty = match ty {
            NodeType::Env { truthy, falsy, ty } => {
                let (t, f) = self.factory.partition_union(&ty);
                return (
                    LogicResult::new(
                        t.clone().unwrap_or(Ty::Literal(Lit::Bool(true))),
                        truthy,
                        t.is_none(),
                    ),
                    LogicResult::new(
                        f.clone().unwrap_or(Ty::Literal(Lit::Bool(false))),
                        falsy,
                        f.is_none(),
                    ),
                );
            }
            NodeType::Plain(t) => t,
        };
        if let Ty::Bot = ty {
            return (
                LogicResult::new(ty.clone(), env.clone(), true),
                LogicResult::new(ty, env.clone(), true),
            );
        }
        if let Ty::Var(name) = &ty
            && let Some(b) = self.config.upper_bound(name)
        {
            ty = b.clone();
        }

        match node.ty {
            "lvar" => {
                let name = sym0(node).unwrap_or("").to_string();
                let (t, f) = self.factory.partition_union(&ty);
                let side = |part: Option<Ty>| match part {
                    Some(p) => LogicResult::new(
                        p.clone(),
                        env.refine_types(&[(name.clone(), p)], &[]),
                        false,
                    ),
                    None => LogicResult::new(ty.clone(), env.clone(), true),
                };
                return (side(t), side(f));
            }
            "lvasgn" => {
                if SPECIAL_LVAR_NAMES.contains(&sym0(node).unwrap_or("")) {
                    return (
                        LogicResult::new(ty.clone(), env.clone(), false),
                        LogicResult::new(ty, env.clone(), false),
                    );
                }
                return self.evaluate_assignment_pair(env, node);
            }
            "masgn" => return self.evaluate_assignment_pair(env, node),
            "ivar" if crate::narrow_ivars::enabled() => {
                let (t, f) = self.factory.partition_union(&ty);
                let side = |part: Option<Ty>| match part {
                    Some(p) => LogicResult::new(p.clone(), self.narrow_ivar(env, node, &p), false),
                    None => LogicResult::new(ty.clone(), env.clone(), true),
                };
                return (side(t), side(f));
            }
            "ivasgn" if crate::narrow_ivars::enabled() && node.child_node(1).is_some() => {
                return self.evaluate_assignment_pair(env, node);
            }
            "begin" => {
                let last = node
                    .children
                    .last()
                    .and_then(Value::node)
                    .expect("begin without children");
                return self.evaluate_node(env, last, None);
            }
            "csend" => {
                if self.answered_by_name(node, &ty) {
                    ty = Self::guess_type_from_method(node).unwrap_or(ty);
                }
                let receiver = node.child_node(0).expect("csend without a receiver");
                let (truthy_receiver, falsy_receiver) = self.evaluate_node(env, receiver, None);
                let (t, _) = self.factory.partition_union(&ty);
                // Steep evaluates `node.updated(:send)`, which shares the
                // children and is a new object: a pure-call lookup finds it
                // by structure, a typing lookup of the node itself does not.
                let send = self.arena.alloc(node.clone().updated("send"));
                let (mut truthy_result, falsy_result) =
                    self.evaluate_send(&truthy_receiver.env, send, node, false, t.unwrap_or(ty));
                if truthy_receiver.unreachable {
                    truthy_result = truthy_result.unreachable();
                }
                // The value of a safe call that is falsy is nil where its receiver
                // is, which Steep leaves out: `x&.size && y` gives the nil.
                let falsy_type = if crate::exact_joins::enabled() && !falsy_receiver.unreachable {
                    let called = (!falsy_result.unreachable).then(|| falsy_result.ty.clone());
                    Ty::union([Some(Ty::Nil), called].into_iter().flatten().collect())
                } else {
                    falsy_result.ty.clone()
                };
                let falsy_result = LogicResult::new(
                    falsy_type,
                    env.join(&[falsy_receiver.env, falsy_result.env.clone()]),
                    falsy_result.unreachable && falsy_receiver.unreachable,
                );
                return (truthy_result, falsy_result);
            }
            "send" => {
                if self.answered_by_name(node, &ty) {
                    ty = Self::guess_type_from_method(node).unwrap_or(ty);
                }
                if let Some(pair) = self.evaluate_send_opt(env, node, node, true, ty.clone()) {
                    return pair;
                }
            }
            _ => {}
        }

        let (t, f) = self.factory.partition_union(&ty);
        (
            LogicResult::new(t.clone().unwrap_or(Ty::Bot), env.clone(), t.is_none()),
            LogicResult::new(f.clone().unwrap_or(Ty::Bot), env.clone(), f.is_none()),
        )
    }

    fn evaluate_send(
        &self,
        env: &TypeEnv<'a>,
        node: &'a Node,
        kids: &'a Node,
        typed: bool,
        ty: Ty,
    ) -> Pair<'a> {
        match self.evaluate_send_opt(env, node, kids, typed, ty.clone()) {
            Some(p) => p,
            None => {
                let (t, f) = self.factory.partition_union(&ty);
                (
                    LogicResult::new(t.clone().unwrap_or(Ty::Bot), env.clone(), t.is_none()),
                    LogicResult::new(f.clone().unwrap_or(Ty::Bot), env.clone(), f.is_none()),
                )
            }
        }
    }

    /// The `:send` branch of `evaluate_node`: `None` where Steep falls
    /// through to the generic answer. `node` is the send node as Steep sees
    /// it, `kids` the node whose children are its receiver and arguments,
    /// and `typed` whether `node` itself may carry a call record.
    fn evaluate_send_opt(
        &self,
        env: &TypeEnv<'a>,
        node: &'a Node,
        kids: &'a Node,
        typed: bool,
        ty: Ty,
    ) -> Option<Pair<'a>> {
        let receiver = kids.child_node(0);
        if let Ty::Logic(logic) = ty {
            let arguments: Vec<&'a Node> = kids
                .children
                .iter()
                .skip(2)
                .filter_map(Value::node)
                .collect();
            return self.evaluate_method_call(env, logic, receiver, &arguments);
        }

        let receiver_type = receiver.map(|r| self.type_of(r));
        let mut truthy_result = None;
        let mut falsy_result = None;
        if let (Some(r), Some(rt @ Ty::Union(_))) = (receiver, &receiver_type)
            && (env.node(r).is_some() || crate::narrow_ivars::enabled() && r.ty == "ivar")
            && typed
            && let Some((t, f)) = self.evaluate_union_method_call(node, &ty, env, r, rt)
        {
            if !t.unreachable {
                truthy_result = Some(t);
            }
            if !f.unreachable {
                falsy_result = Some(f);
            }
        }
        let mut truthy_result =
            truthy_result.unwrap_or_else(|| LogicResult::new(ty.clone(), env.clone(), false));
        let mut falsy_result =
            falsy_result.unwrap_or_else(|| LogicResult::new(ty.clone(), env.clone(), false));

        let (t, f) = self.factory.partition_union(&ty);
        truthy_result = match &t {
            Some(t) => truthy_result.update_type(t.clone()),
            None => truthy_result.update_type(Ty::Bot).unreachable(),
        };
        falsy_result = match &f {
            Some(f) => falsy_result.update_type(f.clone()),
            None => falsy_result.update_type(Ty::Bot).unreachable(),
        };

        if truthy_result.env.node(node).is_some() && falsy_result.env.node(node).is_some() {
            if let Some(t) = &t {
                truthy_result = LogicResult::new(
                    t.clone(),
                    self.refine_pure_call(&truthy_result.env, node, t),
                    false,
                );
            }
            if let Some(f) = &f {
                falsy_result = LogicResult::new(
                    f.clone(),
                    self.refine_pure_call(&falsy_result.env, node, f),
                    false,
                );
            }
        }
        Some((truthy_result, falsy_result))
    }

    fn evaluate_assignment_pair(&self, env: &TypeEnv<'a>, node: &'a Node) -> Pair<'a> {
        let rhs = node.child_node(1).expect("assignment without a value");
        let (t, f) = self.evaluate_node(env, rhs, None);
        let te = self.evaluate_assignment(node, &t.env, &t.ty);
        let fe = self.evaluate_assignment(node, &f.env, &f.ty);
        (t.update_env(te), f.update_env(fe))
    }

    /// `evaluate_assignment(assignment_node, env, rhs_type)`.
    pub fn evaluate_assignment(
        &self,
        node: &'a Node,
        env: &TypeEnv<'a>,
        rhs_type: &Ty,
    ) -> TypeEnv<'a> {
        match node.ty {
            "lvasgn" => {
                let name = sym0(node).unwrap_or("");
                if SPECIAL_LVAR_NAMES.contains(&name) {
                    env.clone()
                } else {
                    env.refine_types(&[(name.to_string(), rhs_type.clone())], &[])
                }
            }
            "masgn" => {
                let lhs = node.child_node(0).expect("masgn without targets");
                let assignments = multiple_assignment::expand(lhs, rhs_type, false).or_else(|| {
                    let converted = self
                        .try_convert(rhs_type, "to_ary")
                        .or_else(|| self.try_convert(rhs_type, "to_a"))
                        .unwrap_or_else(|| Ty::Tuple(vec![rhs_type.clone()].into()));
                    multiple_assignment::expand(lhs, &converted, false)
                });
                let Some(assignments) = assignments else {
                    panic!("Multiple assignment rhs doesn't look correct: {rhs_type}");
                };
                let mut env = env.clone();
                for (n, t) in assignments.each() {
                    env = self.evaluate_assignment(n, &env, t);
                }
                env
            }
            "ivasgn" if crate::narrow_ivars::enabled() => self.narrow_ivar(env, node, rhs_type),
            _ => env.clone(),
        }
    }

    /// `refine_node_type(env:, node:, truthy_type:, falsy_type:)`.
    pub fn refine_node_type(
        &self,
        env: &TypeEnv<'a>,
        node: &'a Node,
        truthy_type: &Ty,
        falsy_type: &Ty,
    ) -> (TypeEnv<'a>, TypeEnv<'a>) {
        match node.ty {
            "lvar" => {
                let name = sym0(node).unwrap_or("");
                if SPECIAL_LVAR_NAMES.contains(&name) {
                    (env.clone(), env.clone())
                } else {
                    (
                        env.refine_types(&[(name.to_string(), truthy_type.clone())], &[]),
                        env.refine_types(&[(name.to_string(), falsy_type.clone())], &[]),
                    )
                }
            }
            "lvasgn" => {
                let name = sym0(node).unwrap_or("");
                let rhs = node.child_node(1).expect("lvasgn without a value");
                let (te, fe) = self.refine_node_type(env, rhs, truthy_type, falsy_type);
                if SPECIAL_LVAR_NAMES.contains(&name) {
                    (te, fe)
                } else {
                    (
                        te.refine_types(&[(name.to_string(), truthy_type.clone())], &[]),
                        fe.refine_types(&[(name.to_string(), falsy_type.clone())], &[]),
                    )
                }
            }
            "ivar" if crate::narrow_ivars::enabled() => (
                self.narrow_ivar(env, node, truthy_type),
                self.narrow_ivar(env, node, falsy_type),
            ),
            "ivasgn" if crate::narrow_ivars::enabled() => {
                let (mut te, mut fe) = (env.clone(), env.clone());
                if let Some(rhs) = node.child_node(1) {
                    (te, fe) = self.refine_node_type(env, rhs, truthy_type, falsy_type);
                }
                (
                    self.narrow_ivar(&te, node, truthy_type),
                    self.narrow_ivar(&fe, node, falsy_type),
                )
            }
            "send" => {
                if env.node(node).is_some() {
                    let discriminant = self.record_discriminant(env, node);
                    (
                        self.refine_pure_call_with(env, node, truthy_type, discriminant.as_ref()),
                        self.refine_pure_call_with(env, node, falsy_type, discriminant.as_ref()),
                    )
                } else {
                    (env.clone(), env.clone())
                }
            }
            "begin" => {
                let last = node
                    .children
                    .last()
                    .and_then(Value::node)
                    .expect("begin without children");
                self.refine_node_type(env, last, truthy_type, falsy_type)
            }
            _ => (env.clone(), env.clone()),
        }
    }

    /// The instance variable that `node` reads or writes has the type, unless something may have
    /// written it since.
    pub fn narrow_ivar(&self, env: &TypeEnv<'a>, node: &Node, ty: &Ty) -> TypeEnv<'a> {
        let name = sym0(node).unwrap_or("");
        if !crate::narrow_ivars::enabled() || !crate::narrow_ivars::flow::still(node, name) {
            return env.clone();
        }
        env.narrow_ivar(name, ty)
    }

    fn bool_results(
        &self,
        truthy_env: TypeEnv<'a>,
        falsy_env: TypeEnv<'a>,
        truthy_unreachable: bool,
        falsy_unreachable: bool,
    ) -> Pair<'a> {
        (
            LogicResult::new(Ty::Literal(Lit::Bool(true)), truthy_env, truthy_unreachable),
            LogicResult::new(Ty::Literal(Lit::Bool(false)), falsy_env, falsy_unreachable),
        )
    }

    /// `evaluate_method_call(env:, type:, receiver:, arguments:)`.
    pub fn evaluate_method_call(
        &self,
        env: &TypeEnv<'a>,
        logic: Logic,
        receiver: Option<&'a Node>,
        arguments: &[&'a Node],
    ) -> Option<Pair<'a>> {
        let receiver = receiver?;
        match logic {
            Logic::ReceiverIsNil => {
                if !arguments.is_empty() {
                    return None;
                }
                let receiver_type = self.type_of(receiver);
                let unwrap = self.factory.unwrap_optional(&receiver_type);
                let falsy_receiver = unwrap.clone().unwrap_or_else(|| receiver_type.clone());
                let (te, fe) = self.refine_node_type(env, receiver, &Ty::Nil, &falsy_receiver);
                Some(self.bool_results(
                    te,
                    fe,
                    self.no_subtyping(&Ty::Nil, &receiver_type),
                    unwrap.is_none(),
                ))
            }
            Logic::ReceiverIsArg => {
                let arg = *arguments.first()?;
                let receiver_type = self.type_of(receiver);
                let arg_type = self.factory.deep_expand_alias(&self.type_of(arg));
                if let Some(Ty::Name {
                    kind: NameKind::Singleton,
                    name,
                    ..
                }) = &arg_type
                {
                    let (t, f) = self.type_case_select(&receiver_type, name);
                    let (te, fe) = self.refine_node_type(
                        env,
                        receiver,
                        &t.clone()
                            .unwrap_or_else(|| self.factory.instance_type(name, None)),
                        &f.clone().unwrap_or(Ty::Any),
                    );
                    Some(self.bool_results(te, fe, t.is_none(), f.is_none()))
                } else {
                    let (ts, fs) = self.literal_var_type_case_select(arg, &receiver_type, true)?;
                    let (te, fe) = self.refine_node_type(
                        env,
                        receiver,
                        &union_or_bot(ts.clone()),
                        &union_or_bot(fs.clone()),
                    );
                    Some(self.bool_results(te, fe, ts.is_empty(), fs.is_empty()))
                }
            }
            Logic::ArgIsReceiver => {
                let arg = *arguments.first()?;
                let receiver_type = self.factory.deep_expand_alias(&self.type_of(receiver));
                let arg_type = self.type_of(arg);
                let Some(Ty::Name {
                    kind: NameKind::Singleton,
                    name,
                    ..
                }) = &receiver_type
                else {
                    return None;
                };
                let (t, f) = self.type_case_select(&arg_type, name);
                let (te, fe) = self.refine_node_type(
                    env,
                    arg,
                    &t.clone()
                        .unwrap_or_else(|| self.factory.instance_type(name, None)),
                    &f.clone().unwrap_or(Ty::Any),
                );
                Some(self.bool_results(te, fe, t.is_none(), f.is_none()))
            }
            Logic::ArgEqualsReceiver => {
                let arg = *arguments.first()?;
                let arg_type = self.factory.expand_alias(&self.type_of(arg));
                let (ts, fs) = self.literal_var_type_case_select(receiver, &arg_type, false)?;
                let (te, fe) = self.refine_node_type(
                    env,
                    arg,
                    &union_or_bot(ts.clone()),
                    &union_or_bot(fs.clone()),
                );
                Some(self.bool_results(te, fe, ts.is_empty(), fs.is_empty()))
            }
            Logic::ArgIsAncestor => {
                let arg = *arguments.first()?;
                let receiver_type = self.type_of(receiver);
                let arg_type = self.factory.deep_expand_alias(&self.type_of(arg));
                let Some(
                    arg_type @ Ty::Name {
                        kind: NameKind::Singleton,
                        ..
                    },
                ) = arg_type
                else {
                    return None;
                };
                let (te, fe) = self.refine_node_type(env, receiver, &arg_type, &receiver_type);
                // Both types are present, so neither branch is unreachable.
                Some(self.bool_results(te, fe, false, false))
            }
            // Steep has no branch for it, so the call answers nil.
            Logic::ReceiverIsNotNil => None,
            Logic::Not => {
                let (t, f) = self.evaluate_node(env, receiver, None);
                Some((
                    f.update_type(Ty::Literal(Lit::Bool(true))),
                    t.update_type(Ty::Literal(Lit::Bool(false))),
                ))
            }
        }
    }

    /// `evaluate_union_method_call(node:, type:, env:, receiver:, receiver_type:)`.
    fn evaluate_union_method_call(
        &self,
        node: &'a Node,
        ty: &Ty,
        env: &TypeEnv<'a>,
        receiver: &'a Node,
        receiver_type: &Ty,
    ) -> Option<Pair<'a>> {
        let call = self.typing.call_of(node).ok()?;
        if !call.is_typed() {
            return None;
        }
        let Ty::Union(types) = receiver_type else {
            return None;
        };
        let mut truthy_types = Vec::new();
        let mut falsy_types = Vec::new();
        for t in types.iter() {
            if let Some(shape) = self.hierarchy.shape(t, &self.config) {
                let method = shape
                    .methods
                    .get(&call.method_name, self.hierarchy)
                    .unwrap_or_else(|| panic!("no method {} in the shape", call.method_name));
                let found = method.method_types().into_iter().find(|mt| {
                    call.method_decls()
                        .iter()
                        .any(|d| self.factory.method_type(d.method_type()) == *mt)
                });
                if let Some(mt) = found {
                    let (tr, fa) = self.factory.partition_union(&mt.ty.return_type);
                    if tr.is_some() {
                        truthy_types.push(t.clone());
                    }
                    if fa.is_some() {
                        falsy_types.push(t.clone());
                    }
                    continue;
                }
            }
            truthy_types.push(t.clone());
            falsy_types.push(t.clone());
        }
        let truthy_type = union_or_bot(truthy_types);
        let falsy_type = union_or_bot(falsy_types);
        let (te, fe) = self.refine_node_type(env, receiver, &truthy_type, &falsy_type);
        Some((
            LogicResult::new(ty.clone(), te, false),
            LogicResult::new(ty.clone(), fe, false),
        ))
    }

    /// `refine_pure_call(env, node, type)`: the pure call `node` has `ty`, and where it reads a
    /// record's discriminant the record narrows with it.
    pub fn refine_pure_call(&self, env: &TypeEnv<'a>, node: &'a Node, ty: &Ty) -> TypeEnv<'a> {
        self.refine_pure_call_with(env, node, ty, self.record_discriminant(env, node).as_ref())
    }

    fn refine_pure_call_with(
        &self,
        env: &TypeEnv<'a>,
        node: &'a Node,
        ty: &Ty,
        discriminant: Option<&RecordDiscriminant>,
    ) -> TypeEnv<'a> {
        let mut locals = Vec::new();
        if let Some(d) = discriminant
            && let Some(narrowed) = self.narrow_record_receiver(d, ty)
        {
            locals.push((d.name.clone(), narrowed));
        }
        env.narrow_types(&locals, &[(node, ty.clone())])
    }

    /// `record_discriminant(env, node)`.
    fn record_discriminant(&self, env: &TypeEnv<'a>, node: &Node) -> Option<RecordDiscriminant> {
        if node.children.len() != 3 || node.children[1].sym() != Some("[]") {
            return None;
        }
        let receiver = node.child_node(0).filter(|r| r.ty == "lvar")?;
        let key_node = node
            .child_node(2)
            .filter(|k| matches!(k.ty, "sym" | "str"))?;
        let name = sym0(receiver)?;
        let key = node_literal(key_node)?;
        if SPECIAL_LVAR_NAMES.contains(&name) {
            return None;
        }
        let members = self.union_members(&env.var(name)?, &[])?;
        let entries = members
            .into_iter()
            .map(|member| {
                let types = self.discriminant_key_types(&member, &key);
                (member, types)
            })
            .collect();
        Some(RecordDiscriminant {
            name: name.to_string(),
            entries,
        })
    }

    /// `discriminant_key_types(member, key)`: `None` unless each type under the key is a literal
    /// or `nil`, since a member with a wider type there may match any value.
    fn discriminant_key_types(&self, member: &Ty, key: &Lit) -> Option<Vec<Ty>> {
        let Ty::Record(record) = self.factory.deep_expand_alias(member)? else {
            return None;
        };
        let key_type = record.get(key)?;
        let mut key_types = self.flat_union(key_type);
        if !key_types
            .iter()
            .all(|t| matches!(t, Ty::Literal(_) | Ty::Nil))
        {
            return None;
        }
        if record.optional(key) && !key_types.contains(&Ty::Nil) {
            key_types.push(Ty::Nil);
        }
        Some(key_types)
    }

    /// `factory.flatten_union(factory.deep_expand_alias(type) || type)`.
    fn flat_union(&self, ty: &Ty) -> Vec<Ty> {
        let expanded = self.factory.deep_expand_alias(ty);
        Factory::flatten_union(expanded.as_ref().unwrap_or(ty))
    }

    /// `narrow_record_receiver(discriminant, type)`: the members whose key can hold `ty`, or
    /// `None` where that is all of them.
    fn narrow_record_receiver(&self, discriminant: &RecordDiscriminant, ty: &Ty) -> Option<Ty> {
        if let Ty::Bot = ty {
            return Some(Ty::Bot);
        }
        let types = self.flat_union(ty);
        let kept: Vec<Ty> = discriminant
            .entries
            .iter()
            .filter(|(_, key_types)| {
                key_types
                    .as_ref()
                    .is_none_or(|key_types| !self.disjoint(key_types, &types))
            })
            .map(|(member, _)| member.clone())
            .collect();
        (kept.len() != discriminant.entries.len()).then(|| union_or_bot(kept))
    }

    /// `union_members(type)`: the members of a union, through the aliases that name a union.
    fn union_members(&self, ty: &Ty, visited: &[crate::rbs::ast::TypeName]) -> Option<Vec<Ty>> {
        match ty {
            Ty::Union(types) => Some(
                types
                    .iter()
                    .flat_map(|t| {
                        self.union_members(t, visited)
                            .unwrap_or_else(|| vec![t.clone()])
                    })
                    .collect(),
            ),
            Ty::Name {
                kind: NameKind::Alias,
                name,
                ..
            } => {
                if visited.contains(name) {
                    return None;
                }
                let mut visited = visited.to_vec();
                visited.push(name.clone());
                self.union_members(&self.factory.expand_alias(ty), &visited)
            }
            _ => None,
        }
    }

    /// `disjoint?(key_types, type_expanded)`.
    fn disjoint(&self, key_types: &[Ty], types: &[Ty]) -> bool {
        !key_types.iter().any(|k| {
            types
                .iter()
                .any(|t| self.subtyping_ok(k, t) || self.subtyping_ok(t, k))
        })
    }

    /// `decompose_value(node)`: the value node under assignments, and the
    /// variables assigned on the way.
    pub fn decompose_value(node: &Node) -> (&Node, Vec<String>) {
        match node.ty {
            "lvar" => (node, sym0(node).map(str::to_string).into_iter().collect()),
            "masgn" => Self::decompose_value(node.child_node(1).expect("masgn value")),
            "lvasgn" => {
                let (val, mut vars) =
                    Self::decompose_value(node.child_node(1).expect("lvasgn value"));
                if let Some(v) = sym0(node)
                    && !vars.iter().any(|x| x == v)
                {
                    vars.push(v.to_string());
                }
                (val, vars)
            }
            "begin" => Self::decompose_value(
                node.children
                    .last()
                    .and_then(Value::node)
                    .expect("begin child"),
            ),
            "and" => {
                let (_, mut lv) = Self::decompose_value(node.child_node(0).expect("and left"));
                let (val, rv) = Self::decompose_value(node.child_node(1).expect("and right"));
                for v in rv {
                    if !lv.contains(&v) {
                        lv.push(v);
                    }
                }
                (val, lv)
            }
            _ => (node, Vec::new()),
        }
    }

    /// `literal_var_type_case_select(value_node, arg_type, for_receiver:)`:
    /// the types `arg_type` narrows to when it equals the literal
    /// `value_node`, and when it does not; `None` when the value is not a
    /// literal it can compare.
    pub fn literal_var_type_case_select(
        &self,
        value_node: &Node,
        arg_type: &Ty,
        for_receiver: bool,
    ) -> Option<(Vec<Ty>, Vec<Ty>)> {
        match arg_type {
            Ty::Union(types) => {
                let mut ts = Vec::new();
                let mut fs = Vec::new();
                for t in types.iter() {
                    let (a, b) = self.literal_var_type_case_select(value_node, t, for_receiver)?;
                    ts.extend(a);
                    fs.extend(b);
                }
                Some((ts, fs))
            }
            Ty::Boolean | Ty::Top | Ty::Any => {
                Some((SINGLE(arg_type.clone()), SINGLE(arg_type.clone())))
            }
            t => {
                let is_lit = |b: bool| matches!(t, Ty::Literal(Lit::Bool(v)) if *v == b);
                let part = |yes: bool| {
                    if yes {
                        Some((vec![t.clone()], Vec::new()))
                    } else {
                        Some((Vec::new(), vec![t.clone()]))
                    }
                };
                match value_node.ty {
                    "nil" => part(matches!(t, Ty::Nil) || NIL_CLASS.instance_type_of(t).is_some()),
                    "true" => part(TRUE_CLASS.instance_type_of(t).is_some() || is_lit(true)),
                    "false" => part(FALSE_CLASS.instance_type_of(t).is_some() || is_lit(false)),
                    "int" | "str" | "sym" => {
                        let value = node_literal(value_node)?;
                        if let Ty::Literal(l) = t {
                            part(*l == value)
                        } else {
                            let literal_type = Ty::Literal(value);
                            let mut ts = Vec::new();
                            if !for_receiver || self.subtyping_ok(&literal_type, t) {
                                ts.push(literal_type);
                            }
                            Some((ts, vec![t.clone()]))
                        }
                    }
                    _ => None,
                }
            }
        }
    }

    /// `type_case_select(type, klass)`.
    pub fn type_case_select(
        &self,
        ty: &Ty,
        klass: &crate::rbs::ast::TypeName,
    ) -> (Option<Ty>, Option<Ty>) {
        let (ts, fs) = self.type_case_select0(ty, klass);
        (
            if ts.is_empty() {
                None
            } else {
                Some(Ty::union(ts))
            },
            if fs.is_empty() {
                None
            } else {
                Some(Ty::union(fs))
            },
        )
    }

    fn type_case_select0(&self, ty: &Ty, klass: &crate::rbs::ast::TypeName) -> (Vec<Ty>, Vec<Ty>) {
        let instance_type = self.factory.instance_type(klass, None);
        match ty {
            Ty::Union(types) => {
                let mut ts = Vec::new();
                let mut fs = Vec::new();
                for t in types.iter() {
                    let (a, b) = self.type_case_select0(t, klass);
                    if a.is_empty() {
                        fs.push(t.clone());
                    } else {
                        ts.extend(a);
                        fs.extend(b);
                    }
                }
                (ts, fs)
            }
            Ty::Name {
                kind: NameKind::Alias,
                ..
            } => {
                let expanded = self.factory.expand_alias(ty);
                if expanded == *ty {
                    (vec![ty.clone()], vec![ty.clone()])
                } else {
                    self.type_case_select0(&expanded, klass)
                }
            }
            Ty::Any
            | Ty::Top
            | Ty::Var(_)
            | Ty::Name {
                kind: NameKind::Interface,
                ..
            } => (vec![instance_type], vec![ty.clone()]),
            _ => {
                if self.subtyping_ok(ty, &instance_type) {
                    (vec![ty.clone()], Vec::new())
                } else if self.subtyping_ok(&instance_type, ty) {
                    (vec![instance_type], vec![ty.clone()])
                } else {
                    (Vec::new(), vec![ty.clone()])
                }
            }
        }
    }

    /// `no_subtyping?(sub_type:, super_type:)`: true when the check fails.
    pub fn no_subtyping(&self, sub: &Ty, sup: &Ty) -> bool {
        let mut constraints = Constraints::empty();
        let r = self.subtyping.borrow_mut().check(
            Relation::new(sub.clone(), sup.clone()),
            &mut constraints,
            Ty::SelfType,
            Some(Ty::Instance),
            Some(Ty::Class),
        );
        r.failure()
    }

    /// `subtyping?(sub_type:, super_type:)`.
    pub fn subtyping_ok(&self, sub: &Ty, sup: &Ty) -> bool {
        !self.no_subtyping(sub, sup)
    }

    /// `try_convert(type, method)`: the return type of the first overload
    /// of `method` callable without arguments.
    pub fn try_convert(&self, ty: &Ty, method: &str) -> Option<Ty> {
        let shape = self.hierarchy.shape(ty, &self.config)?;
        let entry = shape.methods.get(method, self.hierarchy)?;
        entry
            .method_types()
            .into_iter()
            .find(|mt| mt.ty.params.as_ref().is_none_or(|p| p.all_optional()))
            .map(|mt| mt.ty.return_type.clone())
    }
}

/// The value of an `int`, `str`, or `sym` node as a literal type's value.
fn node_literal(node: &Node) -> Option<Lit> {
    match (node.ty, node.children.first()?) {
        ("int", Value::Int(s)) => Some(Lit::Integer(s.as_str().into())),
        ("str", Value::Str(b)) => Some(Lit::String(String::from_utf8_lossy(b).into_owned().into())),
        ("sym", Value::Sym(s)) => Some(Lit::Symbol(s.as_str().into())),
        _ => None,
    }
}
