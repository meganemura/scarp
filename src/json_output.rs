//! `scarp check --format=json`: the diagnostics of `steep check` as one JSON document, with
//! what Steep's `Typing` holds about the call each Ruby diagnostic sits on. The format is
//! `docs/json-output.md`; a tool that drives Steep's `TypeCheckService` in-process reads the
//! same facts from `typing.call_of(node:)`, `typing.type_of(node:)`, and the context of a
//! cursor (`test/support/steep_json.rb` reads them so).
//!
//! The boundary: it reads a finished typing and writes text. Which diagnostics a file has, and
//! which are kept, is `services::type_check`'s and `check`'s; the type check that finds the self
//! type under a cursor is the caller's closure.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::diagnostic::ruby::RubyDiagnostic;
use crate::diagnostic::{Diagnostic, Level};
use crate::ruby::ast::{Node, Value};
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CallInfo {
    /// The call record, when the typing holds one for the node.
    pub method: Option<CallRecord>,
    /// Each positional argument (every argument but the keyword hash and the block pass): its
    /// node type and, when the typing has one, its type.
    pub arguments: Vec<Argument>,
    /// Each `key: value` pair of the keyword arguments whose key is a symbol literal.
    pub keywords: Vec<(String, Option<String>)>,
    /// The `**value` splats of the keyword arguments.
    pub keyword_splats: Vec<Option<String>>,
    /// The `&value` block pass.
    pub block_pass: Option<Option<String>>,
    /// For a call without a receiver: the self type of the innermost context at the start of
    /// the call, which is what `self` there means.
    pub self_type: Option<String>,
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

/// Every node of the tree by address, the key a diagnostic keeps of its node.
fn nodes_by_address(root: &Node) -> HashMap<usize, &Node> {
    let mut out = HashMap::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        out.insert(n as *const Node as usize, n);
        for c in &n.children {
            if let Value::Node(c) = c {
                stack.push(c);
            }
        }
    }
    out
}

/// `self_type_at` answers the self type of the context under a cursor at a byte offset of the
/// parser text, as a type check with that cursor finds it.
/// Fills `facts` of each diagnostic: the call of each whose node is a call (`send`, `csend`,
/// or a block on one), and the context at the start of each that has a location.
/// `contexts_at` answers the context at each of a list of byte offsets of the parser text, as
/// a type check with that cursor finds it; it is called once per file.
pub fn attach_facts<'a>(
    errors: &mut [RubyDiagnostic],
    root: Option<&'a Node>,
    typing: &Typing<'a>,
    contexts_at: &mut dyn FnMut(&[usize]) -> Vec<Option<ContextInfo>>,
) {
    let Some(root) = root else { return };
    if errors.is_empty() {
        return;
    }
    let nodes = nodes_by_address(root);
    let type_of = |n: &Node| typing.type_of(n).ok().map(|t| t.to_string());
    // Every cursor of the file first, so one check answers them all.
    let mut cursors: Vec<usize> = Vec::new();
    let mut call_starts: Vec<Option<usize>> = Vec::new();
    for e in errors.iter() {
        if let Some(l) = e.location {
            cursors.push(l.start);
        }
        let start = e
            .node_id
            .and_then(|id| nodes.get(&id).copied())
            .filter(|n| send_of(n).is_some_and(|s| s.child_node(0).is_none()))
            .and_then(|n| n.expression())
            .map(|r| r.start);
        if let Some(s) = start {
            cursors.push(s);
        }
        call_starts.push(start);
    }
    cursors.sort_unstable();
    cursors.dedup();
    let contexts = contexts_at(&cursors);
    let context_at = |pos: usize| -> Option<ContextInfo> {
        let i = cursors.binary_search(&pos).ok()?;
        contexts.get(i).cloned().flatten()
    };
    for (e, call_start) in errors.iter_mut().zip(call_starts) {
        let mut facts = DiagnosticFacts {
            context: e.location.and_then(|l| context_at(l.start)),
            ..DiagnosticFacts::default()
        };
        if let Some(node) = e.node_id.and_then(|id| nodes.get(&id).copied())
            && let Some(send) = send_of(node)
        {
            let mut info = CallInfo {
                method: typing.call_of(node).ok().map(|c| CallRecord {
                    method_name: c.method_name.clone(),
                    receiver_type: c.receiver_type.to_string(),
                    return_type: c.return_type.to_string(),
                }),
                ..CallInfo::default()
            };
            for arg in send.children.iter().skip(2).filter_map(Value::node) {
                match arg.ty {
                    "kwargs" => {
                        for item in arg.children.iter().filter_map(Value::node) {
                            match item.ty {
                                "pair" => {
                                    let key = item.child_node(0);
                                    if let (Some(Value::Sym(name)), Some(value)) = (
                                        key.filter(|k| k.ty == "sym")
                                            .and_then(|k| k.children.first()),
                                        item.child_node(1),
                                    ) {
                                        info.keywords.push((name.clone(), type_of(value)));
                                    }
                                }
                                "kwsplat" => info
                                    .keyword_splats
                                    .push(item.child_node(0).and_then(type_of)),
                                _ => {}
                            }
                        }
                    }
                    "block_pass" => info.block_pass = Some(arg.child_node(0).and_then(type_of)),
                    _ => info.arguments.push(Argument {
                        node: arg.ty.to_string(),
                        ty: type_of(arg),
                    }),
                }
            }
            info.self_type = call_start.and_then(context_at).map(|c| c.self_type);
            facts.call = Some(info);
        }
        if facts != DiagnosticFacts::default() {
            e.facts = Some(Box::new(facts));
        }
    }
}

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
    }
    out.push('}');
}

pub fn context_info(out: &mut String, c: &ContextInfo) {
    out.push_str("{\"self_type\":");
    string(out, &c.self_type);
    out.push_str(",\"class_name\":");
    string(out, &c.class_name);
    out.push_str(",\"method_name\":");
    optional(out, &c.method_name);
    out.push('}');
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
    out.push_str(",\"arguments\":[");
    for (i, a) in c.arguments.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"node\":");
        string(out, &a.node);
        out.push_str(",\"type\":");
        optional(out, &a.ty);
        out.push('}');
    }
    out.push_str("],\"keywords\":{");
    for (i, (name, ty)) in c.keywords.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        string(out, name);
        out.push(':');
        optional(out, ty);
    }
    out.push_str("},\"keyword_splats\":[");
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
    if let Some(s) = &c.self_type {
        out.push_str(",\"self_type\":");
        string(out, s);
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
