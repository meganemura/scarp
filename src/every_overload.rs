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
    /// No overload behind the ones that the choice passes over fits at a call.
    exhausted: bool,
    chosen: Vec<Chosen>,
    /// The type that the overload taken asks of each untyped argument, by its range.
    wanted: HashMap<Range, Ty>,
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
fn key(range: Range, method: &Entry, source: &[u8]) -> Vec<u8> {
    let mut key = source[range.start..range.end].to_vec();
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
        r.choice.get(&key(range, method, source)).copied()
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
                key: key(range, method, source),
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

/// The places whose value may reach a statement: the statement, the calls whose blocks it stands
/// in, and each write of a local that one of these reads.
fn sources(scope: &Node, path: &[&Node], at: usize) -> Vec<Range> {
    let mut nodes: Vec<&Node> = vec![path[at]];
    for pair in path[..=at].windows(2) {
        if matches!(pair[0].ty, "block" | "numblock" | "itblock")
            && let Some(call) = pair[0].child_node(0)
        {
            nodes.push(call);
        }
    }
    let mut names: HashSet<&str> = HashSet::new();
    let mut next = 0;
    while next < nodes.len() {
        let mut found: Vec<&str> = Vec::new();
        walk(nodes[next], &mut |n| {
            if n.ty == "lvar"
                && let Some(name) = name_of(n)
            {
                found.push(name);
            }
        });
        next += 1;
        for name in found {
            if !names.insert(name) {
                continue;
            }
            walk(scope, &mut |n| {
                let writes = match n.ty {
                    "lvasgn" => n.children.len() > 1 && name_of(n) == Some(name),
                    "masgn" | "op_asgn" | "or_asgn" | "and_asgn" | "for" => {
                        let mut any = false;
                        if let Some(target) = n.child_node(0) {
                            walk(target, &mut |t| {
                                any |= t.ty == "lvasgn" && name_of(t) == Some(name)
                            });
                        }
                        any
                    }
                    _ => false,
                };
                if writes {
                    nodes.push(n);
                }
            });
        }
    }
    nodes.iter().filter_map(|n| n.loc.expression).collect()
}

/// The text of a value, with a local that is written once, by a plain read, read as what it is
/// written by.
fn value_text(scope: &Node, node: Range, source: &[u8]) -> Vec<u8> {
    let mut text = source[node.start..node.end].to_vec();
    for _ in 0..8 {
        let mut writes: Vec<Option<Range>> = Vec::new();
        walk(scope, &mut |n| {
            if n.ty == "lvasgn" && name_of(n).is_some_and(|name| name.as_bytes() == text) {
                writes.push(
                    n.child_node(1)
                        .filter(|v| matches!(v.ty, "lvar" | "ivar"))
                        .and_then(|v| v.loc.expression),
                );
            }
        });
        match writes.as_slice() {
            [Some(one)] => text = source[one.start..one.end].to_vec(),
            _ => break,
        }
    }
    text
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

/// Whether the refusal is of a nil among the values, which another test of the code may rule out.
fn on_nil(kind: &Kind) -> bool {
    let nil = |ty: &Ty| match ty {
        Ty::Nil => true,
        Ty::Union(arms) => arms.iter().any(|a| matches!(a, Ty::Nil)),
        _ => false,
    };
    match kind {
        Kind::NoMethod { ty, .. } => nil(ty),
        Kind::ArgumentTypeMismatch {
            actual, expected, ..
        } => nil(actual) && !nil(expected),
        _ => false,
    }
}

/// What one typing under a choice gives.
struct Outcome {
    errors: Vec<RubyDiagnostic>,
    exhausted: bool,
    chosen: Vec<Chosen>,
    wanted: Vec<(Range, Ty)>,
}

/// Leaves out of the errors of a file the refusals that another overload answers. `type_check`
/// types the file again and gives its errors, and `fits` says whether one value can have both
/// types.
pub(crate) fn leave_out(
    errors: &mut Vec<RubyDiagnostic>,
    root: &Node,
    source: &[u8],
    type_check: &mut dyn FnMut() -> Vec<RubyDiagnostic>,
    fits: &mut dyn FnMut(&Ty, &Ty) -> bool,
) {
    let mut outcomes: HashMap<(Range, Choice), Outcome> = HashMap::new();
    let first: HashSet<Place> = errors.iter().filter_map(place).collect();
    let mut dropped: HashSet<Place> = HashSet::new();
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
        let reach = sources(scope, &path, at);
        // The bodies that run on the way to the statement: a wrong call in front of it there runs
        // whenever the statement does.
        let bodies: Vec<*const Node> = path[..=at].iter().map(|n| *n as *const Node).collect();

        let mut waiting: VecDeque<Choice> = VecDeque::from([Choice::new()]);
        let mut seen: HashSet<Choice> = HashSet::from([Choice::new()]);
        let mut readings = 0;
        while let Some(choice) = waiting.pop_front() {
            readings += 1;
            if readings > MOST_READINGS {
                break;
            }
            let outcome = outcomes.entry((part, choice.clone())).or_insert_with(|| {
                READING.with(|r| {
                    *r.borrow_mut() = Some(Reading {
                        scope: Some(part),
                        choice: choice.clone(),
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
                }
            });
            if outcome.exhausted {
                continue;
            }
            let right = outcome.errors.iter().all(|e| {
                let Some(new) = place(e) else { return true };
                if new == own {
                    return false;
                }
                // Another refusal of the first typing is asked about on its own.
                if first.contains(&new) || !against(&e.kind) {
                    return true;
                }
                let to = path_to(root, new.0);
                if asked_first(&to, source) {
                    return true;
                }
                if meets(new.0, around) {
                    let nested = to.iter().skip(at).any(|n| {
                        matches!(n.ty, "block" | "numblock" | "itblock")
                            && n.child_node(2)
                                .and_then(|b| b.loc.expression)
                                .is_some_and(|b| within(new.0, b) && !within(own.0, b))
                    });
                    return nested && on_nil(&e.kind);
                }
                // It is wrong on the way that the value takes to the statement.
                if reach.iter().any(|r| within(new.0, *r)) {
                    return false;
                }
                let there = statement(&to);
                // A statement that is refused as it stands says nothing of the choice.
                let own_fault = to[there]
                    .loc
                    .expression
                    .is_some_and(|s| first.iter().any(|(r, _)| within(*r, s)));
                let runs_first = !own_fault
                    && new.0.start < around.start
                    && there > 0
                    && bodies.contains(&(to[there - 1] as *const Node));
                !runs_first
            });
            if right && agrees(outcome, scope, &reach, source, fits) {
                dropped.insert(own.clone());
                break;
            }
            let mut texts: Vec<&Chosen> = Vec::new();
            for one in &outcome.chosen {
                if reach.iter().any(|r| within(one.range, *r))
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
    }
    if !dropped.is_empty() {
        errors.retain(|e| !place(e).is_some_and(|p| dropped.contains(&p)));
    }
}

/// Whether the overloads taken on the way to a statement ask types of each untyped value that one
/// value can have.
fn agrees(
    outcome: &Outcome,
    scope: &Node,
    reach: &[Range],
    source: &[u8],
    fits: &mut dyn FnMut(&Ty, &Ty) -> bool,
) -> bool {
    let mut held: HashMap<Vec<u8>, Vec<&Ty>> = HashMap::new();
    for (range, ty) in &outcome.wanted {
        if reach.iter().any(|r| within(*range, *r)) {
            held.entry(value_text(scope, *range, source))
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
