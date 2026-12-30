//! Every place of a file that gives a value, with the type the checker has for it: the rows of
//! `scarp check --format=json --values` and the counts of `scarp coverage`. How the places are
//! chosen is written in `docs/coverage.md`, so that a share of typed places means one thing.
//!
//! The boundary: it chooses the places from the parsed tree alone and only then looks a type up in
//! a finished typing. So code the checker never reached is still a place, with no type, and no
//! share grows because the checker gave up on some code.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::diagnostic::Position;
use crate::hashed::HashMap;
use crate::rbs::ast::TypeName;
use crate::ruby::ast::{Node, Range, Value};
use crate::types::{NameKind, Ty};
use crate::typing::Typing;

static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// What a place is in the text, in the order `scarp coverage` prints them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Call,
    LocalRead,
    InstanceVariableRead,
    GlobalRead,
    Constant,
    SelfRead,
    OperatorWrite,
    Other,
    Parameter,
    BlockParameter,
    Binding,
    Literal,
    Collection,
    Lambda,
}

impl Kind {
    pub const ALL: [Kind; 14] = [
        Kind::Call,
        Kind::LocalRead,
        Kind::InstanceVariableRead,
        Kind::GlobalRead,
        Kind::Constant,
        Kind::SelfRead,
        Kind::OperatorWrite,
        Kind::Other,
        Kind::Parameter,
        Kind::BlockParameter,
        Kind::Binding,
        Kind::Literal,
        Kind::Collection,
        Kind::Lambda,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Call => "call",
            Kind::LocalRead => "local_read",
            Kind::InstanceVariableRead => "instance_variable_read",
            Kind::GlobalRead => "global_read",
            Kind::Constant => "constant",
            Kind::SelfRead => "self",
            Kind::OperatorWrite => "operator_write",
            Kind::Other => "other",
            Kind::Parameter => "parameter",
            Kind::BlockParameter => "block_parameter",
            Kind::Binding => "binding",
            Kind::Literal => "literal",
            Kind::Collection => "collection_literal",
            Kind::Lambda => "lambda_literal",
        }
    }

    /// Whether the text writes the value out. Its class is never in doubt, so a share that counts
    /// it says how many literals a project has and not how much the checker knows.
    pub fn literal(self) -> bool {
        matches!(self, Kind::Literal | Kind::Collection | Kind::Lambda)
    }
}

/// How much the type says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    /// No part of the type is `untyped`.
    Typed,
    /// The type names something and holds an `untyped`, as `Array[untyped]` does.
    Partial,
    Untyped,
    /// `void` or `top`: the signature says that nobody may use the value.
    Void,
    /// The checker has no type for the place.
    Unchecked,
}

impl State {
    pub const ALL: [State; 5] = [
        State::Typed,
        State::Partial,
        State::Untyped,
        State::Void,
        State::Unchecked,
    ];

    pub fn name(self) -> &'static str {
        match self {
            State::Typed => "typed",
            State::Partial => "partial",
            State::Untyped => "untyped",
            State::Void => "void",
            State::Unchecked => "unchecked",
        }
    }

    fn of(ty: Option<&Ty>) -> State {
        match ty {
            None => State::Unchecked,
            Some(Ty::Void | Ty::Top) => State::Void,
            Some(t) if all_untyped(t) => State::Untyped,
            Some(t) if holds_untyped(t) => State::Partial,
            Some(_) => State::Typed,
        }
    }
}

/// `untyped` in a union lets every call through, so such a union says no more than `untyped`.
fn all_untyped(ty: &Ty) -> bool {
    match ty {
        Ty::Any => true,
        Ty::Union(members) => members.iter().any(all_untyped),
        Ty::Intersection(members) => members.iter().all(all_untyped),
        _ => false,
    }
}

fn holds_untyped(ty: &Ty) -> bool {
    if matches!(ty, Ty::Any) {
        return true;
    }
    ty.each_child().into_iter().any(holds_untyped)
}

/// The checker gives a literal the type that its place asks for, as `Symbol | Array[untyped]` for the
/// argument of `includes(:items)`. That says less than the text does.
fn says_the_class(ty: &Ty) -> bool {
    State::of(Some(ty)) == State::Typed
        && !matches!(
            ty,
            Ty::Name {
                kind: NameKind::Interface,
                ..
            }
        )
}

/// The type that the text of a literal shows, whatever its place asks for.
fn class_of(node: &Node) -> Option<Ty> {
    let name = match node.ty {
        "int" => "::Integer",
        "float" => "::Float",
        "rational" => "::Rational",
        "complex" => "::Complex",
        "str" | "dstr" => "::String",
        "sym" | "dsym" => "::Symbol",
        "regexp" => "::Regexp",
        "true" | "false" => return Some(Ty::Boolean),
        "nil" => return Some(Ty::Nil),
        _ => return None,
    };
    Some(Ty::instance(TypeName::parse(name), Vec::new()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub kind: Kind,
    /// The name the text reads, binds, or calls.
    pub name: Option<String>,
    pub bytes: Range,
    pub range: (Position, Position),
    pub ty: Option<String>,
    pub state: State,
}

const ZERO: Position = Position {
    line: 0,
    character: 0,
};

type Key = (&'static str, Option<Range>, Option<String>);

fn key(node: &Node) -> Key {
    let name = match node.ty {
        "send" | "csend" => node.children.get(1),
        _ => None,
    };
    (
        node.ty,
        node.expression(),
        name.and_then(Value::sym).map(str::to_string),
    )
}

/// The places of a tree, in the order they start.
pub fn places(root: Option<&Node>, typing: &Typing) -> Vec<Place> {
    let Some(root) = root else { return Vec::new() };
    let mut walk = Walk {
        typing,
        copies: None,
        found: Vec::new(),
    };
    walk.value(root, root);
    walk.found.sort_by_key(|p| (p.bytes.start, p.bytes.end));
    walk.found
}

struct Walk<'t, 'a> {
    typing: &'t Typing<'a>,
    /// The checker types some nodes through copies it builds (`json_facts::Lookup`), so a node with
    /// no type of its own is looked for by its type, range, and name.
    copies: Option<HashMap<Key, Ty>>,
    found: Vec<Place>,
}

impl Walk<'_, '_> {
    fn type_of(&mut self, node: &Node) -> Option<Ty> {
        if let Some(ty) = self.typing.bound_type(node) {
            return Some(ty);
        }
        if let Ok(ty) = self.typing.type_of(node) {
            return Some(ty);
        }
        let typing = self.typing;
        self.copies
            .get_or_insert_with(|| {
                typing
                    .each_typing()
                    .into_iter()
                    .map(|(n, t)| (key(n), t.ty().clone()))
                    .collect()
            })
            .get(&key(node))
            .cloned()
    }

    /// `typed` is the node that holds the value's type: the node itself, or a block or a type
    /// comment around it.
    fn add(&mut self, kind: Kind, node: &Node, typed: &Node, name: Option<&str>) {
        let ty = self.type_of(typed);
        self.push(kind, node, ty, name);
    }

    fn push(&mut self, kind: Kind, node: &Node, ty: Option<Ty>, name: Option<&str>) {
        let Some(bytes) = node.expression() else {
            return;
        };
        self.found.push(Place {
            kind,
            name: name.map(str::to_string),
            bytes,
            range: (ZERO, ZERO),
            state: State::of(ty.as_ref()),
            // `!x` has the type of a test, which no signature can write.
            ty: ty.map(|t| match t {
                Ty::Logic(_) => "bool".to_string(),
                t => t.to_string(),
            }),
        });
    }

    fn values<'n>(&mut self, nodes: impl IntoIterator<Item = &'n Value>) {
        for node in nodes.into_iter().filter_map(Value::node) {
            self.value(node, node);
        }
    }

    fn value(&mut self, node: &Node, typed: &Node) {
        let name = node.children.first().and_then(Value::sym);
        match node.ty {
            "int" | "float" | "rational" | "complex" | "str" | "sym" | "true" | "false" | "nil"
            | "regexp" | "dstr" | "dsym" | "xstr" => {
                if node.ty == "xstr" {
                    self.add(Kind::Other, node, typed, None);
                } else {
                    let ty = self.type_of(typed).filter(says_the_class);
                    self.push(Kind::Literal, node, ty.or_else(|| class_of(node)), None);
                }
                self.interpolated(node);
            }
            "array" | "hash" | "irange" | "erange" => {
                self.add(Kind::Collection, node, typed, None);
                self.values(&node.children);
            }
            "lvar" => self.add(Kind::LocalRead, node, typed, name),
            "ivar" => self.add(Kind::InstanceVariableRead, node, typed, name),
            "gvar" | "cvar" | "back_ref" | "nth_ref" => {
                self.add(Kind::GlobalRead, node, typed, name);
            }
            "self" => self.add(Kind::SelfRead, node, typed, None),
            "const" => {
                let name = node.children.get(1).and_then(Value::sym);
                self.add(Kind::Constant, node, typed, name);
                // `A::B` names one constant. Only a scope that runs, as in `self.class::B`, is a
                // value of its own.
                self.scope(node.child_node(0));
            }
            "send" | "csend" => self.call(node, typed),
            "super" | "zsuper" | "yield" => {
                self.add(
                    Kind::Call,
                    node,
                    typed,
                    Some(node.ty.trim_start_matches('z')),
                );
                self.values(&node.children);
            }
            "block" | "numblock" | "itblock" => self.block(node, typed),
            "op_asgn" | "or_asgn" | "and_asgn" => {
                let target = node.child_node(0);
                // The checker keeps the value of `@x ||= y` on the write.
                let ty = self
                    .type_of(typed)
                    .or_else(|| target.and_then(|t| self.type_of(t)));
                self.push(Kind::OperatorWrite, node, ty, None);
                if let Some(target) = target {
                    self.target(target, false);
                }
                self.values(node.children.last());
            }
            // The value is the right side's, which is a place already.
            "lvasgn" | "ivasgn" | "gvasgn" | "cvasgn" => self.values(&node.children),
            "casgn" => self.values(node.children.get(2)),
            "masgn" => {
                if let Some(targets) = node.child_node(0) {
                    self.target(targets, true);
                }
                self.values(node.children.get(1));
            }
            "for" => {
                if let Some(target) = node.child_node(0) {
                    self.target(target, true);
                }
                self.values(&node.children[1..]);
            }
            "resbody" => {
                // `rescue A, B` has an array in the tree that the text does not write.
                if let Some(classes) = node.child_node(0) {
                    self.values(&classes.children);
                }
                if let Some(target) = node.child_node(1) {
                    self.target(target, true);
                }
                self.values(node.children.get(2));
            }
            "def" => {
                if let Some(args) = node.child_node(1) {
                    self.parameters(args, Kind::Parameter);
                }
                self.values(node.children.get(2));
            }
            "defs" => {
                if let Some(args) = node.child_node(2) {
                    self.parameters(args, Kind::Parameter);
                }
                self.values(node.children.get(3));
            }
            // The name is no value, but the superclass is an expression that runs.
            "class" => self.values(&node.children[1..]),
            "module" => self.values(node.children.get(1)),
            "pair" => {
                // A symbol key names the value beside it.
                if let Some(key) = node.child_node(0).filter(|k| k.ty != "sym") {
                    self.value(key, key);
                }
                self.values(node.children.get(1));
            }
            // Its operand never runs.
            "defined?" => self.add(Kind::Other, node, typed, None),
            "match_pattern_p" | "iflipflop" | "eflipflop" => {
                self.add(Kind::Other, node, typed, None);
                self.values(&node.children);
            }
            "match_with_lvasgn" => {
                self.add(Kind::Call, node, typed, Some("=~"));
                self.values(&node.children);
            }
            "match_var" => self.add(Kind::Binding, node, node, name),
            // The names of methods, and what ends no value.
            "alias" | "undef" | "regopt" | "cbase" => {}
            // `x #: T` says the type of x in place of the checker's.
            "assertion" | "tapp" => {
                if let Some(inner) = node.child_node(0) {
                    self.value(inner, typed);
                }
            }
            // Parentheses with one value in them give that value.
            "begin" if node.children.len() == 1 && typed.ty == "assertion" => {
                if let Some(inner) = node.child_node(0) {
                    self.value(inner, typed);
                }
            }
            // What is left gives on the value of one of its parts, or none: a sequence, a branch,
            // a loop, a jump, a splat, a pattern.
            _ => self.values(&node.children),
        }
    }

    fn scope(&mut self, scope: Option<&Node>) {
        match scope {
            Some(n) if n.ty == "const" => self.scope(n.child_node(0)),
            Some(n) => self.value(n, n),
            None => {}
        }
    }

    /// The code in `#{}`. The text around it is a part of the literal.
    fn interpolated(&mut self, node: &Node) {
        for part in node.children.iter().filter_map(Value::node) {
            match part.ty {
                "str" | "regopt" => {}
                "dstr" => self.interpolated(part),
                _ => self.value(part, part),
            }
        }
    }

    fn call(&mut self, node: &Node, typed: &Node) {
        let name = node.children.get(1).and_then(Value::sym).unwrap_or("");
        // `a.b = v` and `a[i] = v` give v, whatever the method returns.
        if !writes_attribute(name) {
            self.add(Kind::Call, node, typed, Some(name));
        }
        self.values(&node.children);
    }

    fn block(&mut self, node: &Node, typed: &Node) {
        let call = node.child_node(0);
        let lambda = call.is_some_and(|c| {
            c.ty == "lambda"
                || (c.ty == "send"
                    && c.child_node(0).is_none()
                    && c.children.get(1).and_then(Value::sym) == Some("lambda"))
        });
        if lambda {
            self.add(Kind::Lambda, node, typed, None);
        } else if let Some(call) = call {
            self.value(call, typed);
        }
        if let Some(args) = node.child_node(1) {
            self.parameters(args, Kind::BlockParameter);
        }
        self.values(node.children.get(2));
    }

    /// Each parameter with a name. A `*` with none binds nothing that the text can read.
    fn parameters(&mut self, args: &Node, kind: Kind) {
        for arg in args.children.iter().filter_map(Value::node) {
            match arg.ty {
                "procarg0" | "mlhs" if arg.child_node(0).is_some() => self.parameters(arg, kind),
                // `|a; b|` makes a local with no value yet.
                "shadowarg" | "forward_arg" | "forward_args" => {}
                _ => {
                    if let Some(name) = arg.children.first().and_then(Value::sym) {
                        self.add(kind, arg, arg, Some(name));
                    }
                    self.values(arg.children.get(1));
                }
            }
        }
    }

    /// The left side of a write. With `binds`, a name there gets a value that no expression of its
    /// own gives, as in `a, b = pair`.
    fn target(&mut self, node: &Node, binds: bool) {
        match node.ty {
            "lvasgn" | "ivasgn" | "gvasgn" | "cvasgn" => {
                if binds {
                    let name = node.children.first().and_then(Value::sym);
                    self.add(Kind::Binding, node, node, name);
                }
            }
            "mlhs" | "splat" => {
                for part in node.children.iter().filter_map(Value::node) {
                    self.target(part, binds);
                }
            }
            "casgn" => self.scope(node.child_node(0)),
            // The receiver and the index of `a.b, c[i] = pair`.
            _ => self.values(&node.children),
        }
    }
}

fn writes_attribute(name: &str) -> bool {
    name.ends_with('=') && !matches!(name, "==" | "===" | "!=" | "<=" | ">=")
}

/// `,"values":[...]`, one place to a line.
pub fn write(out: &mut String, places: &[Place]) {
    use crate::json_output::{optional, string};
    out.push_str("\n,\"values\":[");
    for (i, p) in places.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("\n  {\"kind\":");
        string(out, p.kind.name());
        out.push_str(",\"name\":");
        optional(out, &p.name);
        out.push(',');
        crate::json_facts::position(out, p.range);
        out.push_str(",\"type\":");
        optional(out, &p.ty);
        out.push_str(",\"state\":");
        string(out, p.state.name());
        out.push('}');
    }
    out.push(']');
}
