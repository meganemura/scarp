//! Steep's `TypeInference::CaseWhen` (`case_when.rb`): typing `case x when
//! P ... end` by testing `P === x` for each pattern through the logic
//! interpreter, so each clause body sees `x` narrowed.
//!
//! The boundary: it drives a construction through the `Construction`
//! trait, which stands for the TypeConstruction methods Steep's CaseWhen
//! calls, and returns the types and envs of the reachable clauses. The
//! `P === x` nodes it makes live in the interpreter's arena; since a made
//! node owns its children, its pattern child is a copy of the pattern, not
//! the pattern itself as in Steep, so the copy is what gets typed.

use std::cell::Cell;

use crate::diagnostic::ruby::{Kind, RubyDiagnostic};
use crate::ruby::ast::{Node, Value};
use crate::ruby::node_helper::{deconstruct_case_node, deconstruct_when_node};
use crate::types::Ty;
use crate::typing::Typing;

use super::logic_type_interpreter::{LogicResult, LogicTypeInterpreter};
use super::node_key::StructMap;
use super::type_env::{Table, TypeEnv};

/// What CaseWhen asks of TypeConstruction.
pub trait Construction<'a>: Clone {
    /// `context.type_env`.
    fn type_env(&self) -> TypeEnv<'a>;
    /// `update_type_env { env }`.
    fn with_type_env(&self, env: TypeEnv<'a>) -> Self;
    /// `synthesize(node, hint:, condition:)`.
    fn synthesize(&self, node: &'a Node, hint: Option<&Ty>, condition: bool) -> (Ty, Self);
    /// `for_branch(node)`.
    fn for_branch(&self, node: &'a Node) -> Self;
    /// `no_subtyping?(sub_type:, super_type:)`: true when the check fails.
    fn no_subtyping(&self, sub: &Ty, sup: &Ty) -> bool;
    /// `typing`.
    fn typing(&self) -> Typing<'a>;
}

thread_local! {
    static CASE_VARS: Cell<u64> = const { Cell::new(0) };
}

/// The name of the variable that holds the case value. Steep draws five
/// random alphanumerics (`SecureRandom.alphanumeric(5)`); no message reads
/// the name, so a counter keeps runs repeatable.
fn fresh_var_name() -> String {
    const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut n = CASE_VARS.with(|c| {
        let v = c.get();
        c.set(v + 1);
        v
    });
    let mut s = Vec::new();
    for _ in 0..5 {
        s.push(DIGITS[(n % 62) as usize]);
        n /= 62;
    }
    format!("__case_when:{}__", String::from_utf8(s).expect("ascii"))
}

/// `rewrite_condition_node(var_name, node)`: the value node under the
/// assignments, if any, and the condition with that value replaced by the
/// case variable.
fn rewrite_condition_node<'a>(var_name: &str, node: &'a Node) -> (Option<&'a Node>, Node) {
    match node.ty {
        "lvasgn" => {
            let rhs = node.child_node(1).expect("lvasgn value");
            let (value, rhs) = rewrite_condition_node(var_name, rhs);
            let mut n = node.clone();
            n.children = vec![node.children[0].clone(), rhs.into()];
            (value, n)
        }
        "lvar" => {
            let mut lvar = node.clone();
            lvar.children = vec![Value::Sym(var_name.to_string())];
            let mut n = node.clone().updated("lvasgn");
            n.children = vec![node.children[0].clone(), lvar.into()];
            (None, n)
        }
        "begin" => {
            let last = node
                .children
                .last()
                .and_then(Value::node)
                .expect("begin child");
            let (value, last) = rewrite_condition_node(var_name, last);
            let mut n = node.clone();
            let len = n.children.len();
            n.children[len - 1] = last.into();
            (value, n)
        }
        _ => {
            let mut n = node.clone().updated("lvar");
            n.children = vec![Value::Sym(var_name.to_string())];
            (Some(node), n)
        }
    }
}

struct CaseWhen<'a, C> {
    initial_constr: C,
    clause_results: Vec<(LogicResult<'a>, LogicResult<'a>)>,
    else_result: Option<(Ty, C)>,
    assignment_node: Node,
    value_node: Option<&'a Node>,
    var_name: String,
}

impl<'a, C: Construction<'a>> CaseWhen<'a, C> {
    /// `latest_result`.
    fn latest_result(&self) -> (C, bool) {
        match self.clause_results.last() {
            Some((_, falsy)) => (
                self.initial_constr.with_type_env(falsy.env.clone()),
                falsy.unreachable,
            ),
            None => (self.initial_constr.clone(), false),
        }
    }

    /// `propagate_value_node_type(env)`.
    fn propagate_value_node_type(
        &self,
        logic: &LogicTypeInterpreter<'_, 'a>,
        env: &TypeEnv<'a>,
    ) -> Option<TypeEnv<'a>> {
        let value_node = self.value_node?;
        if value_node.ty == "ivar" {
            return Some(logic.narrow_ivar(env, value_node, &env.var(&self.var_name)?));
        }
        let call = self.initial_constr.typing().own_call(value_node)?;
        if !call.is_typed() {
            return None;
        }
        env.node(value_node)?;
        Some(logic.refine_pure_call(env, value_node, &env.var(&self.var_name)?))
    }

    fn unreachable_value(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Any) || self.initial_constr.no_subtyping(ty, &Ty::Bot)
    }
}

/// `CaseWhen.type_check(constr, node, logic, hint:, condition:)`: the types
/// and envs of the clauses that can be reached. `None` for a `case` without
/// a condition, where Steep raises.
pub fn type_check<'a, C: Construction<'a>>(
    constr: &C,
    node: &'a Node,
    logic: &LogicTypeInterpreter<'_, 'a>,
    hint: Option<&Ty>,
    condition: bool,
) -> Option<(Vec<Ty>, Vec<TypeEnv<'a>>)> {
    let (condition_node, when_nodes, else_node, location) = deconstruct_case_node(node)?;
    let condition_node = condition_node?;
    let (ty, constr) = constr.synthesize(condition_node, None, false);
    let var_name = fresh_var_name();
    let (value_node, assignment_node) = rewrite_condition_node(&var_name, condition_node);
    let mut locals = Table::default();
    locals.insert(&var_name, (ty, None));
    let initial_constr =
        constr.with_type_env(constr.type_env().merge_locals(&locals, &StructMap::new()));
    let mut cw = CaseWhen {
        initial_constr,
        clause_results: Vec::new(),
        else_result: None,
        assignment_node,
        value_node,
        var_name,
    };

    for when_node in when_nodes {
        let (clause_constr, unreachable_clause) = cw.latest_result();
        let (patterns, body, loc) = deconstruct_when_node(when_node)?;

        // WhenPatterns
        let mut pattern_results: Vec<(LogicResult<'a>, LogicResult<'a>)> = Vec::new();
        for pat in patterns {
            let mut test = pat.clone().updated("send");
            test.children = vec![
                pat.clone().into(),
                Value::Sym("===".into()),
                cw.assignment_node.clone().into(),
            ];
            let test_node: &'a Node = logic.arena.alloc(test);
            let latest_constr = match pattern_results.last() {
                Some((_, falsy)) => clause_constr.with_type_env(falsy.env.clone()),
                None => clause_constr.clone(),
            };
            latest_constr.synthesize(test_node, None, false);
            let (t, f) = logic.eval(&latest_constr.type_env(), test_node);
            pattern_results.push((t, f));
        }

        // `body_result`, which Steep raises on when there are no patterns.
        if pattern_results.is_empty() {
            return None;
        }
        let envs: Vec<TypeEnv<'a>> = pattern_results.iter().map(|(t, _)| t.env.clone()).collect();
        let env = clause_constr.type_env().join(&envs);
        let env = cw.propagate_value_node_type(logic, &env).unwrap_or(env);
        let mut body_constr = clause_constr.with_type_env(env);
        let body_unreachable =
            unreachable_clause || pattern_results.iter().all(|(t, _)| t.unreachable);

        let ty = match body {
            Some(b) => {
                body_constr = body_constr.for_branch(b);
                let (ty, c) = body_constr.synthesize(b, hint, condition);
                body_constr = c;
                ty
            }
            None => Ty::Nil,
        };
        let body_result = LogicResult::new(ty, body_constr.type_env(), body_unreachable);

        let (_, falsy) = pattern_results.last().expect("a pattern");
        let next_result = LogicResult::new(
            Ty::Any,
            falsy.env.clone(),
            unreachable_clause || falsy.unreachable,
        );

        if body_result.unreachable && cw.unreachable_value(&body_result.ty) {
            logic.typing.add_error(RubyDiagnostic::at(
                Some(when_node),
                loc.get("keyword"),
                Kind::UnreachableValueBranch {
                    ty: body_result.ty.clone(),
                },
            ));
        }
        cw.clause_results.push((body_result, next_result));
    }

    if let Some(else_loc) = location.get("else") {
        let (constr, unreachable) = cw.latest_result();
        let env = constr.type_env();
        let constr = constr.with_type_env(cw.propagate_value_node_type(logic, &env).unwrap_or(env));
        let (ty, c) = match else_node {
            Some(e) => constr.synthesize(e, hint, condition),
            None => (Ty::Nil, constr),
        };
        if unreachable && cw.unreachable_value(&ty) {
            logic.typing.add_error(RubyDiagnostic::at(
                Some(else_node.unwrap_or(node)),
                Some(else_loc),
                Kind::UnreachableValueBranch { ty: ty.clone() },
            ));
        }
        cw.else_result = Some((ty, c));
    }

    // `result`
    let mut results: Vec<(Ty, TypeEnv<'a>)> = cw
        .clause_results
        .iter()
        .filter(|(b, _)| !b.unreachable)
        .map(|(b, _)| (b.ty.clone(), b.env.clone()))
        .collect();
    let (next_constr, next_unreachable) = cw.latest_result();
    if !next_unreachable {
        match &cw.else_result {
            Some((ty, c)) => results.push((ty.clone(), c.type_env())),
            None => results.push((Ty::Nil, next_constr.type_env())),
        }
    }
    results.retain(|(t, _)| !matches!(t, Ty::Bot));
    Some(results.into_iter().unzip())
}
