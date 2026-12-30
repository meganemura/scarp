//! `--narrow-ivars` in the construction: where a narrowed instance variable has its declared type
//! again, and what a write of one leaves it at.
//!
//! The boundary: nothing here runs without `narrow_ivars::FLAG`, but for `wrote_ivar`,
//! `widened_by`, and `after_ensure`, which then give the construction back as it is.

use super::{Pair, TypeConstruction};
use crate::narrow_ivars::{enabled, flow};
use crate::ruby::ast::{Node, Value};
use crate::ruby::node_helper::{each_child_node, each_descendant_node};
use crate::type_inference::type_env::Table;
use crate::types::{Factory, Ty};
use crate::typing::Typing;

/// Nodes whose environment after them is that of the code that ran last. Steep drops the
/// environment of some part of every other node.
const EXACT: [&str; 10] = [
    "begin", "kwbegin", "lvasgn", "ivasgn", "op_asgn", "or_asgn", "and_asgn", "if", "and", "or",
];

fn name_of(node: &Node) -> &str {
    node.children.first().and_then(Value::sym).unwrap_or("")
}

impl<'c, 'a> TypeConstruction<'c, 'a> {
    /// `synthesize_node` with the instance variables narrowed.
    pub(super) fn synthesize_flow(
        &self,
        node: &'a Node,
        hint: Option<&Ty>,
        condition: bool,
    ) -> Pair<'c, 'a> {
        if matches!(node.ty, "def" | "defs") {
            flow::enter_def(node);
            // The method runs later, and may be one of another object.
            let pair = self.with_no_ivars().synthesize_node(node, hint, condition);
            flow::leave_def();
            return pair;
        }
        if matches!(node.ty, "class" | "module" | "sclass") {
            return self.with_no_ivars().synthesize_node(node, hint, condition);
        }
        let before: Vec<(String, Ty, u64)> = if EXACT.contains(&node.ty) {
            Vec::new()
        } else {
            self.type_env()
                .narrowed_ivars
                .iter()
                .map(|(name, ty)| (name.to_string(), ty.clone(), flow::count(name)))
                .collect()
        };
        let start = match node.ty {
            // The body runs again after itself.
            "while" | "until" | "while_post" | "until_post" | "for" => self.widened_by(Some(node)),
            "rescue" if flow::jumps(node, "retry") => self.widened_by(Some(node)),
            // A condition may run without its branch, and before the ones behind it.
            "case" => {
                let mut start = self.clone();
                for when in each_child_node(node).filter(|n| n.ty == "when") {
                    for (i, condition) in when.children.iter().enumerate() {
                        if i + 1 < when.children.len() {
                            start = start.widened_by(condition.node());
                        }
                    }
                }
                start
            }
            _ => self.clone(),
        };
        if matches!(node.ty, "block" | "numblock" | "itblock")
            && let (Some(call), Some(body)) = (node.child_node(0), node.child_node(2))
        {
            if call.child_node(0).is_some_and(may_hold_unsaid_nil)
                && let Some(parameters) = node.child_node(1)
            {
                for n in each_descendant_node(parameters) {
                    if matches!(n.ty, "arg" | "procarg0" | "optarg" | "restarg") {
                        flow::doubt(name_of(n));
                    }
                }
            }
            flow::enter_block(
                &self.hierarchy().definitions,
                self.self_type(),
                call,
                node.child_node(1),
                body,
            );
        }
        let entered = start.type_env().narrowed_ivars.clone();
        let mut pair = start.synthesize_node(node, hint, condition);
        let mut names = Vec::new();
        // A `break` leaves the loop where its condition still holds.
        if matches!(node.ty, "while" | "until" | "while_post" | "until_post")
            && flow::jumps(node, "break")
        {
            let after = pair.constr.type_env().narrowed_ivars.clone();
            names.extend(
                after
                    .iter()
                    .filter(|(name, ty)| entered.get(name) != Some(ty))
                    .map(|(name, _)| name.to_string()),
            );
        }
        // The right side runs only where the left is nil or false, or is not.
        let maybe = match node.ty {
            "or_asgn" | "and_asgn" => true,
            "op_asgn" => node.child_node(0).is_some_and(|n| n.ty == "csend"),
            "csend" => true,
            _ => false,
        };
        if maybe {
            let target = node.child_node(0).filter(|n| n.ty == "ivasgn").map(name_of);
            let after = pair.constr.type_env().narrowed_ivars.clone();
            names.extend(
                after
                    .iter()
                    .filter(|(name, ty)| Some(*name) != target && entered.get(name) != Some(ty))
                    .map(|(name, _)| name.to_string()),
            );
        }
        if node.ty == "masgn"
            && let (Some(left), Some(right)) = (node.child_node(0), node.child_node(1))
        {
            let unsaid = if right.ty == "array" {
                each_child_node(right).any(|n| may_be_unsaid_nil(&pair.constr.typing, n))
            } else {
                may_be_unsaid_nil(&pair.constr.typing, right)
            };
            if unsaid {
                for n in each_descendant_node(left) {
                    match n.ty {
                        "ivasgn" => names.push(name_of(n).to_string()),
                        "lvasgn" => flow::doubt(name_of(n)),
                        _ => {}
                    }
                }
            }
        }
        let local = match node.ty {
            "lvasgn" | "optarg" | "kwoptarg" => Some(node),
            "or_asgn" | "and_asgn" | "op_asgn" => {
                node.child_node(0).filter(|target| target.ty == "lvasgn")
            }
            _ => None,
        };
        if let Some(local) = local
            && node
                .children
                .iter()
                .skip(1)
                .filter_map(Value::node)
                .any(|v| may_be_unsaid_nil(&pair.constr.typing, v))
        {
            flow::doubt(name_of(local));
        }
        // Steep reads nothing inside.
        if matches!(node.ty, "case_match" | "match_pattern" | "match_pattern_p") {
            names.extend(flow::inside(
                &self.hierarchy().definitions,
                self.self_type(),
                node,
            ));
            names.iter().for_each(|n| flow::touch(n));
        }
        let called = match node.ty {
            "block" | "numblock" | "itblock" => node.child_node(0),
            "send" | "csend" | "super" | "zsuper" | "yield" | "op_asgn" | "or_asgn"
            | "and_asgn" | "for" | "dstr" | "dsym" | "xstr" | "regexp" => Some(node),
            _ => flow::hands_self(node).then_some(node),
        };
        if let Some(call) = called {
            let written = flow::by_call(
                &self.hierarchy().definitions,
                self.self_type(),
                call,
                !std::ptr::eq(call, node),
            );
            written.iter().for_each(|n| flow::touch(n));
            names.extend(written);
        }
        // A multiple write leaves each variable at its own value, unless it runs a setter.
        let mut targets = Vec::new();
        if node.ty == "masgn"
            && let Some(left) = node.child_node(0)
        {
            let plain = |n: &Node| matches!(n.ty, "ivasgn" | "lvasgn");
            if each_child_node(left).all(plain) {
                targets.extend(
                    each_child_node(left)
                        .filter(|n| n.ty == "ivasgn")
                        .map(name_of),
                );
            } else {
                names.extend(flow::inside(
                    &self.hierarchy().definitions,
                    self.self_type(),
                    node,
                ));
            }
        }
        // Steep takes no nil from `users.first` into account, and drops what the way it calls
        // unreachable writes.
        if matches!(node.ty, "if" | "and" | "or")
            && !pair.constr.type_env().narrowed_ivars.is_empty()
            && node.child_node(0).is_some_and(|condition| {
                may_hold_unsaid_nil(condition)
                    || may_be_unsaid_nil(&pair.constr.typing, condition)
                    || each_descendant_node(condition)
                        .iter()
                        .any(|n| may_be_unsaid_nil(&pair.constr.typing, n))
            })
        {
            for part in each_child_node(node).skip(1) {
                names.extend(flow::inside(
                    &self.hierarchy().definitions,
                    self.self_type(),
                    part,
                ));
            }
        }
        for (name, ty, count) in before {
            if flow::count(&name) != count
                && !targets.contains(&name.as_str())
                && pair.constr.type_env().narrowed_ivars.get(&name) == Some(&ty)
            {
                names.push(name);
            }
        }
        if !names.is_empty() && !pair.constr.type_env().narrowed_ivars.is_empty() {
            let env = pair.constr.type_env().widen_ivars(&names);
            pair.constr = pair.constr.update_type_env(env);
        }
        pair
    }

    fn with_no_ivars(&self) -> TypeConstruction<'c, 'a> {
        self.update_type_env(self.type_env().with_ivars(Table::default()))
    }

    /// The construction where any part of `node` may have run.
    pub(super) fn widened_by(&self, node: Option<&'a Node>) -> TypeConstruction<'c, 'a> {
        match node {
            Some(node) if enabled() && !self.type_env().narrowed_ivars.is_empty() => {
                let names = flow::inside(&self.hierarchy().definitions, self.self_type(), node);
                self.update_type_env(self.type_env().widen_ivars(&names))
            }
            _ => self.clone(),
        }
    }

    /// The construction behind an `ensure`, whose body left the variables at `body`.
    pub(super) fn after_ensure(
        &self,
        body: Option<Table<Ty>>,
        ensure: Option<&'a Node>,
    ) -> TypeConstruction<'c, 'a> {
        match body {
            Some(body) if enabled() => self
                .update_type_env(self.type_env().with_ivars(body))
                .widened_by(ensure),
            _ => self.clone(),
        }
    }

    /// The construction behind a write of a value of the type.
    pub(super) fn wrote_ivar(&self, node: &'a Node, value: &Ty) -> TypeConstruction<'c, 'a> {
        if !enabled() {
            return self.clone();
        }
        let name = name_of(node);
        flow::touch(name);
        if !flow::shared(&self.hierarchy().definitions, self.self_type(), name) {
            flow::see(node, name);
        }
        let unsaid = node
            .child_node(1)
            .is_some_and(|v| may_be_unsaid_nil(&self.typing, v));
        self.with_ivar(name, if unsaid { &Ty::Any } else { value })
    }

    fn with_ivar(&self, name: &str, value: &Ty) -> TypeConstruction<'c, 'a> {
        let ty = match self.type_env().var(name) {
            Some(declared)
                if !flow::shared(&self.hierarchy().definitions, self.self_type(), name) =>
            {
                self.arms_of(&declared, value)
            }
            _ => Ty::Any,
        };
        self.update_type_env(self.type_env().narrow_ivar(name, &ty))
    }

    /// The arms of the declared type that hold the value, so that the variable keeps the words of
    /// its signature: `Array[Integer]?` for a write of `[]` is `Array[Integer]`.
    fn arms_of(&self, declared: &Ty, value: &Ty) -> Ty {
        let flat = |ty: &Ty| {
            let expanded = self.deep_expand_alias(ty);
            Factory::flatten_union(expanded.as_ref().unwrap_or(ty))
        };
        let values = flat(value);
        if values
            .iter()
            .any(|v| matches!(v, Ty::Any | Ty::Top | Ty::Void | Ty::Var(_) | Ty::Bot))
        {
            return Ty::Any;
        }
        let arms = flat(declared);
        let mut kept: Vec<Ty> = Vec::new();
        for v in &values {
            let holding: Vec<&Ty> = arms
                .iter()
                .filter(|a| self.check_relation0(v, a).success())
                .collect();
            // A value the declaration has no arm for is an error at the write.
            if holding.is_empty() {
                return Ty::Any;
            }
            for a in holding {
                if !kept.contains(a) {
                    kept.push(a.clone());
                }
            }
        }
        Ty::union(kept)
    }

    /// `@x ||= y` and `@x &&= y`: the value that x keeps, or y. `kept` is the type before.
    pub(super) fn ivar_op_asgn(
        &self,
        op: &str,
        asgn: &'a Node,
        kept: Option<Ty>,
        value: Ty,
        unsaid: bool,
    ) -> Pair<'c, 'a> {
        let name = name_of(asgn);
        let pair = self.ivasgn(asgn, value.clone());
        let Some(kept) = kept else { return pair };
        let (truthy, falsy) = self.factory().partition_union(&kept);
        let old = if op == "or_asgn" { truthy } else { falsy };
        let ty = match (old, value) {
            _ if unsaid => Ty::Any,
            (_, Ty::Any) => Ty::Any,
            (Some(old), value) => Ty::union(vec![old, value]),
            (None, value) => value,
        };
        let constr = pair.constr.with_ivar(name, &ty);
        Pair { constr, ..pair }
    }
}

/// Whether a `break` or a `next` of the block hands out such a value.
fn leaves_unsaid_nil(typing: &Typing<'_>, node: &Node) -> bool {
    match node.ty {
        "def" | "defs" | "class" | "module" | "sclass" => false,
        "break" | "next" => each_child_node(node).any(|v| may_be_unsaid_nil(typing, v)),
        _ => each_child_node(node).any(|c| leaves_unsaid_nil(typing, c)),
    }
}

/// Whether the text of a list may put such a value into it, by the names of Ruby's methods that
/// give one. It is asked before the list has a type.
fn may_hold_unsaid_nil(node: &Node) -> bool {
    let gives = |name: &str| {
        matches!(
            name,
            "first"
                | "last"
                | "[]"
                | "at"
                | "dig"
                | "slice"
                | "delete"
                | "delete_at"
                | "values_at"
                | "min"
                | "max"
                | "min_by"
                | "max_by"
                | "sample"
                | "pop"
                | "shift"
                | "find"
                | "detect"
                | "inject"
                | "reduce"
        )
    };
    match node.ty {
        "lvar" if flow::doubted(name_of(node)) => return true,
        "send" | "csend" if node.children.get(1).and_then(Value::sym).is_some_and(gives) => {
            return true;
        }
        "block_pass" => {
            let named = node.child_node(0).filter(|n| n.ty == "sym");
            if named
                .and_then(|n| n.children.first())
                .and_then(Value::sym)
                .is_some_and(gives)
            {
                return true;
            }
        }
        _ => {}
    }
    each_child_node(node).any(may_hold_unsaid_nil)
}

/// Whether the value comes from a method that may give nil though its signature does not say so,
/// as `Array#first` (`implicitly-returns-nil` in RBS).
pub(super) fn may_be_unsaid_nil(typing: &Typing<'_>, node: &Node) -> bool {
    let of = |i: usize| {
        node.child_node(i)
            .is_some_and(|n| may_be_unsaid_nil(typing, n))
    };
    match node.ty {
        "lvar" => flow::doubted(name_of(node)),
        "send" | "csend" | "block" | "numblock" | "itblock" => {
            let call = if matches!(node.ty, "send" | "csend") {
                node
            } else {
                // `users.then { |all| all.first }`.
                if of(2)
                    || node
                        .child_node(2)
                        .is_some_and(|b| leaves_unsaid_nil(typing, b))
                {
                    return true;
                }
                node.child_node(0).expect("block call")
            };
            let same = matches!(
                call.children.get(1).and_then(Value::sym),
                Some(
                    "tap"
                        | "itself"
                        | "dup"
                        | "clone"
                        | "freeze"
                        | "then"
                        | "yield_self"
                        // A lambda that ends with such a value.
                        | "call"
                        | "()"
                        | "yield"
                )
            );
            if same
                && call
                    .child_node(0)
                    .is_some_and(|r| may_be_unsaid_nil(typing, r))
            {
                return true;
            }
            let name = call.children.get(1).and_then(Value::sym).unwrap_or("");
            // `lists.map(&:first)`, where the block decides more than the order.
            if !matches!(
                name,
                "sort_by" | "min_by" | "max_by" | "each" | "select" | "reject"
            ) && each_child_node(call).any(|c| c.ty == "block_pass" && may_hold_unsaid_nil(c))
            {
                return true;
            }
            // `firsts.fetch(0)` behind `firsts = lists.map(&:first)`.
            if matches!(
                name,
                "fetch"
                    | "find"
                    | "values"
                    | "to_a"
                    | "reverse"
                    | "sort"
                    | "sort_by"
                    | "uniq"
                    | "sum"
            ) && call
                .child_node(0)
                .is_some_and(|r| r.ty == "lvar" && flow::doubted(name_of(r)))
            {
                return true;
            }
            // `[users.first].fetch(0)`, `lists.map(&:last).fetch(0)`.
            if call.child_node(0).is_some_and(|r| {
                matches!(
                    r.ty,
                    "array" | "hash" | "block" | "numblock" | "itblock" | "send"
                ) && (r.ty != "send" || each_child_node(r).any(|c| c.ty == "block_pass"))
                    && may_hold_unsaid_nil(r)
            }) {
                return true;
            }
            // `inject` on an empty list gives nil, and its signature does not say so.
            if matches!(
                call.children.get(1).and_then(Value::sym),
                Some("inject" | "reduce")
            ) && call
                .children
                .iter()
                .skip(2)
                .filter_map(Value::node)
                .all(|a| matches!(a.ty, "sym" | "block_pass"))
            {
                return true;
            }
            // `ident(users.first)`, where the result is what the call is handed.
            let handed = call
                .children
                .iter()
                .skip(2)
                .filter_map(Value::node)
                .any(|n| may_be_unsaid_nil(typing, n));
            typing.call_of(node).is_ok_and(|call| {
                call.method_decls().iter().any(|d| {
                    d.method_def
                        .annotations()
                        .any(|a| a.string == "implicitly-returns-nil")
                        || handed && !d.method_type().type_params.is_empty()
                })
            })
        }
        "array" | "hash" | "pair" => each_child_node(node).any(|n| may_be_unsaid_nil(typing, n)),
        "begin" | "kwbegin" => node
            .children
            .last()
            .and_then(Value::node)
            .is_some_and(|n| may_be_unsaid_nil(typing, n)),
        "if" => of(1) || of(2),
        // The value on the left goes on only where it is there.
        "or" => of(1),
        // `nil && x` is nil.
        "and" => of(0) || of(1),
        "lvasgn" | "ivasgn" | "or_asgn" | "and_asgn" => of(1),
        "rescue" => each_child_node(node).any(|n| may_be_unsaid_nil(typing, n)),
        "resbody" => of(2),
        "ensure" => of(0),
        "case" => each_child_node(node)
            .skip(1)
            .any(|n| may_be_unsaid_nil(typing, n)),
        "when" => node
            .children
            .last()
            .and_then(Value::node)
            .is_some_and(|n| may_be_unsaid_nil(typing, n)),
        _ => false,
    }
}
