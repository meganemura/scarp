//! Keep the values seen by construction for JSON. Only saved typings contribute,
//! so trying a different overload cannot leave a second answer behind.
use crate::construction::TypeConstruction;
use crate::diagnostic::Position;
use crate::json_output::{optional, string};
use crate::method_name::MethodName;
use crate::ruby::ast::{Node, Range};
use crate::types::Ty;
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
}

fn record(c: &TypeConstruction, node: &Node, kind: Kind, ty: String) {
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
    });
}

pub fn write(c: &TypeConstruction, node: &Node, name: &str, ty: &Ty) {
    if enabled() {
        record(c, node, Kind::Write(name.into()), ty.to_string())
    }
}
// A return inside a lambda leaves the lambda. A regular block keeps the outer method.
pub fn lambda(c: &TypeConstruction, node: &Node) {
    if enabled() {
        record(c, node, Kind::Lambda, String::new())
    }
}
pub fn returned(c: &TypeConstruction, node: &Node, ty: &Ty) {
    if enabled() {
        record(c, node, Kind::Return, ty.to_string())
    }
}
pub fn body(c: &TypeConstruction, node: &Node, body: Option<&Node>) {
    if enabled() && c.method_context().is_some_and(|m| m.method.is_some()) {
        let ty = body.map_or(Ty::Nil, |n| c.typing.type_of(n).unwrap_or(Ty::Any));
        record(c, node, Kind::Body, ty.to_string())
    }
}

pub fn append(out: &mut String, items: &[Observation]) {
    if !enabled() {
        return;
    }
    let mut ordered: Vec<_> = items.iter().collect();
    ordered.sort_by_key(|o| (o.range, &o.kind));
    ordered.dedup_by_key(|o| (o.range, &o.kind));
    let mut returns = std::collections::HashMap::<Range, Vec<&str>>::new();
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
                    returns.entry(b.range).or_default().push(&o.ty)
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
            } else {
                out.push_str("\"body_type\":");
                string(out, &o.ty);
                out.push_str(",\"return_types\":[");
                for (i, t) in returns.get(&o.range).into_iter().flatten().enumerate() {
                    if i > 0 {
                        out.push(',')
                    }
                    string(out, t)
                }
                out.push(']');
            }
            out.push('}');
        }
        out.push(']');
    }
}
