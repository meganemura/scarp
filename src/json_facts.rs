//! What `scarp check --format=json` says of a Ruby file beyond its diagnostics: whether Steep's
//! `TypeCheckService` kept a typing for it (`SourceFile` `with_typing`, `with_syntax_error`, or
//! `no_data`), the code it left unchecked, the count of each kind of call `steep stats` counts,
//! and with `--calls` every call with the types around it. The format is `docs/json-output.md`.
//!
//! The boundary: it reads a finished typing and a file's status and keeps what they say until
//! `check` collects it. The type checker (`construction::checker`) hands over the typing's part
//! and `services::type_check::check_file` the status, each on the worker thread that checks the
//! file, so neither signature carries it; `check` takes the result after each file.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::diagnostic::Position;
use crate::diagnostic::ruby::{Kind, RubyDiagnostic};
use crate::ruby::ast::{Node, Range, Value};
use crate::services::type_check::{SourceFile, SourceText};
use crate::type_inference::method_call::CallKind;
use crate::typing::Typing;

/// Whether the type checker hands over what it finds of each file: under `--format=json` and
/// `scarp stats`, which read it.
static RECORDING: AtomicBool = AtomicBool::new(false);

pub fn set_recording(on: bool) {
    RECORDING.store(on, Ordering::Relaxed);
}

pub fn recording() -> bool {
    RECORDING.load(Ordering::Relaxed)
}

/// Whether `--calls` asked for every call of every file. A Rails application has hundreds of
/// thousands, so the document leaves them out unless asked.
static CALL_SITES: AtomicBool = AtomicBool::new(false);

pub fn set_call_sites(on: bool) {
    CALL_SITES.store(on, Ordering::Relaxed);
}

pub fn call_sites() -> bool {
    CALL_SITES.load(Ordering::Relaxed)
}

/// `SourceFile`'s three states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// `with_typing`.
    Typed,
    /// `with_syntax_error`: a Ruby syntax error or an annotation that does not parse.
    SyntaxError,
    /// `no_data`.
    NoData,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Typed => "typed",
            Status::SyntaxError => "syntax_error",
            Status::NoData => "no_data",
        }
    }
}

/// A part of a file the type checker did not check, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unchecked {
    /// `syntax_error`, `annotation_syntax_error`, `unexpected_error` (a node whose check
    /// raised, or a file whose check raised), `encoding_error`, or `signature_error` (the
    /// target's signatures did not load).
    pub reason: &'static str,
    /// The range left unchecked; `None` for the whole file.
    pub range: Option<(Position, Position)>,
    /// The diagnostic's header line, where one says why.
    pub message: Option<String>,
}

/// `StatsCalculator#calc_stats` of a typed file: its calls by the class of their
/// `MethodCall`. `Special` is a `Typed`; `NoMethodError` and `Error` are both errors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallStats {
    pub typed: usize,
    pub untyped: usize,
    pub error: usize,
}

/// A node along a receiver chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainLink {
    pub node: String,
    pub bytes: Range,
    pub range: (Position, Position),
    pub ty: Option<String>,
}

/// One `send` or `csend` of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSite {
    /// The node `call_of` is asked about: the block when the send has one, else the send.
    pub node: String,
    pub method_name: String,
    /// The send's range: for a call with a block, without the block.
    pub bytes: Range,
    pub range: (Position, Position),
    /// `typed`, `untyped`, `no_method`, or `error`; `None` where the typing holds no call.
    pub kind: Option<&'static str>,
    pub receiver_type: Option<String>,
    pub return_type: Option<String>,
    /// The receiver's node type and `type_of`; `None` for a call without a receiver.
    pub receiver: Option<(String, Option<String>)>,
    /// When the receiver's type is `untyped`: the receiver, its receiver, and so on to the
    /// first node that is no call or has no receiver.
    pub receiver_chain: Vec<ChainLink>,
}

/// What the type checker hands over of a file's typing, with byte ranges.
#[derive(Debug, Default)]
pub struct TypingFacts {
    pub stats: CallStats,
    /// Each `UnexpectedError` of the typing: its range and header.
    pub unexpected: Vec<(Option<Range>, String)>,
    pub calls: Option<Vec<CallSite>>,
}

/// Everything the document says of a Ruby file beyond its diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RubyFacts {
    pub status: Status,
    pub unchecked: Vec<Unchecked>,
    /// `None` without a typing: `steep stats` prints such a file as an error row.
    pub stats: Option<CallStats>,
    pub calls: Option<Vec<CallSite>>,
}

impl RubyFacts {
    /// A file whose target's signatures did not load: Steep's `typecheck_source` returns
    /// before checking it, and the file stays `no_data`.
    pub fn signature_error() -> RubyFacts {
        RubyFacts {
            status: Status::NoData,
            unchecked: vec![Unchecked {
                reason: "signature_error",
                range: None,
                message: None,
            }],
            stats: None,
            calls: None,
        }
    }
}

const ZERO: Position = Position {
    line: 0,
    character: 0,
};

thread_local! {
    static TYPING: RefCell<Option<TypingFacts>> = const { RefCell::new(None) };
    static FILE: RefCell<Option<RubyFacts>> = const { RefCell::new(None) };
}

/// Called by the type checker with what it found of the file it just checked.
pub fn hand_over_typing(facts: TypingFacts) {
    TYPING.with(|t| *t.borrow_mut() = Some(facts));
}

/// The facts of the file this thread checked last, once.
pub fn take_file() -> Option<RubyFacts> {
    FILE.with(|f| f.borrow_mut().take())
}

/// The key a node is told apart by where scarp's tree differs from Steep's: its type, its
/// range, and for a call its method name.
type NodeKey = (&'static str, Option<Range>, String);

fn node_key(node: &Node) -> NodeKey {
    let name = match node.children.get(1) {
        Some(Value::Sym(s)) if matches!(node.ty, "send" | "csend") => s.clone(),
        _ => String::new(),
    };
    (node.ty, node.expression(), name)
}

/// The calls and types of a typing, reachable from the nodes of the parsed tree.
///
/// Steep types some nodes of the tree through a node it builds around them
/// (`node.updated(...)`, as `x[k] ||= v` becomes `x[k] || x[k]=(v)` and a `when` clause becomes
/// a call of `===`), and the built node shares the original children, so the typing holds the
/// original nodes. scarp builds copies of those children, and the typing holds the copies
/// instead. A copy has the type and range of its original, so a node the typing does not hold
/// is looked up by that key, and a call recorded on two copies of one node counts once, as it
/// does in Steep.
struct Lookup<'t, 'a> {
    typing: &'t Typing<'a>,
    calls: std::collections::HashMap<NodeKey, crate::type_inference::method_call::MethodCall<'a>>,
    types: std::collections::HashMap<NodeKey, String>,
}

impl<'t, 'a> Lookup<'t, 'a> {
    fn new(typing: &'t Typing<'a>, with_types: bool) -> Self {
        let mut calls = std::collections::HashMap::new();
        // The last recorded wins, as the shared node in Steep keeps its last call and type.
        typing.each_own_call(&mut |call| {
            calls.insert(node_key(call.node), call.clone());
        });
        let mut types = std::collections::HashMap::new();
        if with_types {
            for (node, ty) in typing.each_typing() {
                types.insert(node_key(node), ty.ty().to_string());
            }
        }
        Lookup {
            typing,
            calls,
            types,
        }
    }

    fn call_of(&self, node: &Node) -> Option<crate::type_inference::method_call::MethodCall<'a>> {
        self.typing
            .call_of(node)
            .ok()
            .or_else(|| self.calls.get(&node_key(node)).cloned())
    }

    fn type_of(&self, node: &Node) -> Option<String> {
        match self.typing.type_of(node) {
            Ok(t) => Some(t.to_string()),
            Err(_) => self.types.get(&node_key(node)).cloned(),
        }
    }
}

/// What a typing says of its file: the call counts, the unexpected errors, and with
/// `with_calls` every call.
pub fn typing_facts<'a>(
    root: Option<&'a Node>,
    typing: &Typing<'a>,
    with_calls: bool,
) -> TypingFacts {
    let lookup = Lookup::new(typing, with_calls);
    let mut stats = CallStats::default();
    for call in lookup.calls.values() {
        match call.kind {
            CallKind::Typed { .. } | CallKind::Special { .. } => stats.typed += 1,
            CallKind::Untyped => stats.untyped += 1,
            CallKind::NoMethod { .. } | CallKind::Error { .. } => stats.error += 1,
        }
    }
    let unexpected = typing
        .errors()
        .iter()
        .filter(|d| matches!(d.kind, Kind::UnexpectedError { .. }))
        .map(|d| (d.location, d.header_line()))
        .collect();
    let calls = with_calls.then(|| root.map(|r| call_sites_of(r, &lookup)).unwrap_or_default());
    TypingFacts {
        stats,
        unexpected,
        calls,
    }
}

fn kind_name(kind: &CallKind) -> &'static str {
    match kind {
        CallKind::Typed { .. } | CallKind::Special { .. } => "typed",
        CallKind::Untyped => "untyped",
        CallKind::NoMethod { .. } => "no_method",
        CallKind::Error { .. } => "error",
    }
}

/// The send of a receiver node: itself, or the send a block is on.
fn receiver_send(node: &Node) -> Option<&Node> {
    match node.ty {
        "send" | "csend" => Some(node),
        "block" | "numblock" | "itblock" => node
            .child_node(0)
            .filter(|s| s.ty == "send" || s.ty == "csend"),
        _ => None,
    }
}

/// Every `send` and `csend` of the tree in pre-order, the order a reader meets them.
fn call_sites_of(root: &Node, lookup: &Lookup<'_, '_>) -> Vec<CallSite> {
    let type_of = |n: &Node| lookup.type_of(n);
    let link = |n: &Node| ChainLink {
        node: n.ty.to_string(),
        bytes: n.expression().unwrap_or(Range::new(0, 0)),
        range: (ZERO, ZERO),
        ty: type_of(n),
    };
    let mut out = Vec::new();
    // Each node with whether it is the send of the block above it.
    let mut stack: Vec<(&Node, Option<&Node>)> = vec![(root, None)];
    while let Some((node, block)) = stack.pop() {
        if matches!(node.ty, "send" | "csend") {
            let key = block.unwrap_or(node);
            let call = lookup.call_of(key);
            let receiver = node.child_node(0);
            let receiver_ty = receiver.and_then(type_of);
            let mut chain = Vec::new();
            if receiver_ty.as_deref() == Some("untyped") {
                let mut next = receiver;
                while let Some(n) = next {
                    chain.push(link(n));
                    next = receiver_send(n).and_then(|s| s.child_node(0));
                }
            }
            let name = match node.children.get(1) {
                Some(Value::Sym(s)) => s.clone(),
                _ => String::new(),
            };
            out.push(CallSite {
                node: key.ty.to_string(),
                method_name: name,
                bytes: node.expression().unwrap_or(Range::new(0, 0)),
                range: (ZERO, ZERO),
                kind: call.as_ref().map(|c| kind_name(&c.kind)),
                receiver_type: call.as_ref().map(|c| c.receiver_type.to_string()),
                return_type: call.as_ref().map(|c| c.return_type.to_string()),
                receiver: receiver.map(|r| (r.ty.to_string(), receiver_ty.clone())),
                receiver_chain: chain,
            });
        }
        let is_block = matches!(node.ty, "block" | "numblock" | "itblock");
        for (i, c) in node.children.iter().enumerate().rev() {
            if let Value::Node(c) = c {
                stack.push((c, (is_block && i == 0).then_some(node)));
            }
        }
    }
    out
}

/// Called by `check_file` with the status of the file it checked: joins it with what the type
/// checker handed over, with every range in lines and characters, and keeps the result for
/// `take_file`. `rbs_located` says whether a diagnostic's range counts as an `RBS::Location`.
pub fn finish_file(
    file: &SourceFile,
    code: &[u8],
    text: &SourceText,
    rbs_located: fn(&Kind) -> bool,
) {
    let typing = TYPING.with(|t| t.borrow_mut().take());
    let span = |r: Range| text.lsp_range(r, false);
    let facts = match file {
        SourceFile::SyntaxError(d) => RubyFacts {
            status: Status::SyntaxError,
            unchecked: vec![unchecked_of(d, text, rbs_located)],
            stats: None,
            calls: None,
        },
        SourceFile::NoData => RubyFacts {
            status: Status::NoData,
            unchecked: vec![Unchecked {
                // `type_check_file` rescues `EncodingError` and `RuntimeError` alike.
                reason: if std::str::from_utf8(code).is_err() {
                    "encoding_error"
                } else {
                    "unexpected_error"
                },
                range: None,
                message: None,
            }],
            stats: None,
            calls: None,
        },
        SourceFile::Typing { .. } => {
            let typing = typing.unwrap_or_default();
            let calls = typing.calls.map(|mut calls| {
                for c in &mut calls {
                    c.range = span(c.bytes);
                    for l in &mut c.receiver_chain {
                        l.range = span(l.bytes);
                    }
                }
                calls
            });
            RubyFacts {
                status: Status::Typed,
                unchecked: typing
                    .unexpected
                    .into_iter()
                    .map(|(range, message)| Unchecked {
                        reason: "unexpected_error",
                        range: range.map(span),
                        message: Some(message),
                    })
                    .collect(),
                stats: Some(typing.stats),
                calls,
            }
        }
    };
    FILE.with(|f| *f.borrow_mut() = Some(facts));
}

fn unchecked_of(
    d: &RubyDiagnostic,
    text: &SourceText,
    rbs_located: fn(&Kind) -> bool,
) -> Unchecked {
    Unchecked {
        reason: match d.kind {
            Kind::AnnotationSyntaxError { .. } => "annotation_syntax_error",
            _ => "syntax_error",
        },
        range: d.location.map(|l| text.lsp_range(l, rbs_located(&d.kind))),
        message: Some(d.header_line()),
    }
}

fn position(out: &mut String, (start, end): (Position, Position)) {
    out.push_str(&format!(
        "\"start\":{{\"line\":{},\"column\":{}}},\"end\":{{\"line\":{},\"column\":{}}}",
        start.line + 1,
        start.character,
        end.line + 1,
        end.character
    ));
}

/// The fields a Ruby file has before its diagnostics: `"status"`, `"unchecked"`, and
/// `"stats"`, each preceded by a comma.
pub fn write_head(out: &mut String, facts: &RubyFacts) {
    use crate::json_output::{optional, string};
    out.push_str(",\"status\":");
    string(out, facts.status.name());
    out.push_str(",\"unchecked\":[");
    for (i, u) in facts.unchecked.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"reason\":");
        string(out, u.reason);
        match u.range {
            Some(r) => {
                out.push(',');
                position(out, r);
            }
            None => out.push_str(",\"start\":null,\"end\":null"),
        }
        out.push_str(",\"message\":");
        optional(out, &u.message);
        out.push('}');
    }
    out.push(']');
    out.push_str(",\"stats\":");
    match facts.stats {
        Some(s) => out.push_str(&format!(
            "{{\"typed_calls\":{},\"untyped_calls\":{},\"error_calls\":{}}}",
            s.typed, s.untyped, s.error
        )),
        None => out.push_str("null"),
    }
}

/// `,"calls":[...]`, one call to a line, when the facts hold calls.
pub fn write_calls(out: &mut String, facts: &RubyFacts) {
    use crate::json_output::{optional, string};
    let Some(calls) = &facts.calls else { return };
    out.push_str("\n,\"calls\":[");
    for (i, c) in calls.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("\n  {\"method_name\":");
        string(out, &c.method_name);
        out.push_str(",\"node\":");
        string(out, &c.node);
        out.push(',');
        position(out, c.range);
        out.push_str(",\"kind\":");
        optional(out, &c.kind.map(str::to_string));
        out.push_str(",\"receiver_type\":");
        optional(out, &c.receiver_type);
        out.push_str(",\"return_type\":");
        optional(out, &c.return_type);
        out.push_str(",\"receiver\":");
        match &c.receiver {
            Some((node, ty)) => {
                out.push_str("{\"node\":");
                string(out, node);
                out.push_str(",\"type\":");
                optional(out, ty);
                out.push('}');
            }
            None => out.push_str("null"),
        }
        if !c.receiver_chain.is_empty() {
            out.push_str(",\"receiver_chain\":[");
            for (j, l) in c.receiver_chain.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                out.push_str("{\"node\":");
                string(out, &l.node);
                out.push(',');
                position(out, l.range);
                out.push_str(",\"type\":");
                optional(out, &l.ty);
                out.push('}');
            }
            out.push(']');
        }
        out.push('}');
    }
    out.push(']');
}
