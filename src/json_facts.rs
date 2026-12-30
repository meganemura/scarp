//! What `scarp check --format=json` says of a Ruby file beyond its diagnostics: whether Steep's
//! `TypeCheckService` kept a typing for it (`SourceFile` `with_typing`, `with_syntax_error`, or
//! `no_data`), the code it left unchecked, the count of each kind of call `steep stats` counts,
//! and with `--calls` every call with the types around it. The format is `docs/json-output.md`.
//!
//! The boundary: it reads a finished typing and a file's status and keeps what they say until
//! `check` collects it. The type checker (`construction::checker`) hands over the typing's part
//! and `services::type_check::check_file` the status, each on the worker thread that checks the
//! file, so neither signature carries it; `check` takes the result after each file.

use crate::hashed::{HashMap, HashSet};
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

/// What a call of `--calls` is to the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    /// A `send` or `csend` of the tree, or the block on one.
    Send,
    /// Another node of the tree the typing records a call on: a `super`, or a block on one.
    Tree,
    /// A node Steep builds around the tree's nodes: the `===` of a `when` clause, the sends of
    /// an operator assignment.
    Built,
}

/// The root of a receiver chain: where along it the type was lost, and the context there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainRoot {
    /// The link of `receiver_chain` that is the root.
    pub index: usize,
    /// The root's start, the cursor its context is asked at.
    pub cursor: usize,
    /// The instance variable's name, for an `ivar` root.
    pub ivar: Option<String>,
    /// Filled by `TypingFacts::answer`.
    pub context: Option<crate::json_output::RootContext>,
}

/// One call of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSite {
    pub site: Site,
    /// The node `call_of` is asked about: the block when the send has one, else the send; for
    /// a call that is no send of the tree, the node the typing records it on.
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
    pub root: Option<ChainRoot>,
    /// The arguments of a send of the tree; `None` for the other calls.
    pub arguments: Option<crate::json_output::Arguments>,
    /// For a typed call, `MethodName#to_s` of each method decl, each once.
    pub method_decls: Option<Vec<String>>,
    /// For a send without a receiver: its start, the cursor its self type is asked at.
    pub self_cursor: Option<usize>,
    /// Filled by `TypingFacts::answer`.
    pub self_type: Option<String>,
}

/// What the type checker hands over of a file's typing, with byte ranges.
#[derive(Debug, Default)]
pub struct TypingFacts {
    pub stats: CallStats,
    /// Each `UnexpectedError` of the typing: its range and header.
    pub unexpected: Vec<(Option<Range>, String)>,
    pub calls: Option<Vec<CallSite>>,
    pub(crate) observations: Vec<crate::json_results::Observation>,
    /// With `--values` or `scarp coverage`: each place that gives a value.
    pub values: Option<Vec<crate::json_values::Place>>,
}

impl TypingFacts {
    /// The byte offsets whose context the calls still wait for.
    pub fn cursors(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for c in self.calls.iter().flatten() {
            out.extend(c.self_cursor);
            out.extend(c.root.as_ref().map(|r| r.cursor));
        }
        out
    }

    /// Fills the self types and chain roots from `context_at`, the context of a type check
    /// with a cursor at each offset `cursors` gave. `env` names the signature files.
    pub fn answer<'a>(
        &mut self,
        context_at: &dyn Fn(
            usize,
        )
            -> Option<std::rc::Rc<crate::type_inference::context::Context<'a>>>,
        env: &crate::rbs::env::Environment,
    ) {
        for c in self.calls.iter_mut().flatten() {
            if let Some(at) = c.self_cursor {
                c.self_type = context_at(at).map(|ctx| ctx.self_type.to_string());
            }
            if let Some(root) = &mut c.root {
                root.context = context_at(root.cursor).map(|ctx| {
                    crate::json_output::RootContext::of(&ctx, env, root.ivar.as_deref())
                });
            }
        }
    }
}

/// Everything the document says of a Ruby file beyond its diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RubyFacts {
    pub status: Status,
    pub unchecked: Vec<Unchecked>,
    /// `None` without a typing: `steep stats` prints such a file as an error row.
    pub stats: Option<CallStats>,
    pub calls: Option<Vec<CallSite>>,
    pub(crate) observations: Vec<crate::json_results::Observation>,
    /// With `--values` or `scarp coverage`: each place that gives a value.
    pub values: Option<Vec<crate::json_values::Place>>,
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
            observations: Vec::new(),
            values: None,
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

fn address(node: &Node) -> usize {
    node as *const Node as usize
}

/// The node a call record stands for, as Steep keys it: a node of the tree, or a node the
/// type checker built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Canon {
    Tree(usize),
    Built(usize),
}

/// The calls and types of a typing, reachable from the nodes of the parsed tree.
///
/// Steep types some nodes of the tree through a node it builds around them
/// (`node.updated(...)`, as `x[k] ||= v` becomes `x[k] || x[k]=(v)` and a `when` clause becomes
/// a call of `===`), and the built node shares the original children, so the typing holds the
/// original nodes. scarp builds copies of those children, and the typing holds the copies
/// instead. A copy is equal to its original, range included, so a node the typing holds that
/// is no node of the tree stands for the tree node it equals, and a call recorded on two copies
/// of one node counts once, as it does in Steep. A node that equals no tree node is one Steep
/// builds too: its own call. Matching by equality rather than by type, range, and name keeps
/// `x += a + b` two calls, where the built `x + (a + b)` has the range and name of `a + b`.
struct Lookup<'t, 'a> {
    typing: &'t Typing<'a>,
    /// Each call by the node it stands for, in the order first recorded; the last recorded
    /// wins, as the shared node in Steep keeps its last call.
    calls: Vec<(Canon, crate::type_inference::method_call::MethodCall<'a>)>,
    call_index: HashMap<Canon, usize>,
    types: HashMap<NodeKey, String>,
}

impl<'t, 'a> Lookup<'t, 'a> {
    fn new(root: Option<&Node>, typing: &'t Typing<'a>, with_types: bool) -> Self {
        let mut recorded: Vec<crate::type_inference::method_call::MethodCall<'a>> = Vec::new();
        typing.each_own_call(&mut |call| recorded.push(call.clone()));
        // One walk of the tree finds which recorded nodes are its own, and the tree nodes a
        // recorded node could be a copy of: those with its type and range. The keys are cheap
        // to hash, and the tree is walked once whatever the number of calls.
        let addresses: HashSet<usize> = recorded.iter().map(|c| address(c.node)).collect();
        let shapes: HashSet<(&str, Option<Range>)> = recorded
            .iter()
            .map(|c| (c.node.ty, c.node.expression()))
            .collect();
        let mut tree: HashSet<usize> = HashSet::default();
        let mut by_shape: HashMap<(&str, Option<Range>), Vec<&Node>> = HashMap::default();
        let mut stack: Vec<&Node> = root.into_iter().collect();
        while let Some(n) = stack.pop() {
            if addresses.contains(&address(n)) {
                tree.insert(address(n));
            }
            let shape = (n.ty, n.expression());
            if shapes.contains(&shape) {
                by_shape.entry(shape).or_default().push(n);
            }
            stack.extend(n.children.iter().filter_map(Value::node));
        }
        let canon = |node: &Node| -> Canon {
            if tree.contains(&address(node)) {
                return Canon::Tree(address(node));
            }
            by_shape
                .get(&(node.ty, node.expression()))
                .and_then(|same| same.iter().find(|t| **t == node))
                .map(|t| Canon::Tree(address(t)))
                .unwrap_or(Canon::Built(address(node)))
        };
        let mut calls = Vec::new();
        let mut call_index = HashMap::default();
        for call in recorded {
            let key = canon(call.node);
            match call_index.get(&key) {
                Some(&i) => calls[i] = (key, call),
                None => {
                    call_index.insert(key, calls.len());
                    calls.push((key, call));
                }
            }
        }
        let mut types = HashMap::default();
        if with_types {
            for (node, ty) in typing.each_typing() {
                types.insert(node_key(node), ty.ty().to_string());
            }
        }
        Lookup {
            typing,
            calls,
            call_index,
            types,
        }
    }

    /// The call of a node of the tree.
    fn call_of(&self, node: &Node) -> Option<&crate::type_inference::method_call::MethodCall<'a>> {
        let i = *self.call_index.get(&Canon::Tree(address(node)))?;
        Some(&self.calls[i].1)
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
    let lookup = Lookup::new(root, typing, with_calls);
    let mut stats = CallStats::default();
    for (_, call) in &lookup.calls {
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
        observations: typing.observations().clone(),
        stats,
        unexpected,
        calls,
        values: crate::json_values::enabled().then(|| crate::json_values::places(root, typing)),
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

/// `method_decls.map { _1.method_name.to_s }` of a typed call or of one that no overload takes,
/// each name once.
fn method_decl_names(kind: &CallKind) -> Option<Vec<String>> {
    match kind {
        CallKind::Typed { method_decls, .. }
        | CallKind::Special { method_decls, .. }
        | CallKind::Error { method_decls, .. } => {
            let mut names: Vec<String> = Vec::new();
            for d in method_decls {
                let name = d.method_name.to_string();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            Some(names)
        }
        _ => None,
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

/// Every `send` and `csend` of the tree in pre-order, the order a reader meets them, then
/// every other call the typing records, by start.
fn call_sites_of(root: &Node, lookup: &Lookup<'_, '_>) -> Vec<CallSite> {
    let type_of = |n: &Node| lookup.type_of(n);
    let link = |n: &Node| ChainLink {
        node: n.ty.to_string(),
        bytes: n.expression().unwrap_or(Range::new(0, 0)),
        range: (ZERO, ZERO),
        ty: type_of(n),
    };
    let mut out = Vec::new();
    let mut asked: HashSet<usize> = HashSet::default();
    // Each node with whether it is the send of the block above it.
    let mut stack: Vec<(&Node, Option<&Node>)> = vec![(root, None)];
    while let Some((node, block)) = stack.pop() {
        if matches!(node.ty, "send" | "csend") {
            let key = block.unwrap_or(node);
            asked.insert(address(key));
            let call = lookup.call_of(key);
            let receiver = node.child_node(0);
            let receiver_ty = receiver.and_then(type_of);
            let mut chain: Vec<(ChainLink, &Node)> = Vec::new();
            if receiver_ty.as_deref() == Some("untyped") {
                let mut next = receiver;
                while let Some(n) = next {
                    chain.push((link(n), n));
                    next = receiver_send(n).and_then(|s| s.child_node(0));
                }
            }
            // The root: the last node of the leading run of `untyped` nodes.
            let root = (!chain.is_empty()).then(|| {
                let index = chain
                    .iter()
                    .position(|(l, _)| l.ty.as_deref() != Some("untyped"))
                    .map_or(chain.len() - 1, |i| i - 1);
                let n = chain[index].1;
                ChainRoot {
                    index,
                    cursor: n.expression().map_or(0, |r| r.start),
                    ivar: match (n.ty, n.children.first()) {
                        ("ivar", Some(Value::Sym(name))) => Some(name.clone()),
                        _ => None,
                    },
                    context: None,
                }
            });
            let name = match node.children.get(1) {
                Some(Value::Sym(s)) => s.clone(),
                _ => String::new(),
            };
            out.push(CallSite {
                site: Site::Send,
                node: key.ty.to_string(),
                method_name: name,
                bytes: node.expression().unwrap_or(Range::new(0, 0)),
                range: (ZERO, ZERO),
                kind: call.map(|c| kind_name(&c.kind)),
                receiver_type: call.map(|c| c.receiver_type.to_string()),
                return_type: call.map(|c| c.return_type.to_string()),
                receiver: receiver.map(|r| (r.ty.to_string(), receiver_ty.clone())),
                receiver_chain: chain.into_iter().map(|(l, _)| l).collect(),
                root,
                arguments: Some(crate::json_output::Arguments::of(
                    node.children.iter().skip(2).filter_map(Value::node),
                    &type_of,
                )),
                method_decls: call.and_then(|c| method_decl_names(&c.kind)),
                self_cursor: receiver
                    .is_none()
                    .then(|| node.expression().map(|r| r.start))
                    .flatten(),
                self_type: None,
            });
        }
        let is_block = matches!(node.ty, "block" | "numblock" | "itblock");
        for (i, c) in node.children.iter().enumerate().rev() {
            if let Value::Node(c) = c {
                stack.push((c, (is_block && i == 0).then_some(node)));
            }
        }
    }
    let mut others: Vec<CallSite> = lookup
        .calls
        .iter()
        .filter(|(canon, _)| !matches!(canon, Canon::Tree(a) if asked.contains(a)))
        .map(|(canon, call)| CallSite {
            site: if matches!(canon, Canon::Tree(_)) {
                Site::Tree
            } else {
                Site::Built
            },
            node: call.node.ty.to_string(),
            method_name: call.method_name.clone(),
            bytes: call.node.expression().unwrap_or(Range::new(0, 0)),
            range: (ZERO, ZERO),
            kind: Some(kind_name(&call.kind)),
            receiver_type: Some(call.receiver_type.to_string()),
            return_type: Some(call.return_type.to_string()),
            receiver: None,
            receiver_chain: Vec::new(),
            root: None,
            arguments: None,
            method_decls: method_decl_names(&call.kind),
            self_cursor: None,
            self_type: None,
        })
        .collect();
    others.sort_by_key(|c| c.bytes.start);
    out.extend(others);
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
            observations: Vec::new(),
            values: None,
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
            observations: Vec::new(),
            values: None,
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
                values: typing.values.map(|mut values| {
                    for v in &mut values {
                        v.range = span(v.bytes);
                    }
                    values
                }),
                calls,
                observations: typing
                    .observations
                    .into_iter()
                    .map(|mut o| {
                        o.position = Some(span(o.range).0);
                        o
                    })
                    .collect(),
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

pub fn position(out: &mut String, (start, end): (Position, Position)) {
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
    crate::json_results::append(out, &facts.observations);
    use crate::json_output::{optional, string};
    if let Some(values) = &facts.values {
        crate::json_values::write(out, values);
    }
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
        if c.site == Site::Send {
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
        }
        if c.site == Site::Built {
            out.push_str(",\"built\":true");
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
                if let Some(root) = c.root.as_ref().filter(|r| r.index == j) {
                    out.push(',');
                    crate::json_output::root_context(out, root.context.as_ref());
                }
                out.push('}');
            }
            out.push(']');
        }
        if let Some(a) = &c.arguments {
            out.push(',');
            crate::json_output::write_arguments(out, a);
        }
        if let Some(names) = &c.method_decls {
            out.push_str(",\"method_decls\":[");
            for (j, n) in names.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                string(out, n);
            }
            out.push(']');
        }
        if c.self_cursor.is_some()
            && let Some(s) = &c.self_type
        {
            out.push_str(",\"self_type\":");
            string(out, s);
        }
        out.push('}');
    }
    out.push(']');
}
