//! `scarp check --format=json`: the diagnostics of `steep check` as one JSON document, with
//! what Steep's `Typing` holds about the call each Ruby diagnostic sits on. The format is
//! `docs/json-output.md`; a tool that drives Steep's `TypeCheckService` in-process reads the
//! same facts from `typing.call_of(node:)`, `typing.type_of(node:)`, and the context of a
//! cursor (`test/support/steep_json.rb` reads them so).
//!
//! The boundary: it reads a finished typing and writes text. Which diagnostics a file has, and
//! which are kept, is `services::type_check`'s and `check`'s; the type check that finds the self
//! type under a cursor is the caller's closure.

use crate::hashed::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::diagnostic::Position;
use crate::diagnostic::ruby::RubyDiagnostic;
use crate::diagnostic::{Diagnostic, Level};
use crate::ruby::ast::{Node, Range, Value};
use crate::typing::Typing;

/// The version of the document's shape, written as `"version"`. A change that removes or
/// renames a field, or changes what one means, raises it; a new field does not.
pub const VERSION: u32 = 1;

/// Whether the type checker keeps the calls of its diagnostics. Only `--format=json` reads
/// them, and the self type of a receiverless call costs one more type check of the file, so
/// the other outputs leave it off.
static RECORD_CALLS: AtomicBool = AtomicBool::new(false);

pub fn set_recording(on: bool) {
    RECORD_CALLS.store(on, Ordering::Relaxed);
}

pub fn recording() -> bool {
    RECORD_CALLS.load(Ordering::Relaxed)
}

/// What the document says of a Ruby diagnostic beyond its message and range.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct DiagnosticFacts {
    /// The call the diagnostic's node makes, when the node is a call.
    pub call: Option<CallInfo>,
    /// The context at the diagnostic's start, for a diagnostic the type checker reported.
    pub context: Option<ContextInfo>,
    /// The innermost call whose argument list holds the diagnostic's node, when the node is no
    /// call itself.
    pub enclosing_call: Option<EnclosingCall>,
}

/// A call around a diagnostic's node: its method name, its range, and its arguments.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EnclosingCall {
    pub method_name: String,
    /// The send's range in bytes of the parser text.
    pub bytes: Range,
    /// The same range in lines and characters, filled in when the diagnostic is formatted.
    pub range: (Position, Position),
    pub arguments: Arguments,
}

/// The context at a position, `typing.cursor_context.context` after a type check with that
/// cursor: the self type, the class of the module context, and the method being defined.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ContextInfo {
    pub self_type: String,
    /// `module_context.class_name`.
    pub class_name: String,
    /// `method_context.name`, the bare method name (`greet`); `None` outside a method.
    pub method_name: Option<String>,
}

/// The context at the root of a receiver chain, with what a tool reads there to say where the
/// type was lost: for the method being defined, the signature files of its definitions and
/// whether it has a method type; for an instance variable, whether the type environment holds
/// a type for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootContext {
    pub context: ContextInfo,
    /// `None` outside a method.
    pub method_signature: Option<MethodSignature>,
    /// For an `ivar` root: whether `context.type_env[name]` holds a type.
    pub in_type_env: Option<bool>,
}

/// `method_context.method` and `method_context.method_type` of a context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodSignature {
    /// The buffer name of each definition's member (`method.defs`), in order; `None` when the
    /// method has no definition in the signatures.
    pub files: Option<Vec<String>>,
    /// Whether the context has a method type, from a definition or a `@type method` annotation.
    pub method_type: bool,
}

impl RootContext {
    /// The context `context` at a root that is the instance variable `ivar`, if it is one.
    /// `env` names the signature file of each definition.
    pub fn of(
        context: &crate::type_inference::context::Context<'_>,
        env: &crate::rbs::env::Environment,
        ivar: Option<&str>,
    ) -> RootContext {
        let method_signature = context.method_context.as_ref().map(|m| MethodSignature {
            files: m.method.as_ref().map(|method| {
                method
                    .defs
                    .iter()
                    .map(|d| {
                        let file = d.member.location().file as crate::rbs::env::FileId;
                        env.file(file).path.display().to_string()
                    })
                    .collect()
            }),
            method_type: m.method_type.is_some(),
        });
        RootContext {
            context: ContextInfo::of(context),
            method_signature,
            in_type_env: ivar.map(|name| context.type_env.var(name).is_some()),
        }
    }
}

impl ContextInfo {
    pub fn of(context: &crate::type_inference::context::Context<'_>) -> ContextInfo {
        ContextInfo {
            self_type: context.self_type.to_string(),
            class_name: context.module_context.class_name.to_string(),
            method_name: context
                .method_context
                .as_ref()
                .and_then(|m| m.name.as_ref())
                .map(|n| n.method_name().to_string()),
        }
    }
}

/// The call a diagnostic's node makes, as `typing.call_of(node:)` and `typing.type_of(node:)`
/// print them with Steep's `to_s`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CallInfo {
    /// The call record, when the typing holds one for the node.
    pub method: Option<CallRecord>,
    /// The send's range in bytes of the parser text, without a block on it, as `enclosing_call`
    /// and `--calls` give a send's range.
    pub bytes: Range,
    /// The same range in lines and characters, filled in when the diagnostic is formatted.
    pub range: (Position, Position),
    pub arguments: Arguments,
    /// For a call without a receiver: the self type of the innermost context at the start of
    /// the call, which is what `self` there means.
    pub self_type: Option<String>,
}

/// The arguments of a call, with the type `type_of` gives each.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Arguments {
    /// Each positional argument (every argument but the keyword hash and the block pass): its
    /// node type and, when the typing has one, its type.
    pub arguments: Vec<Argument>,
    /// Each `key: value` pair of the keyword arguments whose key is a symbol literal.
    pub keywords: Vec<(String, Option<String>)>,
    /// The `**value` splats of the keyword arguments.
    pub keyword_splats: Vec<Option<String>>,
    /// The `&value` block pass.
    pub block_pass: Option<Option<String>>,
}

impl Arguments {
    /// The arguments among `nodes`: a send's children from the third on, or a `super`'s.
    pub fn of<'n>(
        nodes: impl Iterator<Item = &'n Node>,
        type_of: &dyn Fn(&Node) -> Option<String>,
    ) -> Arguments {
        let mut out = Arguments::default();
        for arg in nodes {
            match arg.ty {
                "kwargs" => {
                    out.keywords = Self::symbol_pairs(arg, type_of);
                    for item in arg.children.iter().filter_map(Value::node) {
                        if item.ty == "kwsplat" {
                            out.keyword_splats
                                .push(item.child_node(0).and_then(type_of));
                        }
                    }
                }
                "block_pass" => out.block_pass = Some(arg.child_node(0).and_then(type_of)),
                _ => out.arguments.push(Argument {
                    node: arg.ty.to_string(),
                    ty: type_of(arg),
                    entries: (arg.ty == "hash").then(|| Self::symbol_pairs(arg, type_of)),
                }),
            }
        }
        out
    }

    /// The `key: value` pairs of a `kwargs` or `hash` node whose key is a symbol literal, each
    /// with the type of its value.
    fn symbol_pairs(
        hash: &Node,
        type_of: &dyn Fn(&Node) -> Option<String>,
    ) -> Vec<(String, Option<String>)> {
        let mut out = Vec::new();
        for item in hash.children.iter().filter_map(Value::node) {
            if item.ty != "pair" {
                continue;
            }
            let key = item.child_node(0);
            if let (Some(Value::Sym(name)), Some(value)) = (
                key.filter(|k| k.ty == "sym")
                    .and_then(|k| k.children.first()),
                item.child_node(1),
            ) {
                out.push((name.clone(), type_of(value)));
            }
        }
        out
    }
}

/// `TypeInference::MethodCall`'s `method_name`, `receiver_type`, and `return_type`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CallRecord {
    pub method_name: String,
    pub receiver_type: String,
    pub return_type: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Argument {
    pub node: String,
    pub ty: Option<String>,
    /// For a braced hash (`where({a: 1})`): each `key: value` pair whose key is a symbol
    /// literal, with the type of the value, as `keywords` gives the keyword arguments. A tool
    /// that reads the conditions of a query needs the values' types, and the hash's own type
    /// (`::Hash[::Symbol, ::Integer]`) has joined them. `None` for any other node.
    pub entries: Option<Vec<(String, Option<String>)>>,
}

/// The send node of a call node: itself, or a block's call. `None` for any other node, and for
/// a block on `super`, which is no send.
fn send_of(node: &Node) -> Option<&Node> {
    match node.ty {
        "send" | "csend" => Some(node),
        "block" | "numblock" | "itblock" => node
            .child_node(0)
            .filter(|s| s.ty == "send" || s.ty == "csend"),
        _ => None,
    }
}

/// The nodes of a file's tree by address, the key a diagnostic keeps of its node. Built once
/// per file with diagnostics, for `diagnostic_cursors` and `attach_facts` both.
pub struct NodeIndex<'n> {
    root: Option<&'n Node>,
    nodes: HashMap<usize, &'n Node>,
}

impl<'n> NodeIndex<'n> {
    /// The index of `root`'s tree; empty when there are no diagnostics to look up.
    pub fn new(root: Option<&'n Node>, errors: &[RubyDiagnostic]) -> NodeIndex<'n> {
        let mut nodes = HashMap::default();
        if !errors.is_empty() {
            let mut stack: Vec<&Node> = root.into_iter().collect();
            while let Some(n) = stack.pop() {
                nodes.insert(n as *const Node as usize, n);
                stack.extend(n.children.iter().filter_map(Value::node));
            }
        }
        NodeIndex { root, nodes }
    }

    fn node_of(&self, e: &RubyDiagnostic) -> Option<&'n Node> {
        e.node_id.and_then(|id| self.nodes.get(&id).copied())
    }
}

/// What a scope is to the argument list around it: the body of a block, a method, or a class
/// is no argument of the call it sits in.
const SCOPES: [&str; 8] = [
    "block", "numblock", "itblock", "def", "defs", "class", "module", "sclass",
];

/// The nodes from `root` down to `target`, both included, found by identity. Only children
/// whose range holds the target's are entered, so the search follows about one path; a map of
/// every node's parent would cost every file with a diagnostic a pass over its tree.
fn path_to<'n>(root: &'n Node, target: &Node) -> Option<Vec<&'n Node>> {
    let within = |n: &Node| match (n.expression(), target.expression()) {
        (Some(a), Some(b)) => a.start <= b.start && b.end <= a.end,
        _ => true,
    };
    let mut path = vec![root];
    if std::ptr::eq(root, target) {
        return Some(path);
    }
    // Each level's children still to try, deepest last.
    let mut pending: Vec<Vec<&'n Node>> = vec![
        root.children
            .iter()
            .filter_map(Value::node)
            .filter(|c| within(c))
            .rev()
            .collect(),
    ];
    while let Some(level) = pending.last_mut() {
        match level.pop() {
            Some(child) => {
                if std::ptr::eq(child, target) {
                    path.push(child);
                    return Some(path);
                }
                path.push(child);
                pending.push(
                    child
                        .children
                        .iter()
                        .filter_map(Value::node)
                        .filter(|c| within(c))
                        .rev()
                        .collect(),
                );
            }
            None => {
                pending.pop();
                path.pop();
            }
        }
    }
    None
}

/// The innermost `send` or `csend` reached from one of its arguments, climbing from `node`
/// through receivers and argument expressions and stopping at a scope.
fn enclosing_send<'n>(root: &'n Node, node: &Node) -> Option<&'n Node> {
    let path = path_to(root, node)?;
    for pair in path.windows(2).rev() {
        let (parent, child) = (pair[0], pair[1]);
        if matches!(parent.ty, "send" | "csend") {
            let index = parent
                .children
                .iter()
                .position(|c| c.node().is_some_and(|c| std::ptr::eq(c, child)));
            if index.is_some_and(|i| i >= 2) {
                return Some(parent);
            }
        } else if SCOPES.contains(&parent.ty) {
            return None;
        }
    }
    None
}

/// The byte offsets `attach_facts` asks the context of: each diagnostic's start, and the start
/// of each receiverless call a diagnostic sits on.
pub fn diagnostic_cursors(errors: &[RubyDiagnostic], nodes: &NodeIndex<'_>) -> Vec<usize> {
    if nodes.root.is_none() {
        return Vec::new();
    }
    let mut cursors = Vec::new();
    for e in errors {
        if let Some(l) = e.location {
            cursors.push(l.start);
        }
        if let Some(s) = receiverless_call_start(e, nodes) {
            cursors.push(s);
        }
    }
    cursors
}

fn receiverless_call_start(e: &RubyDiagnostic, nodes: &NodeIndex<'_>) -> Option<usize> {
    nodes
        .node_of(e)
        .filter(|n| send_of(n).is_some_and(|s| s.child_node(0).is_none()))
        .and_then(|n| n.expression())
        .map(|r| r.start)
}

/// Fills `facts` of each diagnostic: the call of each whose node is a call (`send`, `csend`,
/// or a block on one), the call around each whose node is an argument, and the context at the
/// start of each that has a location. `context_at` answers the context at each offset
/// `diagnostic_cursors` gave, as a type check with that cursor finds it.
pub fn attach_facts<'a>(
    errors: &mut [RubyDiagnostic],
    nodes: &NodeIndex<'a>,
    typing: &Typing<'a>,
    context_at: &dyn Fn(usize) -> Option<ContextInfo>,
) {
    let Some(root) = nodes.root else { return };
    let type_of = |n: &Node| typing.type_of(n).ok().map(|t| t.to_string());
    for e in errors.iter_mut() {
        let call_start = receiverless_call_start(e, nodes);
        let mut facts = DiagnosticFacts {
            context: e.location.and_then(|l| context_at(l.start)),
            ..DiagnosticFacts::default()
        };
        let node = nodes.node_of(e);
        if let Some(node) = node
            && let Some(send) = send_of(node)
        {
            facts.call = Some(CallInfo {
                method: typing.call_of(node).ok().map(|c| CallRecord {
                    method_name: c.method_name.clone(),
                    receiver_type: c.receiver_type.to_string(),
                    return_type: c.return_type.to_string(),
                }),
                bytes: send.expression().unwrap_or(Range::new(0, 0)),
                range: (ORIGIN, ORIGIN),
                arguments: Arguments::of(
                    send.children.iter().skip(2).filter_map(Value::node),
                    &type_of,
                ),
                self_type: call_start.and_then(context_at).map(|c| c.self_type),
            });
        } else if let Some(around) = node.and_then(|n| enclosing_send(root, n)) {
            facts.enclosing_call = Some(EnclosingCall {
                method_name: match around.children.get(1) {
                    Some(Value::Sym(s)) => s.clone(),
                    _ => String::new(),
                },
                bytes: around.expression().unwrap_or(Range::new(0, 0)),
                range: (ORIGIN, ORIGIN),
                arguments: Arguments::of(
                    around.children.iter().skip(2).filter_map(Value::node),
                    &type_of,
                ),
            });
        }
        if facts != DiagnosticFacts::default() {
            e.facts = Some(Box::new(facts));
        }
    }
}

const ORIGIN: Position = Position {
    line: 0,
    character: 0,
};

/// One file of the document: its path relative to the Steepfile's directory, whether it is
/// Ruby or a signature, and its diagnostics.
pub struct File<'d> {
    pub path: &'d str,
    pub signature: bool,
    pub diagnostics: &'d [Diagnostic],
    /// A Ruby file's status, unchecked code, call counts, and calls.
    pub ruby: Option<&'d crate::json_facts::RubyFacts>,
}

/// The document `scarp check --format=json` writes. Files come sorted by path, and each
/// file's diagnostics in the order `--save-expectations` writes them. `targets` is the
/// `"targets"` array, already written.
pub fn document(files: &[File<'_>], targets: &str) -> String {
    let mut files: Vec<&File<'_>> = files.iter().collect();
    files.sort_by(|a, b| a.path.cmp(b.path));
    let mut out = format!("{{\"version\":{VERSION},\"files\":[");
    for (i, f) in files.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("\n{\"path\":");
        string(&mut out, f.path);
        out.push_str(",\"kind\":");
        out.push_str(if f.signature {
            "\"signature\""
        } else {
            "\"ruby\""
        });
        if let Some(facts) = f.ruby {
            crate::json_facts::write_head(&mut out, facts);
        }
        out.push_str(",\"diagnostics\":[");
        let mut ds = f.diagnostics.to_vec();
        crate::expectations::sort(&mut ds);
        for (j, d) in ds.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            out.push_str("\n ");
            diagnostic(&mut out, d);
        }
        out.push(']');
        if let Some(facts) = f.ruby {
            crate::json_facts::write_calls(&mut out, facts);
        }
        out.push('}');
    }
    out.push_str("\n],\"targets\":");
    out.push_str(targets);
    out.push_str("}\n");
    out
}

fn diagnostic(out: &mut String, d: &Diagnostic) {
    let severity = match d.severity {
        Level::Error => "error",
        Level::Warning => "warning",
        Level::Information => "information",
        Level::Hint => "hint",
    };
    out.push_str("{\"code\":");
    string(out, &d.code);
    out.push_str(&format!(",\"severity\":\"{severity}\""));
    out.push_str(&format!(
        ",\"start\":{{\"line\":{},\"column\":{}}},\"end\":{{\"line\":{},\"column\":{}}}",
        d.start.line + 1,
        d.start.character,
        d.end.line + 1,
        d.end.character
    ));
    out.push_str(",\"header\":");
    string(out, d.message.split('\n').next().unwrap_or(""));
    out.push_str(",\"message\":");
    string(out, &d.message);
    if let Some(facts) = &d.facts {
        if let Some(call) = &facts.call {
            out.push_str(",\"call\":");
            call_info(out, call);
        }
        if let Some(c) = &facts.context {
            out.push_str(",\"context\":");
            context_info(out, c);
        }
        if let Some(e) = &facts.enclosing_call {
            out.push_str(",\"enclosing_call\":{\"method_name\":");
            string(out, &e.method_name);
            out.push(',');
            crate::json_facts::position(out, e.range);
            out.push(',');
            write_arguments(out, &e.arguments);
            out.push('}');
        }
    }
    out.push('}');
}

pub fn context_info(out: &mut String, c: &ContextInfo) {
    context_fields(out, c);
    out.push('}');
}

fn context_fields(out: &mut String, c: &ContextInfo) {
    out.push_str("{\"self_type\":");
    string(out, &c.self_type);
    out.push_str(",\"class_name\":");
    string(out, &c.class_name);
    out.push_str(",\"method_name\":");
    optional(out, &c.method_name);
}

/// `"context":{...}` of a receiver chain's root, and `"in_type_env"` for an instance
/// variable; `"context":null` where no context holds the root.
pub fn root_context(out: &mut String, root: Option<&RootContext>) {
    let Some(root) = root else {
        out.push_str("\"context\":null");
        return;
    };
    out.push_str("\"context\":");
    context_fields(out, &root.context);
    out.push_str(",\"method_signature\":");
    match &root.method_signature {
        Some(m) => {
            out.push_str("{\"files\":");
            match &m.files {
                Some(files) => {
                    out.push('[');
                    for (i, f) in files.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        string(out, f);
                    }
                    out.push(']');
                }
                None => out.push_str("null"),
            }
            out.push_str(&format!(",\"method_type\":{}}}", m.method_type));
        }
        None => out.push_str("null"),
    }
    out.push('}');
    if let Some(known) = root.in_type_env {
        out.push_str(&format!(",\"in_type_env\":{known}"));
    }
}

pub fn optional(out: &mut String, s: &Option<String>) {
    match s {
        Some(s) => string(out, s),
        None => out.push_str("null"),
    }
}

fn call_info(out: &mut String, c: &CallInfo) {
    out.push('{');
    match &c.method {
        Some(m) => {
            out.push_str("\"method_name\":");
            string(out, &m.method_name);
            out.push_str(",\"receiver_type\":");
            string(out, &m.receiver_type);
            out.push_str(",\"return_type\":");
            string(out, &m.return_type);
        }
        None => out.push_str("\"method_name\":null,\"receiver_type\":null,\"return_type\":null"),
    }
    out.push(',');
    crate::json_facts::position(out, c.range);
    out.push(',');
    write_arguments(out, &c.arguments);
    if let Some(s) = &c.self_type {
        out.push_str(",\"self_type\":");
        string(out, s);
    }
    out.push('}');
}

/// `"arguments":[...],"keywords":{...},"keyword_splats":[...]`, and `"block_pass"` when the
/// call passes a block.
pub fn write_arguments(out: &mut String, c: &Arguments) {
    out.push_str("\"arguments\":[");
    for (i, a) in c.arguments.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"node\":");
        string(out, &a.node);
        out.push_str(",\"type\":");
        optional(out, &a.ty);
        if let Some(entries) = &a.entries {
            out.push_str(",\"entries\":");
            write_pairs(out, entries);
        }
        out.push('}');
    }
    out.push_str("],\"keywords\":");
    write_pairs(out, &c.keywords);
    out.push_str(",\"keyword_splats\":[");
    for (i, ty) in c.keyword_splats.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        optional(out, ty);
    }
    out.push(']');
    if let Some(b) = &c.block_pass {
        out.push_str(",\"block_pass\":");
        optional(out, b);
    }
}

/// `{"name":type,...}`: symbol keys to the types of their values.
/// Ruby accepts duplicate keys with last-write-wins semantics, whereas strict JSON parsers
/// (such as Ruby's JSON 3.3+) reject duplicate object keys; keep the last value per key
/// while preserving first-seen key order.
fn write_pairs(out: &mut String, pairs: &[(String, Option<String>)]) {
    let mut deduped: Vec<(&str, &Option<String>)> = Vec::with_capacity(pairs.len());
    for (name, ty) in pairs {
        if let Some(entry) = deduped.iter_mut().find(|(k, _)| *k == name.as_str()) {
            entry.1 = ty;
        } else {
            deduped.push((name.as_str(), ty));
        }
    }
    out.push('{');
    for (i, (name, ty)) in deduped.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        string(out, name);
        out.push(':');
        optional(out, ty);
    }
    out.push('}');
}

/// A JSON string (RFC 8259): the two characters that must be escaped, and every control
/// character; everything else is written as UTF-8.
pub fn string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_escape_quotes_backslashes_and_controls() {
        let mut out = String::new();
        string(&mut out, "a\"b\\c\nd\u{1}é");
        assert_eq!(out, "\"a\\\"b\\\\c\\nd\\u0001é\"");
    }
}
