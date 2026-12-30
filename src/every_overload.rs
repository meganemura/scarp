//! Refusals that stand only on the overload the checker took, for a tool that reports what is
//! wrong whichever overload runs.
//!
//! Steep types a call with an untyped argument by the first overload that takes it, and Scarp
//! does the same. `Order.find(ids)` is then one `Order`, and `[order] - Order.find(ids)` is
//! refused though it is right where `ids` is a list. With `FLAG`, Scarp types the code around a
//! refused place again with each other overload that such a call may take, and leaves the refusal
//! out where one of them has nothing against the place. A call that every overload refuses stays:
//! neither an `Order` nor a list of them answers `nmae`.
//!
//! The same call in a def takes the same overload each time, since the value it is given is the
//! same, so no choice makes `pair(found, found)` right for a parameter that takes one `Order` and
//! one that takes a list. The second typing is the checker's own, which carries a choice to
//! wherever the value goes: a local, a branch, a block.
//!
//! Two more things decide which overload runs and are known only when the code does. An argument
//! of a union type is one of its members, and Ruby takes the overload for that one, so a call is
//! right where some overload takes each member (`SPLIT_FLAG` types such a call that way in the
//! first typing too). A list handed on by a splat has a length that no type tells.
//!
//! The flags are not among the fixes (`crate::fixes`): Steep reports these refusals, so a tool
//! asks for them. The boundary: this module decides which refusals stay. The typing asks it which
//! overload to take (`forced`) and tells it what it took (`took`, `wanted`).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::diagnostic::ruby::{Kind, RubyDiagnostic};
use crate::ruby::ast::{Node, Range, Value};
use crate::types::Ty;
use crate::types::shape::Entry;

/// The flag of `scarp check` that leaves such refusals out.
pub const FLAG: &str = "--every-overload";

/// The flag of `scarp check` that types a call by each member of a union argument.
pub const SPLIT_FLAG: &str = "--split-arguments";

/// The type of a node that stands for one element of a list handed on by a splat.
pub(crate) const ELEMENT: &str = "element";

static ENABLED: AtomicBool = AtomicBool::new(false);
static SPLIT: AtomicBool = AtomicBool::new(false);

/// Turns both on or off for one run.
pub(crate) fn enable(on: bool, split: bool) {
    ENABLED.store(on, Ordering::Relaxed);
    SPLIT.store(split, Ordering::Relaxed);
}

pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// The most ways to combine the members of the arguments of one call. A call with more stays
/// refused.
pub(crate) const MOST_PARTS: usize = 32;

/// The most typings for one refused place. A place that needs more stays refused.
const MOST_READINGS: usize = 48;

/// The overloads that a typing takes in place of the first that fits: by the text of the call
/// and the class whose method it is, how many of the first ones are passed over.
type Choice = BTreeMap<Vec<u8>, usize>;

/// A call whose overload an untyped argument chose.
#[derive(Clone)]
struct Chosen {
    range: Range,
    key: Vec<u8>,
    /// Which overload it took, counted from 0.
    taken: usize,
}

/// One typing of a part of a file under a choice.
#[derive(Default)]
struct Reading {
    /// The part that is typed. A def outside it is passed over.
    scope: Option<Range>,
    choice: Choice,
    versions: Rc<HashMap<Range, Vec<usize>>>,
    /// No overload behind the ones that the choice passes over fits at a call.
    exhausted: bool,
    chosen: Vec<Chosen>,
    /// The type that the overload taken asks of each untyped argument, by its range.
    wanted: HashMap<Range, Ty>,
    /// Where a refusal says that a value may be nil, and is right for each other value.
    nil_alone: HashSet<Range>,
    parted: Vec<Parted>,
}

/// A call typed by the members of a union argument, whose results differ.
#[derive(Clone)]
struct Parted {
    range: Range,
    key: Vec<u8>,
    /// Whether the choice says which result it gives. Without that, the result may be used in any
    /// way.
    settled: bool,
}

thread_local! {
    static READING: RefCell<Option<Reading>> = const { RefCell::new(None) };
    static ASSUMED: RefCell<HashMap<usize, Ty>> = RefCell::new(HashMap::new());
}

fn reading<T>(f: impl FnOnce(&mut Reading) -> T) -> Option<T> {
    READING.with(|r| r.borrow_mut().as_mut().map(f))
}

/// Whether the arguments of a refused call are typed by their members.
pub(crate) fn splits() -> bool {
    SPLIT.load(Ordering::Relaxed) || in_reading()
}

/// Whether this typing only asks whether a refusal stays, so no type is read from it.
pub(crate) fn in_reading() -> bool {
    READING.with(|r| r.borrow().is_some())
}

/// Whether a def is outside the part that is typed again.
pub(crate) fn passes_over(node: &Node) -> bool {
    enabled()
        && reading(|r| {
            let (Some(scope), Some(own)) = (r.scope, node.loc.expression) else {
                return false;
            };
            own.end <= scope.start || scope.end <= own.start
        })
        .unwrap_or(false)
}

/// The call without its block, whose text names it.
fn call_range(node: &Node) -> Option<Range> {
    match node.ty {
        "block" | "numblock" | "itblock" => node.child_node(0)?.loc.expression,
        _ => node.loc.expression,
    }
}

/// What names a call in a choice. A block that several overloads try is typed with several types
/// of its parameters, so one text may call the methods of two classes.
fn key(
    range: Range,
    method: &Entry,
    source: &[u8],
    versions: &HashMap<Range, Vec<usize>>,
) -> Vec<u8> {
    let mut key = source[range.start..range.end].to_vec();
    for n in versions.get(&range).into_iter().flatten() {
        key.push(0);
        key.extend(n.to_string().bytes());
    }
    if let Some(def) = method
        .overloads
        .as_ref()
        .and_then(|os| os.last())
        .and_then(|o| o.method_defs.first())
    {
        key.push(0);
        key.extend(def.defined_in.to_string().bytes());
    }
    key
}

/// How many of the first overloads are passed over at this call.
pub(crate) fn forced(node: &Node, method: &Entry, source: &[u8]) -> usize {
    if !enabled() {
        return 0;
    }
    reading(|r| {
        let range = call_range(node)?;
        r.choice
            .get(&key(range, method, source, &r.versions))
            .copied()
    })
    .flatten()
    .unwrap_or(0)
}

/// No overload is left for the choice at a call.
pub(crate) fn exhausted() {
    reading(|r| r.exhausted = true);
}

/// A call whose overload an untyped argument chose among several.
pub(crate) fn took(node: &Node, method: &Entry, source: &[u8], taken: usize) {
    reading(|r| {
        if let Some(range) = call_range(node) {
            r.chosen.push(Chosen {
                range,
                key: key(range, method, source, &r.versions),
                taken,
            });
        }
    });
}

/// The type a parameter asks of an untyped argument.
pub(crate) fn wanted(node: &Node, ty: &Ty) {
    if enabled()
        && let Some(range) = node.loc.expression
    {
        reading(|r| r.wanted.insert(range, ty.clone()));
    }
}

/// Which of the results of the members of a union argument a call gives, or none for a result
/// that this typing says nothing about.
pub(crate) fn member(node: &Node, method: &Entry, source: &[u8], results: usize) -> Option<usize> {
    reading(|r| {
        let mut key = key(call_range(node)?, method, source, &r.versions);
        key.push(1);
        let taken = r.choice.get(&key).map(|n| n - 1);
        r.exhausted |= taken.is_some_and(|n| n >= results);
        r.parted.push(Parted {
            range: node.loc.expression?,
            key,
            settled: taken.is_some(),
        });
        taken.filter(|n| *n < results)
    })
    .flatten()
}

/// The place of a refusal that says that a value may be nil, and is right for each other value.
pub(crate) fn nil_alone(place: Option<Range>) {
    if let Some(range) = place {
        reading(|r| r.nil_alone.insert(range));
    }
}

/// The type that a node is taken to have while a call is typed by the members of its arguments.
pub(crate) fn assumed(node: &Node) -> Option<Ty> {
    if !enabled() && !SPLIT.load(Ordering::Relaxed) {
        return None;
    }
    ASSUMED.with(|a| a.borrow().get(&(node as *const Node as usize)).cloned())
}

/// Runs `f` while each node has the type given.
pub(crate) fn assuming<T>(types: &[(&Node, Ty)], f: impl FnOnce() -> T) -> T {
    let key = |n: &Node| n as *const Node as usize;
    ASSUMED.with(|a| {
        let mut a = a.borrow_mut();
        for (n, ty) in types {
            a.insert(key(n), ty.clone());
        }
    });
    // A panic ends the check of a call, not of the file, so the types go in any case.
    struct Drop_(Vec<usize>);
    impl Drop for Drop_ {
        fn drop(&mut self) {
            ASSUMED.with(|a| {
                let mut a = a.borrow_mut();
                for k in &self.0 {
                    a.remove(k);
                }
            });
        }
    }
    let _guard = Drop_(types.iter().map(|(n, _)| key(n)).collect());
    f()
}

/// A diagnostic that names a value the callee does not take, or a method the receiver does not
/// answer.
fn by_choice(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::NoMethod { .. }
            | Kind::ArgumentTypeMismatch { .. }
            | Kind::UnresolvedOverloading { .. }
            | Kind::BlockTypeMismatch { .. }
            | Kind::BlockBodyTypeMismatch { .. }
            | Kind::UnexpectedPositionalArgument
    )
}

/// A diagnostic that says a call is wrong, so a choice that brings it makes nothing right.
fn against(kind: &Kind) -> bool {
    by_choice(kind)
        || matches!(
            kind,
            Kind::InsufficientPositionalArguments
                | Kind::UnexpectedKeywordArgument
                | Kind::InsufficientKeywordArguments { .. }
                | Kind::UnexpectedBlockGiven { .. }
                | Kind::RequiredBlockMissing { .. }
                | Kind::IncompatibleAssignment { .. }
        )
}

type Place = (Range, String);

fn place(d: &RubyDiagnostic) -> Option<Place> {
    Some((d.location?, d.diagnostic_code()))
}

/// Where the call that a diagnostic refuses lies in the path to its place.
fn refused_at(path: &[&Node], kind: &Kind) -> usize {
    let of_argument = matches!(
        kind,
        Kind::ArgumentTypeMismatch { .. }
            | Kind::UnexpectedPositionalArgument
            | Kind::UnexpectedKeywordArgument
            | Kind::BlockTypeMismatch { .. }
    );
    path.iter()
        .enumerate()
        .rev()
        .skip(usize::from(of_argument))
        .find(|(_, n)| {
            matches!(
                n.ty,
                "send" | "csend" | "super" | "block" | "numblock" | "itblock" | "op_asgn"
            )
        })
        .map_or(path.len() - 1, |(i, _)| i)
}

/// The call that a diagnostic refuses, without its block. Another overload may refuse the same
/// call in other words and at another of its parts.
fn refused_call(root: &Node, error: &RubyDiagnostic) -> Option<Range> {
    let path = path_to(root, error.location?);
    call_range(path[refused_at(&path, &error.kind)])
}

fn within(inner: Range, outer: Range) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn meets(a: Range, b: Range) -> bool {
    a.start < b.end && b.start < a.end
}

/// The nodes from the root down to the smallest one that holds a range.
fn path_to(root: &Node, range: Range) -> Vec<&Node> {
    let mut path = vec![root];
    let mut at = root;
    while let Some(next) = at
        .children
        .iter()
        .filter_map(Value::node)
        .find(|n| n.loc.expression.is_some_and(|e| within(range, e)) || holds(n, range))
    {
        path.push(next);
        at = next;
    }
    path
}

/// A node made with no place of its own, such as the arguments of a block, that holds one.
fn holds(node: &Node, range: Range) -> bool {
    node.loc.expression.is_none()
        && node
            .children
            .iter()
            .filter_map(Value::node)
            .any(|n| n.loc.expression.is_some_and(|e| within(range, e)) || holds(n, range))
}

/// Whether the children of a node are statements, or decide which statements run.
fn has_statements(node: &Node) -> bool {
    matches!(
        node.ty,
        "begin"
            | "kwbegin"
            | "def"
            | "defs"
            | "block"
            | "numblock"
            | "itblock"
            | "if"
            | "while"
            | "until"
            | "while_post"
            | "until_post"
            | "for"
            | "case"
            | "when"
            | "case_match"
            | "in_pattern"
            | "rescue"
            | "resbody"
            | "ensure"
            | "class"
            | "module"
            | "sclass"
    )
}

/// The statement of a path: where it lies in the path.
fn statement(path: &[&Node]) -> usize {
    let mut at = path.len() - 1;
    while at > 0 {
        let parent = path[at - 1];
        let call = matches!(parent.ty, "block" | "numblock" | "itblock")
            && parent
                .child_node(0)
                .is_some_and(|c| std::ptr::eq(c, path[at]));
        // `(a; b)` in the middle of a call is a value, not a list of statements.
        let value = parent.ty == "begin" && parent.children.len() == 1;
        if has_statements(parent) && !call && !value {
            break;
        }
        at -= 1;
    }
    at
}

fn walk<'n>(node: &'n Node, f: &mut dyn FnMut(&'n Node)) {
    f(node);
    for n in node.children.iter().filter_map(Value::node) {
        walk(n, f);
    }
}

fn name_of(node: &Node) -> Option<&str> {
    match node.children.first()? {
        Value::Sym(s) => Some(s),
        _ => None,
    }
}

/// The locals and the instance variables of one def, or of the code outside every def: which
/// variable a name stands for, and where each is written. Two blocks side by side may each have
/// a variable of one name.
#[derive(Default)]
struct Variables<'n> {
    of: HashMap<*const Node, usize>,
    named: HashMap<Range, usize>,
    /// The nodes that write a variable, in the order of the text.
    writes: HashMap<usize, Vec<&'n Node>>,
    /// What tells apart two calls with one text: which variables they read, and how often each
    /// was written before.
    versions: Rc<HashMap<Range, Vec<usize>>>,
    /// The values that may be another one each time the code reads them.
    changing: HashSet<Range>,
    count: usize,
}

impl<'n> Variables<'n> {
    fn of(scope: &'n Node) -> Variables<'n> {
        let mut all = Variables::default();
        let mut open: Vec<HashMap<&'n str, usize>> = vec![HashMap::new()];
        for child in scope.children.iter().filter_map(Value::node) {
            all.visit(child, &mut open);
        }
        let mut versions = HashMap::new();
        for child in scope.children.iter().filter_map(Value::node) {
            walk(child, &mut |n| {
                let Some(range) = n.loc.expression else {
                    return;
                };
                if matches!(n.ty, "send" | "csend" | "super" | "lvar" | "ivar") {
                    versions.insert(range, all.version(n, range));
                }
                if !steady(n) {
                    all.changing.insert(range);
                }
            });
        }
        all.versions = Rc::new(versions);
        all
    }

    fn named(&mut self, node: &Node, name: &'n str, open: &mut [HashMap<&'n str, usize>]) -> usize {
        let known = open.iter().rev().find_map(|names| names.get(name).copied());
        let id = known.unwrap_or_else(|| self.declared(name, open));
        self.of.insert(node, id);
        if let Some(range) = node.loc.expression {
            self.named.insert(range, id);
        }
        id
    }

    fn declared(&mut self, name: &'n str, open: &mut [HashMap<&'n str, usize>]) -> usize {
        self.count += 1;
        // An instance variable is one for every block.
        let at = if name.starts_with('@') {
            0
        } else {
            open.len() - 1
        };
        open[at].insert(name, self.count);
        self.count
    }

    fn visit(&mut self, node: &'n Node, open: &mut Vec<HashMap<&'n str, usize>>) {
        match node.ty {
            "def" | "defs" | "class" | "module" | "sclass" => return,
            "block" | "numblock" | "itblock" => {
                let mut children = node.children.iter().filter_map(Value::node);
                if let Some(call) = children.next() {
                    self.visit(call, open);
                }
                open.push(HashMap::new());
                for child in children {
                    self.visit(child, open);
                }
                open.pop();
                return;
            }
            "arg" | "optarg" | "restarg" | "kwarg" | "kwoptarg" | "kwrestarg" | "blockarg"
            | "shadowarg" => {
                if let Some(name) = name_of(node) {
                    self.declared(name, open);
                }
            }
            "lvar" | "ivar" | "match_var" => {
                if let Some(name) = name_of(node) {
                    self.named(node, name, open);
                }
            }
            "lvasgn" | "ivasgn" => {
                if let Some(name) = name_of(node) {
                    let id = self.named(node, name, open);
                    if node.children.len() > 1 {
                        self.writes.entry(id).or_default().push(node);
                    }
                }
            }
            _ => {}
        }
        for child in node.children.iter().filter_map(Value::node) {
            self.visit(child, open);
        }
        if matches!(
            node.ty,
            "masgn" | "op_asgn" | "or_asgn" | "and_asgn" | "for"
        ) && let Some(target) = node.child_node(0)
        {
            walk(target, &mut |t| {
                if matches!(t.ty, "lvasgn" | "ivasgn")
                    && let Some(id) = self.of.get(&(t as *const Node))
                {
                    self.writes.entry(*id).or_default().push(node);
                }
            });
        }
    }

    fn version(&self, node: &Node, range: Range) -> Vec<usize> {
        let mut read = Vec::new();
        walk(node, &mut |n| {
            if matches!(n.ty, "lvar" | "ivar")
                && let Some(id) = self.of.get(&(n as *const Node))
            {
                let before = self.writes.get(id).map_or(0, |writes| {
                    writes
                        .iter()
                        .filter_map(|w| w.loc.expression)
                        .filter(|w| w.end <= range.start)
                        .count()
                });
                read.extend([*id, before]);
            }
        });
        let arguments = usize::from(node.ty != "super") * 2;
        if matches!(node.ty, "send" | "csend" | "super")
            && !node
                .children
                .iter()
                .skip(arguments)
                .filter_map(Value::node)
                .all(steady)
        {
            read.extend([range.start, range.end, 0]);
        }
        read
    }

    /// The places whose value may reach a node of a path: the node, the calls whose blocks it
    /// stands in, and each write of a local that one of these reads.
    fn sources(&self, path: &[&'n Node], at: usize) -> Vec<Range> {
        let mut nodes: Vec<&Node> = vec![path[at]];
        for pair in path[..=at].windows(2) {
            if matches!(pair[0].ty, "block" | "numblock" | "itblock")
                && let Some(call) = pair[0].child_node(0)
            {
                nodes.push(call);
            }
        }
        let mut seen: HashSet<usize> = HashSet::new();
        let mut next = 0;
        while next < nodes.len() {
            let mut found: Vec<usize> = Vec::new();
            walk(nodes[next], &mut |n| {
                // `v -= 1` reads `v` too.
                let read = match n.ty {
                    "lvar" => Some(n),
                    "op_asgn" | "or_asgn" | "and_asgn" => {
                        n.child_node(0).filter(|t| t.ty == "lvasgn")
                    }
                    _ => None,
                };
                found.extend(read.and_then(|n| self.of.get(&(n as *const Node))));
            });
            next += 1;
            for id in found {
                if seen.insert(id)
                    && let Some(writes) = self.writes.get(&id)
                {
                    nodes.extend(writes);
                }
            }
        }
        nodes.iter().filter_map(|n| n.loc.expression).collect()
    }

    /// What names a value, with a local that is written once, by a plain read, read as what it is
    /// written by.
    fn value(&self, node: Range, source: &[u8]) -> (Vec<u8>, Vec<usize>) {
        let mut at = node;
        for _ in 0..8 {
            let writes = self.named.get(&at).and_then(|id| self.writes.get(id));
            match writes.map(Vec::as_slice) {
                Some([one]) if one.ty == "lvasgn" => {
                    let from = one
                        .child_node(1)
                        .filter(|v| matches!(v.ty, "lvar" | "ivar"))
                        .and_then(|v| v.loc.expression);
                    match from {
                        Some(from) => at = from,
                        None => break,
                    }
                }
                _ => break,
            }
        }
        let mut version = self.versions.get(&at).cloned().unwrap_or_default();
        if self.changing.contains(&at) {
            version.extend([at.start, at.end, 0]);
        }
        (source[at.start..at.end].to_vec(), version)
    }
}

/// Whether a node gives the same value wherever its text stands, as long as no local in it is
/// written. A call may give another one each time: `at(rows.shift).abs; at(rows.shift).upcase`.
fn steady(node: &Node) -> bool {
    matches!(
        node.ty,
        "lvar"
            | "const"
            | "cbase"
            | "self"
            | "nil"
            | "true"
            | "false"
            | "int"
            | "float"
            | "rational"
            | "complex"
            | "str"
            | "dstr"
            | "sym"
            | "dsym"
            | "regexp"
            | "regopt"
            | "irange"
            | "erange"
            | "array"
            | "hash"
            | "kwargs"
            | "pair"
            | "splat"
            | "kwsplat"
            | "block_pass"
            | "begin"
    ) && node.children.iter().filter_map(Value::node).all(steady)
}

/// Whether a test of the name around a call says that the value may answer it.
fn asked_first(path: &[&Node], source: &[u8]) -> bool {
    path.windows(2).any(|pair| {
        pair[0].ty == "defined?"
            || matches!(pair[0].ty, "if" | "and" | "or")
                && pair[0]
                    .child_node(0)
                    .filter(|c| !std::ptr::eq(*c, pair[1]))
                    .and_then(|c| c.loc.expression)
                    .is_some_and(|c| {
                        let text = String::from_utf8_lossy(&source[c.start..c.end]);
                        text.contains("respond_to?") || text.contains("defined?")
                    })
    })
}

fn holds_nil(ty: &Ty) -> bool {
    matches!(ty, Ty::Nil) || nil_among(ty)
}

/// Whether a type is a union with nil.
pub(crate) fn nil_among(ty: &Ty) -> bool {
    matches!(ty, Ty::Union(arms) if arms.iter().any(|a| matches!(a, Ty::Nil)))
}

/// Whether the refusal is of a nil among the values, which another test of the code may rule out.
fn on_nil(kind: &Kind) -> bool {
    match kind {
        Kind::NoMethod { ty, .. } => holds_nil(ty),
        Kind::ArgumentTypeMismatch {
            actual, expected, ..
        } => holds_nil(actual) && !holds_nil(expected),
        _ => false,
    }
}

/// What one typing under a choice gives.
struct Outcome {
    errors: Vec<RubyDiagnostic>,
    exhausted: bool,
    chosen: Vec<Chosen>,
    wanted: Vec<(Range, Ty)>,
    nil_alone: HashSet<Range>,
    parted: Vec<Parted>,
}

/// A refusal of the file and what decides it.
struct Refusal<'r, 'n> {
    own: Place,
    path: Vec<&'n Node>,
    variables: &'r Variables<'n>,
    /// Refused because no overload takes what is given: the refusal is no use of a result.
    chooses: bool,
    root: &'n Node,
    source: &'r [u8],
    first: &'r HashSet<Place>,
    /// The calls that the first typing refuses, and the one of this refusal.
    calls: &'r HashSet<Range>,
    call: Option<Range>,
    /// Where the statement of the refusal lies in the path.
    at: usize,
    around: Range,
    /// The places whose value may reach the statement.
    reach: Vec<Range>,
    /// The places whose value may reach the refused call itself.
    near: Vec<Range>,
}

/// What the errors of one typing say of a choice.
enum Verdict {
    Right,
    Wrong,
    /// Right, but for these refusals of the first typing, which a value of the choice reaches
    /// too. They are wrong whatever runs, or another choice answers them and no choice answers
    /// both.
    Beside(Vec<Range>),
}

impl<'n> Refusal<'_, 'n> {
    fn verdict(&self, outcome: &Outcome, choice: &Choice) -> Verdict {
        let mut beside = Vec::new();
        for e in &outcome.errors {
            let Some(new) = place(e) else { continue };
            if new == self.own {
                return Verdict::Wrong;
            }
            if !against(&e.kind) {
                continue;
            }
            let call = refused_call(self.root, e);
            let known = self.first.contains(&new)
                || call != self.call && call.is_some_and(|c| self.calls.contains(&c));
            let to = path_to(self.root, new.0);
            // Ruby lets a block write a value of another class to a local of the method:
            // `[1].each { found = found.first if many }`.
            if matches!(e.kind, Kind::IncompatibleAssignment { .. })
                && to.last().is_some_and(|n| {
                    n.ty == "lvasgn" && self.path.iter().any(|on| std::ptr::eq(*on, *n))
                })
            {
                continue;
            }
            if asked_first(&to, self.source) {
                continue;
            }
            if known {
                if self.runs_with(&to) && self.shares(&to, &e.kind, outcome, choice) {
                    beside.extend(call);
                }
                continue;
            }
            if self.answered_for(&to) {
                continue;
            }
            // What may be wrong in some runs alone says nothing of the others.
            if !self.runs_with(&to) {
                continue;
            }
            if meets(new.0, self.around) {
                let nested = to.iter().skip(self.at).any(|n| {
                    matches!(n.ty, "block" | "numblock" | "itblock")
                        && n.child_node(2)
                            .and_then(|b| b.loc.expression)
                            .is_some_and(|b| within(new.0, b) && !within(self.own.0, b))
                });
                // The refused call is right. That a later one may meet a nil is another refusal, and
                // this one would keep a tool that sees no nil there from saying so, as in
                // `at(x).map(&:note).reject(&:nil?).map(&:upcase)`.
                let later = call != self.call && outcome.nil_alone.contains(&new.0);
                if later || nested && on_nil(&e.kind) {
                    continue;
                }
                return Verdict::Wrong;
            }
            // It is wrong on the way that the value takes to the statement.
            let before = new.0.start < self.around.start;
            if before && self.reach.iter().any(|r| within(new.0, *r)) || self.runs_first(&to, new.0)
            {
                return Verdict::Wrong;
            }
            // The value that the choice makes right here is wrong there. A nil among its values
            // may be ruled out in a way that no type tells.
            if !on_nil(&e.kind)
                && !outcome.nil_alone.contains(&new.0)
                && self.shares(&to, &e.kind, outcome, choice)
            {
                return Verdict::Wrong;
            }
        }
        if beside.is_empty() {
            Verdict::Right
        } else {
            Verdict::Beside(beside)
        }
    }

    /// Whether a place lies in a block whose values another refused call hands it. That call
    /// answers for the block.
    fn answered_for(&self, to: &[&Node]) -> bool {
        to.iter().any(|n| {
            matches!(n.ty, "block" | "numblock" | "itblock")
                && [Some(*n), n.child_node(0)]
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c.loc.expression)
                    .any(|c| {
                        self.first
                            .iter()
                            .any(|(r, _)| *r == c && !meets(*r, self.around))
                    })
        })
    }

    /// Whether a wrong call stands in front of the statement in a body that runs on the way to it.
    fn runs_first(&self, to: &[&Node], range: Range) -> bool {
        let there = statement(to);
        // A statement that is refused as it stands says nothing of the choice.
        let own_fault = to[there]
            .loc
            .expression
            .is_some_and(|s| self.first.iter().any(|(r, _)| within(*r, s)));
        !own_fault
            && range.start < self.around.start
            && there > 0
            && self.path[..=self.at]
                .iter()
                .any(|n| std::ptr::eq(*n, to[there - 1]))
    }

    /// Whether one value of the choice reaches both the refused call and another place.
    fn shares(&self, to: &[&'n Node], kind: &Kind, outcome: &Outcome, choice: &Choice) -> bool {
        let there = self.variables.sources(to, refused_at(to, kind));
        let chosen = outcome.chosen.iter().map(|c| (&c.key, c.range));
        let parted = outcome.parted.iter().map(|p| (&p.key, p.range));
        chosen.chain(parted).any(|(key, range)| {
            choice.contains_key(key)
                && self.near.iter().any(|r| within(range, *r))
                && there.iter().any(|r| within(range, *r))
        })
    }

    /// Whether a place and the refused call are uses of one value in one run. A use that always
    /// runs first is wrong with each later one. One under a condition may leave
    /// (`return v.upcase if text; v.abs`), write the variable again (`v = v.size if text; v.abs`),
    /// or stand beside its twin (`v.upcase if text; v.abs if number`), and no type tells.
    fn runs_with(&self, to: &[&Node]) -> bool {
        let common = self.common(to);
        let Some(fork) = common.checked_sub(1) else {
            return false;
        };
        if self.apart(to) {
            return false;
        }
        // The parts of a node stand in the order in which they run, also in `v.abs if v.upcase`.
        let position = |way: &[&Node]| {
            way.get(common).and_then(|part| {
                to[fork]
                    .children
                    .iter()
                    .filter_map(Value::node)
                    .position(|n| std::ptr::eq(n, *part))
            })
        };
        let first = match (position(&self.path), position(to)) {
            (Some(own), Some(other)) if other < own => &to[fork..],
            // What is done with the value of an expression runs after its parts.
            (None, Some(_)) => &to[fork..],
            _ => &self.path[fork..],
        };
        !leaves_early(first) && !sometimes(first) && !(self.chooses && sometimes(&to[fork..]))
    }

    /// How many nodes the ways to both places share.
    fn common(&self, to: &[&Node]) -> usize {
        self.path
            .iter()
            .zip(to)
            .take_while(|(a, b)| std::ptr::eq(**a, **b))
            .count()
    }

    /// Whether the places stand in two branches of which one runs.
    fn apart(&self, to: &[&Node]) -> bool {
        let common = self.common(to);
        let (Some(a), Some(b)) = (self.path.get(common), to.get(common)) else {
            return false;
        };
        let parent = to[common - 1];
        let condition = |n: &Node| parent.child_node(0).is_some_and(|c| std::ptr::eq(c, n));
        match parent.ty {
            // The right side of `text && v.upcase || v.abs` runs where the left gave nothing.
            "or" => {
                let left = if condition(a) { &self.path } else { to };
                sometimes(&left[common..])
            }
            "if" | "case" | "case_match" => !condition(a) && !condition(b),
            // `v.upcase rescue v.abs`: the second answers for the first.
            "rescue" => true,
            _ => false,
        }
    }
}

/// Whether a part of a node runs in some runs of the node alone.
fn only_sometimes(node: &Node, part: &Node) -> bool {
    let first = node.child_node(0);
    if first.is_some_and(|c| std::ptr::eq(c, part)) {
        // What fails in a body with a `rescue` may be meant to: `v.upcase rescue nil`.
        return node.ty == "rescue";
    }
    match node.ty {
        "if" | "and" | "or" | "case" | "case_match" | "while" | "until" | "for" | "rescue"
        | "or_asgn" => true,
        // Nothing tells whether a lambda is called.
        "block" | "numblock" | "itblock" => first.is_some_and(|call| {
            call.ty == "lambda"
                || call.child_node(0).is_none()
                    && matches!(
                        call.children.get(1),
                        Some(Value::Sym(name)) if matches!(name.as_str(), "lambda" | "proc")
                    )
        }),
        _ => false,
    }
}

/// Whether a way, from the node that two places share, leads through code that ends what the
/// node stands in, so that what follows does not run after it.
fn leaves_early(way: &[&Node]) -> bool {
    // What an `ensure` holds runs after a `return` in the body too.
    if way.first().is_some_and(|n| n.ty == "ensure") {
        return false;
    }
    // `next` and `break` end the block or the loop that they stand in, and no more.
    let mut inside = false;
    for n in way.iter().skip(1) {
        if leaves(n, inside) {
            return true;
        }
        inside |= matches!(
            n.ty,
            "block"
                | "numblock"
                | "itblock"
                | "while"
                | "until"
                | "while_post"
                | "until_post"
                | "for"
        );
    }
    false
}

/// Whether only some runs come to the end of a way.
fn sometimes(way: &[&Node]) -> bool {
    way.windows(2).any(|pair| only_sometimes(pair[0], pair[1]))
}

/// Whether nothing runs after a node in the code around it.
fn leaves(node: &Node, inside: bool) -> bool {
    match node.ty {
        "return" => true,
        "next" | "break" | "redo" | "retry" => !inside,
        "send" => {
            node.child_node(0).is_none()
                && matches!(
                    node.children.get(1),
                    Some(Value::Sym(name))
                        if matches!(name.as_str(), "raise" | "fail" | "throw" | "exit" | "abort")
                )
        }
        "begin" | "kwbegin" => node
            .children
            .iter()
            .rev()
            .find_map(Value::node)
            .is_some_and(|n| leaves(n, inside)),
        _ => false,
    }
}

/// Leaves out of the errors of a file the refusals that another overload answers. `type_check`
/// types the file again and gives its errors, and `fits` says whether one value can have both
/// types.
///
/// A choice answers a refusal only where it leaves the other uses of the same value right: in
/// `each_at(x) { |v| v.upcase; v.abs }` each of the two calls has an overload, and the block has
/// none.
pub(crate) fn leave_out(
    errors: &mut Vec<RubyDiagnostic>,
    root: &Node,
    source: &[u8],
    type_check: &mut dyn FnMut() -> Vec<RubyDiagnostic>,
    fits: &mut dyn FnMut(&Ty, &Ty) -> bool,
) {
    let mut outcomes: HashMap<(Range, Choice), Outcome> = HashMap::new();
    let first: HashSet<Place> = errors.iter().filter_map(place).collect();
    let calls: HashSet<Range> = errors
        .iter()
        .filter(|e| against(&e.kind))
        .filter_map(|e| refused_call(root, e))
        .collect();
    let mut dropped: HashSet<Place> = HashSet::new();
    let mut known: HashMap<*const Node, Variables> = HashMap::new();
    for error in errors.iter().filter(|e| by_choice(&e.kind)) {
        let Some(own) = place(error) else { continue };
        if dropped.contains(&own) {
            continue;
        }
        let path = path_to(root, own.0);
        let scope = path
            .iter()
            .find(|n| matches!(n.ty, "def" | "defs"))
            .copied()
            .unwrap_or(root);
        // Code outside every def is typed with no def at all.
        let part = if std::ptr::eq(scope, root) && !matches!(root.ty, "def" | "defs") {
            Range::new(usize::MAX - 1, usize::MAX)
        } else {
            scope.loc.expression.expect("a def has a place")
        };
        let at = statement(&path);
        let Some(around) = path[at].loc.expression else {
            continue;
        };
        let variables = &*known
            .entry(scope as *const Node)
            .or_insert_with(|| Variables::of(scope));
        let refusal = Refusal {
            reach: variables.sources(&path, at),
            near: variables.sources(&path, refused_at(&path, &error.kind)),
            own,
            path,
            variables,
            chooses: matches!(error.kind, Kind::UnresolvedOverloading { .. }),
            root,
            source,
            first: &first,
            calls: &calls,
            call: refused_call(root, error),
            at,
            around,
        };

        let mut waiting: VecDeque<Choice> = VecDeque::from([Choice::new()]);
        let mut seen: HashSet<Choice> = HashSet::from([Choice::new()]);
        let mut readings = 0;
        // The calls that some choice answers, and those that stand beside a choice that is
        // right but for them.
        let mut answered: HashSet<Range> = HashSet::new();
        let mut beside: Vec<Vec<Range>> = Vec::new();
        let mut right = false;
        while let Some(choice) = waiting.pop_front() {
            readings += 1;
            if readings > MOST_READINGS {
                beside.clear();
                break;
            }
            let outcome = outcomes.entry((part, choice.clone())).or_insert_with(|| {
                READING.with(|r| {
                    *r.borrow_mut() = Some(Reading {
                        scope: Some(part),
                        choice: choice.clone(),
                        versions: Rc::clone(&variables.versions),
                        ..Reading::default()
                    })
                });
                let errors = type_check();
                let r = READING.with(|r| r.borrow_mut().take()).unwrap_or_default();
                Outcome {
                    errors,
                    exhausted: r.exhausted,
                    chosen: r.chosen,
                    wanted: r.wanted.into_iter().collect(),
                    nil_alone: r.nil_alone,
                    parted: r.parted,
                }
            });
            if outcome.exhausted {
                continue;
            }
            let here: HashSet<Range> = outcome
                .errors
                .iter()
                .filter(|e| against(&e.kind))
                .filter_map(|e| refused_call(root, e))
                .collect();
            answered.extend(calls.difference(&here));
            // The refused call has a result for each member of its argument, and one of them has
            // to fit what the code does with it.
            let own = outcome.parted.iter().find(|p| p.range == refusal.own.0);
            if let Some(own) = own {
                let mut other = choice.clone();
                *other.entry(own.key.clone()).or_insert(0) += 1;
                if seen.insert(other.clone()) {
                    waiting.push_back(other);
                }
            }
            let verdict = if own.is_some_and(|p| !p.settled) {
                Verdict::Wrong
            } else {
                refusal.verdict(outcome, &choice)
            };
            if !matches!(verdict, Verdict::Wrong)
                && agrees(outcome, variables, &refusal.reach, source, fits)
            {
                match verdict {
                    Verdict::Beside(places) => beside.push(places),
                    _ => {
                        right = true;
                        break;
                    }
                }
            }
            let mut texts: Vec<&Chosen> = Vec::new();
            for one in &outcome.chosen {
                if refusal.reach.iter().any(|r| within(one.range, *r))
                    && !texts
                        .iter()
                        .any(|t| t.key == one.key && t.taken == one.taken)
                {
                    texts.push(one);
                }
            }
            for one in texts {
                let mut other = choice.clone();
                other.insert(one.key.clone(), one.taken + 1);
                if seen.insert(other.clone()) {
                    waiting.push_back(other);
                }
            }
        }
        if right
            || beside
                .iter()
                .any(|places| places.iter().all(|p| !answered.contains(p)))
        {
            dropped.insert(refusal.own);
        }
    }
    if !dropped.is_empty() {
        errors.retain(|e| !place(e).is_some_and(|p| dropped.contains(&p)));
    }
}

/// Whether the overloads taken on the way to a statement ask types of each untyped value that one
/// value can have.
fn agrees(
    outcome: &Outcome,
    variables: &Variables,
    reach: &[Range],
    source: &[u8],
    fits: &mut dyn FnMut(&Ty, &Ty) -> bool,
) -> bool {
    let mut held: HashMap<(Vec<u8>, Vec<usize>), Vec<&Ty>> = HashMap::new();
    for (range, ty) in &outcome.wanted {
        if reach.iter().any(|r| within(*range, *r)) {
            held.entry(variables.value(*range, source))
                .or_default()
                .push(ty);
        }
    }
    held.values().all(|types| {
        types
            .iter()
            .enumerate()
            .all(|(i, a)| types[i + 1..].iter().all(|b| fits(a, b)))
    })
}
