//! Keep the values seen by construction for JSON. Only saved typings contribute,
//! so trying a different overload cannot leave a second answer behind.
use crate::construction::TypeConstruction;
use crate::diagnostic::Position;
use crate::json_output::{optional, string};
use crate::method_name::MethodName;
use crate::rbs::ast::Member;
use crate::ruby::ast::{Node, Range, Value};
use crate::type_inference::method_call::CallKind;
use crate::types::Ty;
use crate::typing::Typing;
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);
pub fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed)
}
fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Body,
    Lambda,
    Return,
    Write(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    pub range: Range,
    pub position: Option<Position>,
    class: String,
    method: Option<String>,
    singleton: bool,
    kind: Kind,
    ty: String,
    loose: Loose,
}

/// What makes a value's type hold for part of its values only. A reader
/// that writes types exact or not at all needs both, and the type alone
/// does not say them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Loose {
    /// A call in the value took one of several overloads by an untyped
    /// argument: the checker takes the first overload that fits untyped,
    /// so `Array(x)` gives the `[]` of `Array(nil)`.
    chosen_by_untyped: bool,
    /// A branch the value can end with is untyped: a join of untyped with
    /// another type keeps the other alone, so `if x then y end` with an
    /// untyped `y` gives `nil`.
    untyped_branch: bool,
}

impl Loose {
    fn of(typing: &Typing, node: Option<&Node>) -> Loose {
        Loose {
            chosen_by_untyped: node.is_some_and(|n| chosen_by_untyped(typing, n)),
            untyped_branch: node.is_some_and(|n| untyped_part(typing, n)),
        }
    }
}

const LOCAL_SCOPES: [&str; 5] = ["def", "defs", "class", "module", "sclass"];

fn lambda_block(node: &Node) -> bool {
    matches!(node.ty, "block" | "numblock" | "itblock")
        && node.child_node(0).is_some_and(|call| {
            call.ty == "lambda"
                || (call.ty == "send"
                    && matches!(call.children.first(), Some(Value::Nil))
                    && call.children.get(1).and_then(Value::sym) == Some("lambda"))
        })
}

fn untyped_value(typing: &Typing, node: &Node) -> bool {
    typing
        .type_of(node)
        .is_ok_and(|t| t.to_string() == "untyped")
}

fn untyped_argument(typing: &Typing, node: &Node) -> bool {
    match node.ty {
        "hash" | "kwargs" => node.children.iter().filter_map(Value::node).any(|pair| {
            pair.ty == "pair" && pair.child_node(1).is_some_and(|v| untyped_value(typing, v))
        }),
        "splat" | "block_pass" | "kwsplat" => {
            node.child_node(0).is_some_and(|v| untyped_value(typing, v))
        }
        _ => untyped_value(typing, node),
    }
}

/// Whether a call in the node, outside a nested def, class, or lambda,
/// has an untyped argument and reached a method declared with more than
/// one overload.
fn chosen_by_untyped(typing: &Typing, node: &Node) -> bool {
    if LOCAL_SCOPES.contains(&node.ty) || lambda_block(node) {
        return false;
    }
    if matches!(node.ty, "send" | "csend")
        && node.children.iter().skip(2).filter_map(Value::node).any(|a| untyped_argument(typing, a))
        && let Ok(call) = typing.call_of(node)
        && let CallKind::Typed { method_decls, .. }
        | CallKind::Special { method_decls, .. }
        | CallKind::Error { method_decls, .. } = &call.kind
        && method_decls.iter().any(|d| {
            matches!(d.method_def.member.member(), Member::MethodDefinition { overloads, .. } if overloads.len() > 1)
        })
    {
        return true;
    }
    node.children
        .iter()
        .filter_map(Value::node)
        .any(|c| chosen_by_untyped(typing, c))
}

/// Whether a value the node can end with is untyped.
fn untyped_part(typing: &Typing, node: &Node) -> bool {
    let c = &node.children;
    let parts: &[Value] = match node.ty {
        "if" | "case" | "case_match" => c.get(1..).unwrap_or_default(),
        "when" | "in_pattern" | "begin" | "kwbegin" => {
            c.len().checked_sub(1).map_or(&[], |i| &c[i..])
        }
        "or" | "and" | "rescue" => c,
        "resbody" => c.get(2..3).unwrap_or_default(),
        "ensure" => c.get(..1).unwrap_or_default(),
        _ => return untyped_value(typing, node),
    };
    parts
        .iter()
        .filter_map(Value::node)
        .any(|p| untyped_part(typing, p))
}

fn record(c: &TypeConstruction, node: &Node, kind: Kind, ty: String, loose: Loose) {
    let Some(range) = node.expression() else {
        return;
    };
    let name = c.method_context().and_then(|m| m.name.as_ref());
    c.typing.observations().push(Observation {
        range,
        position: None,
        class: c.module_context().class_name.to_string(),
        method: name.map(|n| n.method_name().into()),
        singleton: name.is_none() || matches!(name, Some(MethodName::Singleton { .. })),
        kind,
        ty,
        loose,
    });
}

pub fn write(c: &TypeConstruction, node: &Node, name: &str, ty: &Ty) {
    if enabled() {
        let loose = Loose::of(&c.typing, node.child_node(1));
        record(c, node, Kind::Write(name.into()), ty.to_string(), loose)
    }
}
// A return inside a lambda leaves the lambda. A regular block keeps the outer method.
pub fn lambda(c: &TypeConstruction, node: &Node) {
    if enabled() {
        record(c, node, Kind::Lambda, String::new(), Loose::default())
    }
}
/// `values` holds the returned values as its children: the return itself,
/// or for `return a, b` the array the checker made of them. Such a return
/// is written as the tuple of its values, the type of what it returns.
pub fn returned(c: &TypeConstruction, node: &Node, values: &Node, ty: &Ty) {
    if enabled() {
        let values: Vec<&Node> = values.children.iter().filter_map(Value::node).collect();
        let ty = if values.len() > 1 {
            let types: Vec<String> = values
                .iter()
                .map(|v| c.typing.type_of(v).unwrap_or(Ty::Any).to_string())
                .collect();
            format!("[{}]", types.join(", "))
        } else {
            ty.to_string()
        };
        let loose = values.iter().fold(Loose::default(), |all, v| {
            let one = Loose::of(&c.typing, Some(v));
            Loose {
                chosen_by_untyped: all.chosen_by_untyped || one.chosen_by_untyped,
                untyped_branch: all.untyped_branch || one.untyped_branch,
            }
        });
        record(c, node, Kind::Return, ty, loose)
    }
}
pub fn body(c: &TypeConstruction, node: &Node, body: Option<&Node>) {
    if enabled() && c.method_context().is_some_and(|m| m.method.is_some()) {
        // The checker keeps no type for `@x ||= v` as a whole. Its value is
        // the variable's after the write, the type of the write it makes.
        let value = body.map(|n| match n.child_node(0) {
            Some(target)
                if matches!(n.ty, "or_asgn" | "and_asgn")
                    && matches!(target.ty, "lvasgn" | "ivasgn" | "gvasgn") =>
            {
                target
            }
            _ => n,
        });
        let ty = value.map_or(Ty::Nil, |n| c.typing.type_of(n).unwrap_or(Ty::Any));
        record(
            c,
            node,
            Kind::Body,
            ty.to_string(),
            Loose::of(&c.typing, value),
        )
    }
}

pub fn append(out: &mut String, items: &[Observation]) {
    if !enabled() {
        return;
    }
    let mut ordered: Vec<_> = items.iter().collect();
    ordered.sort_by_key(|o| (o.range, &o.kind));
    ordered.dedup_by_key(|o| (o.range, &o.kind));
    let mut returns = std::collections::HashMap::<Range, Vec<&Observation>>::new();
    let mut bodies: Vec<&Observation> = vec![];
    for &o in &ordered {
        bodies.retain(|b| b.range.end > o.range.start);
        match o.kind {
            Kind::Body | Kind::Lambda => bodies.push(o),
            Kind::Return => {
                if let Some(b) = bodies.last().filter(|b| {
                    b.kind == Kind::Body
                        && b.method == o.method
                        && b.class == o.class
                        && b.singleton == o.singleton
                }) {
                    returns.entry(b.range).or_default().push(o)
                }
            }
            _ => {}
        }
    }
    for (key, body) in [("results", true), ("assignments", false)] {
        out.push_str(&format!(",\"{key}\":["));
        let mut first = true;
        for o in &ordered {
            if matches!(o.kind, Kind::Return | Kind::Lambda) || body != (o.kind == Kind::Body) {
                continue;
            }
            let Some(p) = o.position else { continue };
            if !first {
                out.push(',')
            }
            first = false;
            out.push_str(&format!(
                "{{\"start\":{{\"line\":{},\"column\":{}}},\"class_name\":",
                p.line + 1,
                p.character
            ));
            string(out, &o.class);
            out.push_str(",\"method_name\":");
            optional(out, &o.method);
            out.push_str(&format!(",\"singleton\":{},", o.singleton));
            if let Kind::Write(name) = &o.kind {
                out.push_str("\"name\":");
                string(out, name);
                out.push_str(",\"type\":");
                string(out, &o.ty);
                loose(out, o.loose);
            } else {
                out.push_str("\"body_type\":");
                string(out, &o.ty);
                loose(out, o.loose);
                out.push_str(",\"returns\":[");
                for (i, r) in returns.get(&o.range).into_iter().flatten().enumerate() {
                    if i > 0 {
                        out.push(',')
                    }
                    out.push_str("{\"type\":");
                    string(out, &r.ty);
                    loose(out, r.loose);
                    out.push('}');
                }
                out.push(']');
            }
            out.push('}');
        }
        out.push(']');
    }
}

// Written only when it holds, as `built` is in a call.
fn loose(out: &mut String, loose: Loose) {
    if loose.chosen_by_untyped {
        out.push_str(",\"chosen_by_untyped\":true");
    }
    if loose.untyped_branch {
        out.push_str(",\"untyped_branch\":true");
    }
}
