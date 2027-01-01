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
    /// Which overload it took, counted from 0, and whether it is the last.
    taken: usize,
    last: bool,
}

/// What gets to a call in one typing.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    /// The receiver or an argument has no value, so nothing is known of the call.
    NoValue,
    /// The code around stands on a way that the types rule out, as behind `text.nil?` for a String.
    Dead,
    Runs,
}

/// One typing of a part of a file under a choice.
#[derive(Clone, Default)]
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
    met: Met,
    /// Each call, and what gets to it.
    ran: HashMap<Range, Reach>,
    /// How many blocks around stand at calls that no value gets to.
    idle: usize,
    /// Where a value may be nil, and the typing goes on with what else it may be.
    nil_passed: HashSet<Range>,
    /// Forced exits paired with whether they can supply a block result via next.
    exits: HashSet<(Range, bool)>,
    /// Where nothing that a value may be answers a method.
    lacking: HashSet<Range>,
    parted: Vec<Parted>,
}

/// Each call on a receiver of a known type, by its place, and which of its arguments have one.
type Met = HashMap<Range, Vec<bool>>;

/// A call typed by the members of a union argument, whose results differ.
#[derive(Clone)]
struct Parted {
    range: Range,
    key: Vec<u8>,
    /// Whether the choice says which result it gives. Without that, the result may be used in any
    /// way.
    settled: bool,
}

/// Stands for the code outside every def.
const NO_DEF: Range = Range {
    start: usize::MAX - 1,
    end: usize::MAX,
};

thread_local! {
    static PASSING_NIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PASSING_UNSURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SETTLED: RefCell<Option<Rc<Settled>>> = const { RefCell::new(None) };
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
    if let Some(settled) = SETTLED.with(|s| s.borrow().clone()) {
        return call_range(node).map_or(0, |range| settled.passed(range, method, source));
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
                last: method
                    .overloads
                    .as_ref()
                    .is_none_or(|os| taken + 1 >= os.len()),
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

/// A call on a receiver of a known type, and which of its arguments have one.
pub(crate) fn met(node: &Node, known: Vec<bool>) {
    if PASSING_UNSURE.with(std::cell::Cell::get) {
        return;
    }
    if let Some(range) = call_range(node) {
        reading(|r| r.met.insert(range, known));
    }
}

/// Notes a call, whether its receiver and arguments have values, and whether the code is `dead`.
pub(crate) fn ran(node: &Node, some: bool, dead: bool) {
    if let Some(range) = call_range(node) {
        reading(|r| {
            let reach = match (some && r.idle == 0, dead) {
                (false, _) => Reach::NoValue,
                (true, true) => Reach::Dead,
                (true, false) => Reach::Runs,
            };
            let known = r.ran.entry(range).or_insert(reach);
            *known = reach.max(*known);
        });
    }
}

/// Types the block of a call, and notes whether some value gets to the call.
pub(crate) fn block_of(some: bool, f: impl FnOnce()) {
    let idle = usize::from(!some);
    reading(|r| r.idle += idle);
    f();
    reading(|r| r.idle -= idle);
}

/// Types a call by an overload that the choice passes over, and forgets what that noted unless the
/// call is to be typed so after all.
pub(crate) fn aside<T>(f: impl FnOnce() -> (T, bool)) -> Option<T> {
    let before = READING.with(|r| r.borrow().clone());
    let (value, stays) = f();
    if stays {
        return Some(value);
    }
    READING.with(|r| *r.borrow_mut() = before);
    None
}

/// Notes a place where a value may be nil and is right for all else that it may be. Code rules a
/// nil out in ways that no type tells, and what stands behind it may be wrong in any case.
pub(crate) fn pass_nil(place: Option<Range>) {
    if let Some(range) = place {
        reading(|r| r.nil_passed.insert(range));
    }
}

/// Runs `f` while an argument may be nil where all else that it may be is right.
pub(crate) fn passing_nil<T>(f: impl FnOnce() -> T) -> T {
    // The part of a file that panics is typed no further, and the next one starts without this.
    struct Before(bool);
    impl Drop for Before {
        fn drop(&mut self) {
            PASSING_NIL.with(|p| p.set(self.0));
        }
    }
    let _before = Before(PASSING_NIL.with(|p| p.replace(true)));
    f()
}

pub(crate) fn passes_nil() -> bool {
    PASSING_NIL.with(std::cell::Cell::get)
}

/// Runs `f` while typing past a refusal that some members of a union receiver do not answer.
/// Calls typed inside are speculative continuations, not evidence that another choice answered
/// them.
pub(crate) fn passing_unsure<T>(f: impl FnOnce() -> T) -> T {
    struct Before(bool);
    impl Drop for Before {
        fn drop(&mut self) {
            PASSING_UNSURE.with(|p| p.set(self.0));
        }
    }
    let _before = Before(PASSING_UNSURE.with(|p| p.replace(true)));
    f()
}

/// Notes a place where nothing that a value may be answers a method.
pub(crate) fn lacking(place: Option<Range>) {
    if let Some(range) = place {
        reading(|r| r.lacking.insert(range));
    }
}

/// Whether a type is a union with nil.
pub(crate) fn nil_among(ty: &Ty) -> bool {
    matches!(ty, Ty::Union(arms) if arms.iter().any(|a| matches!(a, Ty::Nil)))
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
        )
}

/// Whether a refusal is of a value of one class, or none of the classes that it may have makes the
/// call right. Else the code around may know which one is there, as in
/// `v = at(x); w = c ? v.size : v; w.abs`.
fn sure(error: &RubyDiagnostic, outcome: &Outcome, fits: &mut dyn FnMut(&Ty, &Ty) -> bool) -> bool {
    let one = |ty: &Ty| match ty {
        Ty::Union(arms) => arms.iter().filter(|a| !matches!(a, Ty::Nil)).count() == 1,
        _ => !matches!(ty, Ty::Nil),
    };
    match &error.kind {
        Kind::NoMethod { .. } | Kind::BlockTypeMismatch { .. } => {
            error.location.is_some_and(|l| outcome.lacking.contains(&l))
        }
        Kind::ArgumentTypeMismatch {
            actual, expected, ..
        } => {
            one(actual)
                || matches!(actual, Ty::Union(arms)
                    if arms.iter().all(|a| matches!(a, Ty::Nil) || !fits(a, expected)))
        }
        Kind::UnresolvedOverloading { receiver_type, .. } => one(receiver_type),
        _ => true,
    }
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

/// Whether a test around a refused call asks for the name of the call, so the value may answer it.
/// `rows_at(x).map { |row| row.nmae } if x.respond_to?(:each)` asks for another one.
fn asked_first(path: &[&Node], kind: &Kind, source: &[u8]) -> bool {
    let call = path[refused_at(path, kind)];
    let name = match (kind, path.last().and_then(|n| n.child_node(0))) {
        (Kind::NoMethod { method, .. }, _) => method,
        // `rows.map(&:name)` calls `name`.
        (Kind::BlockTypeMismatch { .. }, Some(name)) if name.ty == "sym" => {
            match name.children.first() {
                Some(Value::Sym(name)) => name,
                _ => return false,
            }
        }
        _ => match call.children.get(1) {
            Some(Value::Sym(name)) => name,
            _ => return false,
        },
    };
    path.windows(2).any(|pair| {
        pair[0].ty == "defined?"
            || matches!(pair[0].ty, "if" | "and" | "or")
                && pair[0]
                    .child_node(0)
                    .filter(|c| !std::ptr::eq(*c, pair[1]))
                    .and_then(|c| c.loc.expression)
                    .is_some_and(|c| {
                        let text = String::from_utf8_lossy(&source[c.start..c.end]);
                        (text.contains("respond_to?") || text.contains("defined?"))
                            && text.contains(name.as_str())
                    })
    })
}

/// What one typing under a choice gives.
struct Outcome {
    // A single typing can be tried for every refusal in a large literal.
    // Resolve its refused calls once, not by walking the tree for each try.
    calls: HashSet<Range>,
    errors: Vec<RubyDiagnostic>,
    exhausted: bool,
    chosen: Vec<Chosen>,
    wanted: Vec<(Range, Ty)>,
    met: Rc<Met>,
    ran: Rc<HashMap<Range, Reach>>,
    nil_passed: HashSet<Range>,
    exits: HashSet<(Range, bool)>,
    lacking: HashSet<Range>,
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

/// What a choice that makes the refused call right brings with it.
#[derive(Default)]
struct Beside {
    /// The refused calls of the first typing that a value of the choice reaches too. They are
    /// wrong whatever runs, or another choice answers them and no choice answers both.
    known: Vec<Range>,
    /// Refusals of other calls that run with the refused one. Where another typing answers one,
    /// no choice answers both.
    with: Vec<RubyDiagnostic>,
    /// Refusals of other calls, which may run alone.
    apart: Vec<RubyDiagnostic>,
}

/// What the errors of one typing say of a choice.
enum Verdict {
    Wrong,
    Right(Beside),
}

/// Whether a typing has a call that another one refuses, knows as much of it, and has nothing
/// against it. A value that some refusal in front left untyped says nothing of what follows.
fn answers(root: &Node, outcome: &Outcome, error: &RubyDiagnostic, by: &Met) -> bool {
    let call = refused_call(root, error);
    // The call of `v -= 1` has the place of its argument.
    let of = |met: &Met| {
        let at = |place: Option<Range>| place.and_then(|p| met.get(&p).cloned());
        at(call).or_else(|| at(error.location))
    };
    let Some(known) = of(&outcome.met) else {
        return false;
    };
    let asked = of(by).unwrap_or_default();
    asked
        .iter()
        .enumerate()
        .all(|(i, a)| !a || known.get(i).copied().unwrap_or(false))
        && !outcome
            .errors
            .iter()
            .any(|e| against(&e.kind) && refused_call(root, e) == call)
}

impl<'n> Refusal<'_, 'n> {
    /// Only the guard itself is known to take its branch. An enclosing
    /// condition or rescue can still let the block return normally. A
    /// nested block need not run, except that tap yields its receiver.
    fn exits_block(&self, exit: Range, next: bool) -> bool {
        let path = path_to(self.root, exit);
        let Some(block) = path.iter().rposition(|n| {
            matches!(n.ty, "block" | "numblock" | "itblock")
                && n.loc.expression.is_some_and(|r| within(self.own.0, r))
        }) else {
            return false;
        };
        let Some(guard) = path.iter().rposition(|n| n.ty == "if") else {
            return false;
        };
        if guard <= block {
            return false;
        }
        // A preceding next can supply the result on a path that never
        // gets to this guard. Do not rule out that overload.
        let mut earlier = false;
        walk(path[block], &mut |n| {
            earlier |= matches!(n.ty, "next" | "break")
                && n.loc.expression.is_some_and(|r| r.start < exit.start);
        });
        // Only cross straight-line code. In particular, an assignment
        // such as c &&= (raise if ...) need not evaluate its right side.
        !earlier
            && path[block + 1..guard].iter().all(|n| match n.ty {
                "begin" | "kwbegin" | "send" => true,
                "block" | "numblock" | "itblock" => !next && n.child_node(0).is_some_and(|call| {
                    call.ty == "send"
                        && matches!(call.children.get(1), Some(Value::Sym(name)) if name == "tap")
                }),
                _ => false,
            })
    }

    fn verdict(
        &self,
        outcome: &Outcome,
        choice: &Choice,
        start: &Outcome,
        fits: &mut dyn FnMut(&Ty, &Ty) -> bool,
    ) -> Verdict {
        if self.own.1 == "Ruby::BlockBodyTypeMismatch"
            && outcome.exits.difference(&start.exits).any(|(exit, next)| {
                // A matching next supplies a valid result of its own.
                within(*exit, self.own.0)
                    && self.exits_block(*exit, *next)
                    && (!next
                        || outcome.errors.iter().any(|error| {
                            matches!(error.kind, Kind::BreakTypeMismatch { .. })
                                && error.location == Some(*exit)
                        }))
            })
        {
            return Verdict::Wrong;
        }
        // The refused call itself may still meet a nil. The nil is noted at the
        // argument or the receiver, and an unresolved overload is noted at the
        // whole call, so a nil inside the refused place counts as well.
        if outcome
            .nil_passed
            .iter()
            .any(|passed| within(*passed, self.own.0))
        {
            return Verdict::Wrong;
        }
        // Behind `return v.first if v.is_a?(Array)` no list is left, so one has nothing to say there.
        let reach = |o: &Outcome| {
            let at = |place: Option<Range>| place.and_then(|p| o.ran.get(&p).copied());
            // The call of `v -= 1` has the place of its argument.
            at(self.call).or_else(|| at(Some(self.own.0)))
        };
        let own = reach(outcome);
        if own == Some(Reach::NoValue)
            || own == Some(Reach::Dead) && reach(start) != Some(Reach::Dead)
        {
            return Verdict::Wrong;
        }
        // If this refusal remains, no other diagnostic can rescue the
        // choice. Check that before tracing the paths of earlier errors.
        if outcome.errors.iter().any(|e| {
            e.location == Some(self.own.0) && e.diagnostic_code() == self.own.1
        }) {
            return Verdict::Wrong;
        }
        let mut beside = Beside::default();
        for e in &outcome.errors {
            let Some(new) = place(e) else { continue };
            // A part whose typing stopped says nothing of the rest.
            if matches!(e.kind, Kind::UnexpectedError { .. }) && !self.first.contains(&new) {
                return Verdict::Wrong;
            }
            if !against(&e.kind) {
                continue;
            }
            let call = refused_call(self.root, e);
            let known = self.first.contains(&new)
                || call != self.call && call.is_some_and(|c| self.calls.contains(&c));
            let to = path_to(self.root, new.0);
            if asked_first(&to, &e.kind, self.source) {
                continue;
            }
            if known {
                if self.runs_with(&to) && self.shares(&to, &e.kind, outcome, choice) {
                    beside.known.extend(call);
                }
                continue;
            }
            if self.answered_for(&to) {
                continue;
            }
            // What may be wrong in some runs alone says nothing of the others.
            if !self.runs_with(&to) {
                // `one(full ? v.total : "")`: here it says that this choice is not the one that
                // gives the refused value.
                if self.near.iter().any(|r| within(new.0, *r)) {
                    beside.with.push(e.clone());
                } else {
                    beside.apart.push(e.clone());
                }
                continue;
            }
            // It is wrong in the statement, on the way that the value takes to it, or with the
            // value that the choice makes right here.
            let before = new.0.start < self.around.start;
            if meets(new.0, self.around)
                || before && self.reach.iter().any(|r| within(new.0, *r))
                || self.runs_first(&to, new.0)
                || self.shares(&to, &e.kind, outcome, choice)
            {
                if call == self.call && sure(e, outcome, fits) {
                    return Verdict::Wrong;
                }
                beside.with.push(e.clone());
            } else {
                beside.apart.push(e.clone());
            }
        }
        Verdict::Right(beside)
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

/// A forced exit can make the final expression look right even though the
/// new overload never reaches it.
pub(crate) fn forced_exit(branch: &Node) {
    if matches!(branch.ty, "send" | "next")
        && leaves(branch, false)
        && let Some(range) = branch.loc.expression
    {
        reading(|r| r.exits.insert((range, branch.ty == "next")));
    }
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

/// The overloads that calls take in the typing that the refusals of a file come from.
#[derive(Default)]
pub(crate) struct Settled {
    /// For a refusal that a choice answers or brings: the places whose value reaches it, and the
    /// choice.
    choices: Vec<(Vec<Range>, Choice)>,
    versions: HashMap<Range, Vec<usize>>,
}

/// A refusal to weigh, and the choice under which it was found.
struct Asked {
    error: RubyDiagnostic,
    under: Choice,
}

/// A choice that has nothing against a refused call, and what it brings in its place.
struct Candidate {
    choice: Choice,
    beside: Beside,
}

/// Leaves out of the errors of a file the refusals that another overload answers. `type_check`
/// types the file again and gives its errors, and `fits` says whether one value can have both
/// types.
///
/// A choice answers a refusal only where it leaves the other uses of the same value right: in
/// `each_at(x) { |v| v.upcase; v.abs }` each of the two calls has an overload, and the block has
/// none.
///
/// Where the refused call is right under a choice and a later one is right under none, the later
/// one is reported in its place: `at(x).map(&:name).frist` is wrong at `frist`. A reader then
/// sees what a known argument would show, and so does a tool that knows more of that call. Such a
/// refusal is left out where it is not `sure`.
pub(crate) fn leave_out(
    errors: &mut Vec<RubyDiagnostic>,
    root: &Node,
    source: &[u8],
    type_check: &mut dyn FnMut() -> Vec<RubyDiagnostic>,
    fits: &mut dyn FnMut(&Ty, &Ty) -> bool,
) -> Settled {
    let mut settled = Settled::default();
    let mut outcomes: HashMap<Range, Vec<(Choice, Outcome)>> = HashMap::new();
    let first: HashSet<Place> = errors.iter().filter_map(place).collect();
    let calls: HashSet<Range> = errors
        .iter()
        .filter(|e| against(&e.kind))
        .filter_map(|e| refused_call(root, e))
        .collect();
    let mut dropped: HashSet<Place> = HashSet::new();
    let mut known: HashMap<*const Node, Variables> = HashMap::new();
    let mut asked: VecDeque<Asked> = errors
        .iter()
        .filter(|e| by_choice(&e.kind))
        .map(|e| Asked {
            error: e.clone(),
            under: Choice::new(),
        })
        .collect();
    let mut seen_places: HashSet<Place> = first.clone();
    let mut brought: Vec<RubyDiagnostic> = Vec::new();
    while let Some(Asked { error, under }) = asked.pop_front() {
        let Some(own) = place(&error) else { continue };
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
            NO_DEF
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
            call: refused_call(root, &error),
            at,
            around,
        };
        let tried = outcomes.entry(part).or_default();

        // The choice that gets furthest in the statement goes first, so that five calls in a row
        // take five steps and not each combination of them.
        let start = under;
        let mut waiting: Vec<(usize, Choice)> = vec![(0, start.clone())];
        let mut seen: HashSet<Choice> = HashSet::from([start.clone()]);
        let mut readings = 0;
        let mut answered: HashSet<Range> = HashSet::new();
        let mut candidates: Vec<Candidate> = Vec::new();
        let mut found: Option<Candidate> = None;
        while let Some(next) = (0..waiting.len()).rev().max_by_key(|i| waiting[*i].0) {
            let (_, choice) = waiting.remove(next);
            readings += 1;
            if readings > MOST_READINGS {
                candidates.clear();
                break;
            }
            let index = tried
                .iter()
                .position(|(c, _)| *c == choice)
                .unwrap_or_else(|| {
                    let first = tried.first().map(|(_, outcome)| outcome);
                    let outcome = read(root, part, &choice, variables, first, type_check);
                    tried.push((choice.clone(), outcome));
                    tried.len() - 1
                });
            let outcome = &tried[index].1;
            let from = tried.iter().find(|(c, _)| *c == start);
            let from = from.map_or(outcome, |(_, o)| o);
            if outcome.exhausted {
                continue;
            }
            let here = &outcome.calls;
            answered.extend(calls.difference(here));
            let reached = here
                .iter()
                .filter(|c| meets(**c, refusal.around))
                .map(|c| c.end)
                .min()
                .unwrap_or(usize::MAX);
            // The refused call has a result for each member of its argument, and one of them has
            // to fit what the code does with it.
            let own = outcome.parted.iter().find(|p| p.range == refusal.own.0);
            if let Some(own) = own {
                let mut other = choice.clone();
                *other.entry(own.key.clone()).or_insert(0) += 1;
                if seen.insert(other.clone()) {
                    waiting.push((reached, other));
                }
            }
            let verdict = if own.is_some_and(|p| !p.settled) {
                Verdict::Wrong
            } else {
                refusal.verdict(outcome, &choice, from, fits)
            };
            if let Verdict::Right(mut beside) = verdict
                && agrees(outcome, variables, &refusal.reach, source, fits)
            {
                beside
                    .apart
                    .retain(|e| !is_answered(root, tried, e, &outcome.met));
                let whole =
                    beside.known.is_empty() && beside.with.is_empty() && beside.apart.is_empty();
                let one = Candidate {
                    choice: choice.clone(),
                    beside,
                };
                if whole {
                    found = Some(one);
                    break;
                }
                candidates.push(one);
            }
            let mut texts: Vec<&Chosen> = Vec::new();
            for one in &outcome.chosen {
                if !one.last
                    && refusal.reach.iter().any(|r| within(one.range, *r))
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
                    waiting.push((reached, other));
                }
            }
        }
        // The furthest of the choices that make the call right and bring a refusal that no other
        // choice answers.
        let best = found.or_else(|| {
            candidates
                .into_iter()
                .filter_map(|mut c| {
                    let outcome = &tried.iter().find(|(t, _)| *t == c.choice)?.1;
                    let met = &outcome.met;
                    if c.beside.known.iter().any(|p| answered.contains(p))
                        || c.beside
                            .with
                            .iter()
                            .any(|e| {
                                (!matches!(e.kind, Kind::NoMethod { .. })
                                    || sure(e, outcome, fits))
                                    && is_answered(root, tried, e, met)
                            })
                    {
                        return None;
                    }
                    c.beside.apart.retain(|e| !is_answered(root, tried, e, met));
                    Some(c)
                })
                .max_by_key(|c| {
                    let brings = c.beside.with.iter().chain(&c.beside.apart);
                    let count = brings.clone().count();
                    let start = brings.filter_map(|e| e.location).map(|l| l.start).min();
                    (start.unwrap_or(usize::MAX), std::cmp::Reverse(count))
                })
        });
        let Some(best) = best else {
            if !first.contains(&refusal.own) {
                brought.push(error);
                settled.take(refusal.reach, start, &variables.versions);
            }
            continue;
        };
        settled.take(refusal.reach, best.choice.clone(), &variables.versions);
        dropped.insert(refusal.own);
        let outcome = tried.iter().find(|(c, _)| *c == best.choice);
        for e in best.beside.with.into_iter().chain(best.beside.apart) {
            if !outcome.is_some_and(|(_, o)| sure(&e, o, fits))
                || !place(&e).is_some_and(|p| seen_places.insert(p))
            {
                continue;
            }
            if by_choice(&e.kind) {
                asked.push_back(Asked {
                    error: e,
                    under: best.choice.clone(),
                });
            } else {
                brought.push(e);
            }
        }
    }
    // A def may use one value as a list on one path and as one row on the other. A choice that
    // refuses the other path, where nothing is reported, gives no types.
    settled.choices.retain(|(_, choice)| {
        !outcomes
            .values()
            .flatten()
            .filter(|(c, _)| c == choice)
            .any(|(_, o)| {
                o.errors.iter().any(|e| {
                    by_choice(&e.kind)
                        && place(e).is_some_and(|p| !seen_places.contains(&p))
                        && sure(e, o, fits)
                })
            })
    });
    errors.retain(|e| !place(e).is_some_and(|p| dropped.contains(&p)));
    if !brought.is_empty() {
        errors.extend(brought);
        errors.sort_by_key(|e| e.location.map(|l| l.start));
    }
    settled
}

/// Whether some typing has nothing against a call that another one refuses.
fn is_answered(root: &Node, tried: &[(Choice, Outcome)], error: &RubyDiagnostic, by: &Met) -> bool {
    tried
        .iter()
        .any(|(_, o)| !o.exhausted && answers(root, o, error, by))
}

/// Types a part of the file under a choice.
fn read(
    root: &Node,
    part: Range,
    choice: &Choice,
    variables: &Variables,
    first: Option<&Outcome>,
    type_check: &mut dyn FnMut() -> Vec<RubyDiagnostic>,
) -> Outcome {
    // An overload can change the type of a call without changing which
    // calls are reachable or which arguments have a known type. Share each
    // unchanged map with the first reading of this part of the file.
    fn shared<T: Eq>(value: T, first: Option<&Rc<T>>) -> Rc<T> {
        match first {
            Some(map) if **map == value => Rc::clone(map),
            _ => Rc::new(value),
        }
    }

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
        calls: errors
            .iter()
            .filter(|e| against(&e.kind))
            .filter_map(|e| refused_call(root, e))
            .collect(),
        errors,
        exhausted: r.exhausted,
        chosen: r.chosen,
        wanted: r.wanted.into_iter().collect(),
        met: shared(r.met, first.map(|o| &o.met)),
        ran: shared(r.ran, first.map(|o| &o.ran)),
        nil_passed: r.nil_passed,
        exits: r.exits,
        lacking: r.lacking,
        parted: r.parted,
    }
}

impl Settled {
    fn take(&mut self, reach: Vec<Range>, choice: Choice, versions: &HashMap<Range, Vec<usize>>) {
        self.choices.push((reach, choice));
        self.versions
            .extend(versions.iter().map(|(r, v)| (*r, v.clone())));
    }

    /// Whether every call takes the overload that it takes without the flag.
    pub(crate) fn is_empty(&self) -> bool {
        self.choices.iter().all(|(_, c)| c.is_empty())
    }

    /// Takes the words of the settled typing for each refusal that it has too, since the document
    /// says of the calls what that typing says.
    pub(crate) fn reword(errors: &mut [RubyDiagnostic], typed: &[RubyDiagnostic]) {
        let said: HashMap<Place, &RubyDiagnostic> =
            typed.iter().filter_map(|e| Some((place(e)?, e))).collect();
        for error in errors {
            if let Some(own) = place(error).and_then(|p| said.get(&p)) {
                *error = (*own).clone();
            }
        }
    }

    /// Runs a typing in which each call takes the overload that is settled for it.
    pub(crate) fn typing<T>(self: &Rc<Self>, f: impl FnOnce() -> T) -> T {
        // A panic ends the typing of the file, and the next file starts with no choice.
        struct Over;
        impl Drop for Over {
            fn drop(&mut self) {
                SETTLED.with(|s| *s.borrow_mut() = None);
            }
        }
        let _over = Over;
        SETTLED.with(|s| *s.borrow_mut() = Some(Rc::clone(self)));
        f()
    }

    /// A choice counts only for the calls whose value reaches its refusal. One def may handle a list
    /// on one path and one row on the other, and a refusal of the row stands on the types of the
    /// first typing, which a tool that knows more of the refused call reads.
    fn passed(&self, range: Range, method: &Entry, source: &[u8]) -> usize {
        let key = key(range, method, source, &self.versions);
        self.choices
            .iter()
            .filter(|(places, _)| places.iter().any(|p| within(range, *p)))
            .find_map(|(_, choice)| choice.get(&key).copied())
            .unwrap_or(0)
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
        // Repeating the same demand only needs one comparison. Still ask
        // fits for the pair, even if both types have the same spelling.
        if types.len() > 2 && types[1..].iter().all(|ty| *ty == types[0]) {
            return fits(types[0], types[1]);
        }
        types
            .iter()
            .enumerate()
            .all(|(i, a)| types[i + 1..].iter().all(|b| fits(a, b)))
    })
}
