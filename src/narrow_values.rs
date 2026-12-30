//! What a read of a value written in the code gives, for a check that reports more than Steep.
//!
//! Steep types `RATES[:lwo]` from the signature of `Hash#[]`, so a misspelled key of a constant
//! table gives an `Integer` like any other. The table is in the text, though: `RATES = { low: 1 }`
//! with a `freeze` holds no other key for as long as the program runs. With `FLAG`, a read that
//! gives nil for sure is typed as nil where a method is called on it, and the ordinary rule for a
//! method that nil lacks reports it. A division of an Integer by the literal 0 is reported too.
//!
//! The same reading takes away what the signature adds to a value in sight. `["x", 3]` is a list of
//! `String | Integer`, and `"#{name}!"[0]` may be nil by the signature of `String#[]`. Where the text
//! shows one class for what a read gives, and a method is called on it or an operator takes it, the
//! read has that class. It never gives a class that the checker's own type leaves out.
//!
//! A read is sure only where nothing can change the value in between. That holds for
//! - a literal that is read where it stands,
//! - a frozen literal of a constant that the class or module around the read writes in its own body,
//!   where no other text of the project spells a write of the name, and
//! - a literal of a local that the method writes once and only reads (`READS`).
//!
//! `freeze` holds the list or the table and not what lies in it. So a list, a hash, or a string that
//! can change counts as unknown inside a constant or a local. Every form that is not listed here is
//! unknown, and an unknown value changes nothing: add a form to what is known, never to what is not.
//!
//! It is a reading of the tree of one file, before the check of it, and gives the addresses of the
//! nodes. It asks no type and no signature.

use crate::hashed::{HashMap, HashSet};
use crate::ruby::ast::{Node, Value};
use std::cell::RefCell;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// The flag of `scarp check` that turns the reading on.
pub const FLAG: &str = "--narrow-values";

static ENABLED: AtomicBool = AtomicBool::new(false);

/// How many times the texts of the project spell a write of a constant, by its last name.
static WRITES: RwLock<Option<HashMap<Vec<u8>, usize>>> = RwLock::new(None);

thread_local! {
    static FOUND: RefCell<Found> = RefCell::new(Found::default());
}

/// Turns the reading on or off for one run.
pub(crate) fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed)
}

/// Whether the reading is on in this run.
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// The nodes of the file at hand, by address.
#[derive(Default)]
struct Found {
    nils: HashSet<usize>,
    classes: HashMap<usize, Class>,
    zeros: HashSet<usize>,
}

fn address(node: &Node) -> usize {
    node as *const Node as usize
}

/// Whether the node is a read that gives nil and a method is called on what it gives.
pub(crate) fn gives_nil(node: &Node) -> bool {
    enabled() && FOUND.with_borrow(|f| f.nils.contains(&address(node)))
}

/// The class of what the node gives, where a method is called on it or an operator takes it.
pub(crate) fn gives(node: &Node) -> Option<Class> {
    enabled()
        .then(|| FOUND.with_borrow(|f| f.classes.get(&address(node)).copied()))
        .flatten()
}

/// Whether the node is a call that divides by the literal 0 where nothing takes the error.
pub(crate) fn divides_by_zero(node: &Node) -> bool {
    enabled() && FOUND.with_borrow(|f| f.zeros.contains(&address(node)))
}

/// Reads a file ahead of its check. `text` is the text of the file.
pub(crate) fn read(root: Option<&Node>, text: &[u8]) {
    if !enabled() {
        return;
    }
    let mut reader = Reader {
        found: Found::default(),
        frozen_strings: frozen_strings(text),
        classes: Vec::new(),
        locals: vec![HashMap::default()],
    };
    if let Some(root) = root {
        reader.enter_scope(root);
        reader.visit(root, false);
    }
    FOUND.set(reader.found);
}

/// Counts the writes of constants over the texts of the project.
pub(crate) fn count_writes(texts: impl Iterator<Item = Vec<u8>>) {
    let mut counts = HashMap::default();
    for text in texts {
        spelled_writes(&text, &mut counts);
    }
    *WRITES.write().expect("the counts") = Some(counts);
}

/// The one write of the constant is the one the reader has in hand.
fn written_once(name: &str) -> bool {
    WRITES
        .read()
        .expect("the counts")
        .as_ref()
        .is_some_and(|counts| counts.get(name.as_bytes()) == Some(&1))
}

/// `# frozen_string_literal: true` in the comments at the top.
fn frozen_strings(text: &[u8]) -> bool {
    text.split(|b| *b == b'\n')
        .map(|line| line.trim_ascii())
        .take_while(|line| line.is_empty() || line.starts_with(b"#"))
        .any(|line| {
            let line = String::from_utf8_lossy(line).to_lowercase();
            line.replace('-', "_")
                .contains("frozen_string_literal: true")
        })
}

/// Adds each place of a text that may write a constant, or that spells its name as a symbol or at
/// an edge of a string, as `const_set` and `remove_const` take it. It reads letters and no syntax, so
/// it counts too many and never too few.
fn spelled_writes(text: &[u8], counts: &mut HashMap<Vec<u8>, usize>) {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
    let end_of = |mut at: usize| {
        while at < text.len() && word(text[at]) {
            at += 1;
        }
        at
    };
    let blank = |mut at: usize| {
        while at < text.len() && matches!(text[at], b' ' | b'\t') {
            at += 1;
        }
        at
    };
    let mut at = 0;
    while at < text.len() {
        if !word(text[at]) {
            at += 1;
            continue;
        }
        let (start, end) = (at, end_of(at));
        at = end;
        if !text[start].is_ascii_uppercase() {
            continue;
        }
        let before = start.checked_sub(1).map(|i| text[i]);
        let symbol = before == Some(b':') && start.checked_sub(2).map(|i| text[i]) != Some(b':');
        let line = text[..start]
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |i| i + 1);
        let hides = text[line..start]
            .trim_ascii_start()
            .starts_with(b"private_constant ");
        let quoted =
            matches!(before, Some(b'"' | b'\'')) || matches!(text.get(end), Some(b'"' | b'\''));
        // `A, B = 1, 2` writes each name of the list.
        let mut next = blank(end);
        while text.get(next) == Some(&b',') {
            let other = blank(next + 1);
            let stop = end_of(other);
            if stop == other {
                break;
            }
            next = blank(stop);
        }
        let rest = &text[next..];
        let assigned = rest.starts_with(b"||=")
            || rest.starts_with(b"&&=")
            || (rest.starts_with(b"=") && !matches!(rest.get(1), Some(b'=' | b'~' | b'>')));
        if assigned || quoted || (symbol && !hides) {
            *counts.entry(text[start..end].to_vec()).or_default() += 1;
        }
    }
}

/// A value whose equality with another one the text settles.
#[derive(Clone, Debug, PartialEq)]
enum Key {
    Nil,
    True,
    False,
    Int(String),
    Sym(String),
    Str(Vec<u8>),
}

/// A class whose objects a literal makes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Class {
    Integer,
    String,
    Symbol,
}

/// What the text shows of a value. `None` in place of one is a value that it does not show.
#[derive(Clone, Debug, PartialEq)]
enum Known {
    Key(Key),
    /// A String of at least so many characters.
    Text(usize),
    /// Some object of the class.
    Of(Class),
    /// An Integer from 0 up to, and without, the number.
    Below(usize),
    /// A Range that starts at the number, whatever its end.
    From(i64),
    List(Vec<Option<Known>>),
    /// The keys in their order; a later one replaces an earlier one that is the same.
    Table(Vec<(Key, Option<Known>)>),
}

use Known::{List, Table};

impl Known {
    fn class(&self) -> Option<Class> {
        match self {
            Known::Key(Key::Int(_)) | Known::Below(_) => Some(Class::Integer),
            Known::Key(Key::Str(_)) | Known::Text(_) => Some(Class::String),
            Known::Key(Key::Sym(_)) => Some(Class::Symbol),
            Known::Of(class) => Some(*class),
            _ => None,
        }
    }

    /// How many characters a String has at the least.
    fn characters(&self) -> Option<usize> {
        match self {
            Known::Key(Key::Str(text)) => Some(std::str::from_utf8(text).ok()?.chars().count()),
            Known::Text(size) => Some(*size),
            _ => None,
        }
    }
}

const NIL: Option<Known> = Some(Known::Key(Key::Nil));

/// The calls on a local that neither change its value nor give it back.
const READS: [&str; 26] = [
    "[]",
    "dig",
    "fetch",
    "values_at",
    "key?",
    "has_key?",
    "include?",
    "member?",
    "size",
    "length",
    "empty?",
    "any?",
    "none?",
    "keys",
    "values",
    "min",
    "max",
    "sum",
    "first",
    "last",
    "index",
    "find_index",
    "merge",
    "join",
    "at",
    "count",
];

/// The operators whose argument is read as the receiver is.
const OPERATORS: [&str; 10] = ["+", "-", "*", "/", "%", "<", ">", "<=", ">=", "<=>"];

/// The calls that give a block each element in turn as its first parameter, and give no element
/// back.
const EACH: [&str; 13] = [
    "map",
    "collect",
    "flat_map",
    "filter_map",
    "sum",
    "count",
    "all?",
    "any?",
    "none?",
    "one?",
    "find_index",
    "to_h",
    "to_set",
];

/// The same, where the elements come out again, so a block that is kept could see one changed.
const EACH_BACK: [&str; 14] = [
    "each",
    "each_with_index",
    "each_with_object",
    "select",
    "filter",
    "reject",
    "find",
    "detect",
    "sort_by",
    "min_by",
    "max_by",
    "group_by",
    "partition",
    "reverse_each",
];

/// The calls that give an Integer on any object that Ruby, a library, or a careful text defines them
/// for. `size` is none: a product may have the size "XL".
const COUNTS: [&str; 2] = ["to_i", "ord"];

/// The calls by which code reaches the locals of a method without spelling them.
const FRAMES: [&str; 5] = [
    "binding",
    "eval",
    "instance_eval",
    "class_eval",
    "local_variable_set",
];

struct Reader<'n> {
    found: Found,
    frozen_strings: bool,
    /// The constants that each class and module around the place writes in its own body, outermost
    /// first.
    classes: Vec<HashMap<&'n str, &'n Node>>,
    /// The locals of each method around the place that hold one literal.
    locals: Vec<HashMap<&'n str, Held<'n>>>,
}

/// What the one place that binds a local gives it.
#[derive(Clone, Copy)]
enum Held<'n> {
    Value(&'n Node),
    /// Each element of the list in turn.
    Element(&'n Node),
}

fn nodes(node: &Node) -> impl Iterator<Item = &Node> {
    node.children.iter().filter_map(Value::node)
}

/// A node that starts a set of locals of its own.
fn scope(node: &Node) -> bool {
    matches!(node.ty, "def" | "defs" | "class" | "module" | "sclass")
}

/// What stands under a type comment (`{ low: 1 }.freeze #: Hash[Symbol, Integer]`) or in
/// parentheses.
fn bare(node: &Node) -> &Node {
    match node.ty {
        "assertion" => node.child_node(0).map_or(node, bare),
        "begin" if node.children.len() == 1 => node.child_node(0).map_or(node, bare),
        _ => node,
    }
}

impl<'n> Reader<'n> {
    fn visit(&mut self, node: &'n Node, taken: bool) {
        match node.ty {
            "class" | "module" => {
                let body = node.children.last().and_then(Value::node);
                let mut constants = HashMap::default();
                for one in body.into_iter().flat_map(statements) {
                    if one.ty == "casgn"
                        && matches!(one.children[0], Value::Nil)
                        && let (Some(name), Some(value)) =
                            (one.children[1].sym(), one.child_node(2))
                    {
                        constants.insert(name, value);
                    }
                }
                self.classes.push(constants);
                self.in_scope(node, taken);
                self.classes.pop();
                return;
            }
            "def" | "defs" | "sclass" => {
                self.in_scope(node, false);
                return;
            }
            "rescue" => {
                for (i, child) in nodes(node).enumerate() {
                    self.visit(child, taken || i == 0);
                }
                return;
            }
            // A block may be one that asks for the error, as `assert_raises(ZeroDivisionError)`.
            "block" | "numblock" | "itblock" => {
                for child in nodes(node) {
                    self.visit(child, true);
                }
                return;
            }
            // It runs nothing.
            "defined?" => return,
            "send" => self.read_send(node, taken),
            _ => {}
        }
        for child in nodes(node) {
            self.visit(child, taken);
        }
    }

    fn in_scope(&mut self, node: &'n Node, taken: bool) {
        self.locals.push(HashMap::default());
        self.enter_scope(node);
        for child in nodes(node) {
            self.visit(child, taken);
        }
        self.locals.pop();
    }

    fn read_send(&mut self, node: &'n Node, taken: bool) {
        let Some(receiver) = node.child_node(0) else {
            return;
        };
        let name = node.children[1].sym().unwrap_or("");
        if matches!(name, "/" | "%" | "div" | "modulo" | "divmod")
            && node.children.len() == 3
            && node.child_node(2).is_some_and(zero)
            && !taken
        {
            self.found.zeros.insert(address(node));
        }
        self.read_value(receiver, true);
        if OPERATORS.contains(&name)
            && node.children.len() == 3
            && let Some(argument) = node.child_node(2)
        {
            self.read_value(argument, false);
        }
    }

    fn read_value(&mut self, node: &'n Node, called: bool) {
        if !matches!(node.ty, "send" | "block" | "numblock" | "itblock") {
            return;
        }
        let known = self.known(node, 0);
        if known == NIL {
            if called {
                self.found.nils.insert(address(node));
            }
        } else if let Some(class) = known.and_then(|v| v.class()) {
            self.found.classes.insert(address(node), class);
        }
    }

    /// Fills the locals of the scope that `node` starts: the names it writes once, with a value, and
    /// only reads.
    fn enter_scope(&mut self, node: &'n Node) {
        let mut uses = Uses::default();
        for child in nodes(node) {
            uses.count(child);
        }
        let known = if uses.open {
            HashMap::default()
        } else {
            let Uses {
                bound,
                other,
                values,
                ..
            } = uses;
            values
                .into_iter()
                .filter(|(name, _)| bound.get(name) == Some(&1) && !other.contains(name))
                .collect()
        };
        *self.locals.last_mut().expect("a scope") = known;
    }

    fn known(&self, node: &'n Node, depth: usize) -> Option<Known> {
        // A local may be written from itself, and a deep chain says nothing worth its time.
        if depth > 20 {
            return None;
        }
        let node = bare(node);
        if let Some(key) = key(node) {
            return Some(Known::Key(key));
        }
        match node.ty {
            "array" => nodes(node)
                .map(|e| (e.ty != "splat").then(|| self.known(e, depth + 1)))
                .collect::<Option<_>>()
                .map(List),
            "hash" | "kwargs" => {
                let mut pairs = Vec::new();
                for pair in nodes(node) {
                    if pair.ty != "pair" {
                        return None;
                    }
                    put(
                        &mut pairs,
                        key(pair.child_node(0)?)?,
                        self.known(pair.child_node(1)?, depth + 1),
                    );
                }
                Some(Table(pairs))
            }
            "lvar" => {
                let value = match *self.locals.last()?.get(node.children[0].sym()?)? {
                    Held::Value(value) => self.known(value, depth + 1)?,
                    Held::Element(list) => match self.known(list, depth + 1)? {
                        List(all) => all.into_iter().reduce(join)??,
                        _ => return None,
                    },
                };
                // No other name has the String itself, and what `READS` gives of it is a new one.
                if let Some(size) = value.characters() {
                    return Some(match value {
                        Known::Key(_) => value,
                        _ => Known::Text(size),
                    });
                }
                self.held(value)
            }
            "const" if matches!(node.children[0], Value::Nil) => {
                let name = node.children[1].sym()?;
                let value = bare(self.classes.iter().rev().find_map(|c| c.get(name))?);
                let frozen = value.ty == "send"
                    && value.children.len() == 2
                    && value.children[1].sym() == Some("freeze");
                if !frozen || !written_once(name) {
                    return None;
                }
                self.held(self.known(value.child_node(0)?, depth + 1)?)
            }
            "dstr" => Some(Known::Text(
                nodes(node)
                    .filter_map(|part| Known::Key(key(part)?).characters())
                    .sum(),
            )),
            "irange" | "erange" => match key(node.child_node(0)?)? {
                Key::Int(n) => Some(Known::From(n.parse().ok()?)),
                _ => None,
            },
            "send" => {
                let receiver = node.child_node(0)?;
                if let ("send", Some("%"), Some(Key::Int(n))) = (
                    bare(receiver).ty,
                    node.children[1].sym(),
                    node.child_node(2).and_then(key),
                ) && bare(receiver).children.len() == 2
                    && bare(receiver).children[1]
                        .sym()
                        .is_some_and(|m| COUNTS.contains(&m))
                {
                    return n.parse().ok().filter(|n| *n > 0).map(Known::Below);
                }
                let receiver = self.known(receiver, depth + 1)?;
                let arguments: Vec<Option<Known>> = nodes(node)
                    .skip(1)
                    .map(|a| self.known(a, depth + 1))
                    .collect();
                answer(receiver, node.children[1].sym()?, &arguments)
            }
            "block" | "numblock" | "itblock" => {
                let call = node
                    .child_node(0)
                    .filter(|c| c.ty == "send" && c.children.len() == 2)?;
                let empty = match self.known(call.child_node(0)?, depth + 1)? {
                    List(all) => all.is_empty(),
                    Table(all) => all.is_empty(),
                    _ => false,
                };
                // The block never runs, so it leaves nothing by a `break`.
                let name = call.children[1].sym()?;
                (empty
                    && matches!(
                        name,
                        "find"
                            | "detect"
                            | "max_by"
                            | "min_by"
                            | "max"
                            | "min"
                            | "reduce"
                            | "inject"
                    ))
                .then_some(Known::Key(Key::Nil))
            }
            _ => None,
        }
    }

    /// What a constant or a local shows of the value it holds: what can change in place is unknown.
    fn held(&self, value: Known) -> Option<Known> {
        let inside = |v: Option<Known>| {
            v.filter(|v| !matches!(v, List(_) | Table(_)))
                .map(|v| match v {
                    Known::Key(Key::Str(_)) if self.frozen_strings => v,
                    v if v.class() == Some(Class::String) => Known::Text(0),
                    v => v,
                })
        };
        match value {
            Known::Key(Key::Str(_)) if self.frozen_strings => Some(value),
            Known::Key(Key::Str(_)) | Known::Text(_) => Some(Known::Text(0)),
            Known::Key(_) | Known::Of(_) | Known::Below(_) | Known::From(_) => Some(value),
            List(all) => Some(List(all.into_iter().map(inside).collect())),
            Table(all) => Some(Table(
                all.into_iter().map(|(k, v)| (k, inside(v))).collect(),
            )),
        }
    }
}

/// The statements of a body.
fn statements(body: &Node) -> Vec<&Node> {
    if body.ty == "begin" {
        nodes(body).collect()
    } else {
        vec![body]
    }
}

fn zero(node: &Node) -> bool {
    node.ty == "int" && matches!(&node.children[0], Value::Int(n) if n == "0")
}

fn key(node: &Node) -> Option<Key> {
    match (node.ty, node.children.first()) {
        ("nil", _) => Some(Key::Nil),
        ("true", _) => Some(Key::True),
        ("false", _) => Some(Key::False),
        ("int", Some(Value::Int(n))) => Some(Key::Int(n.clone())),
        ("sym", Some(Value::Sym(s))) => Some(Key::Sym(s.clone())),
        ("str", Some(Value::Str(s))) => Some(Key::Str(s.clone())),
        _ => None,
    }
}

fn put(pairs: &mut Vec<(Key, Option<Known>)>, key: Key, value: Option<Known>) {
    match pairs.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = value,
        None => pairs.push((key, value)),
    }
}

/// The place a number names in a list of `size`, `None` where it is outside. The outer `None` is for
/// a value that is no number of the text.
fn place(index: &Option<Known>, size: usize) -> Option<Option<usize>> {
    let Some(Known::Key(Key::Int(n))) = index else {
        return None;
    };
    let n: i64 = n.parse().ok()?;
    let at = if n < 0 { n + size as i64 } else { n };
    Some(usize::try_from(at).ok().filter(|at| *at < size))
}

fn count(size: usize) -> Option<Known> {
    Some(Known::Key(Key::Int(size.to_string())))
}

/// What `receiver.name(*arguments)` gives.
fn answer(receiver: Known, name: &str, arguments: &[Option<Known>]) -> Option<Known> {
    match (receiver, name, arguments) {
        (List(all), "[]" | "at", [Some(Known::Below(size))]) if *size <= all.len() => {
            all.into_iter().take(*size).reduce(join)?
        }
        (List(all), "[]" | "at" | "slice", [index]) => match place(index, all.len())? {
            Some(at) => all[at].clone(),
            None => NIL,
        },
        (Table(all), "[]", [Some(Known::Key(key))]) => {
            match all.into_iter().find(|(k, _)| k == key) {
                Some((_, value)) => value,
                None => NIL,
            }
        }
        (text, "[]" | "slice", [index]) if text.characters().is_some() => {
            let size = text.characters()?;
            match index.as_ref()? {
                Known::Key(Key::Int(n)) if within(n.parse().ok()?, size) => Some(Known::Text(1)),
                Known::Key(Key::Int(_)) if matches!(text, Known::Key(_)) => NIL,
                Known::Below(n) if *n <= size => Some(Known::Text(1)),
                // The place right behind the last character gives "".
                Known::From(n) if within(*n, size) || *n == size as i64 => Some(Known::Text(0)),
                _ => None,
            }
        }
        (List(all), "size" | "length" | "count", []) => count(all.len()),
        (Table(all), "size" | "length" | "count", []) => count(all.len()),
        (Known::Key(Key::Str(text)), "size" | "length", []) => {
            count(std::str::from_utf8(&text).ok()?.chars().count())
        }
        (List(mut all), "first", []) if !all.is_empty() => all.swap_remove(0),
        (List(mut all), "last", []) if !all.is_empty() => all.pop()?,
        (receiver @ (List(_) | Table(_)), "dig", [first, rest @ ..]) => {
            let value = answer(receiver, "[]", std::slice::from_ref(first))?;
            if rest.is_empty() || value == Known::Key(Key::Nil) {
                Some(value)
            } else {
                answer(value, "dig", rest)
            }
        }
        (all @ (List(_) | Table(_)), "values_at", keys) => Some(List(
            keys.iter()
                .map(|key| answer(all.clone(), "[]", std::slice::from_ref(key)))
                .collect(),
        )),
        (List(all), "index" | "find_index", [Some(Known::Key(key))]) => all
            .iter()
            .all(|e| matches!(e, Some(Known::Key(k)) if k != key))
            .then_some(Known::Key(Key::Nil)),
        (Table(mut all), "merge", others) => {
            for other in others {
                let Some(Table(pairs)) = other else {
                    return None;
                };
                for (key, value) in pairs {
                    put(&mut all, key.clone(), value.clone());
                }
            }
            Some(Table(all))
        }
        (List(all), "first" | "last" | "max" | "min" | "sample" | "pop" | "shift", [])
            if all.is_empty() =>
        {
            NIL
        }
        (Table(all), "first" | "max" | "min" | "shift", []) if all.is_empty() => NIL,
        (List(all), "reduce" | "inject", [Some(Known::Key(Key::Sym(_)))]) if all.is_empty() => NIL,
        (value, "freeze", []) => Some(value),
        _ => None,
    }
}

/// What holds of both values.
fn join(one: Option<Known>, other: Option<Known>) -> Option<Known> {
    match (one?, other?) {
        (one, other) if one == other => Some(one),
        (Table(one), Table(other)) => {
            let missing: Vec<Key> = (one.iter())
                .map(|(k, _)| k)
                .filter(|k| !other.iter().any(|(o, _)| o == *k))
                .cloned()
                .collect();
            let mut pairs: Vec<(Key, Option<Known>)> = other
                .into_iter()
                .map(|(key, value)| {
                    let same = one.iter().find(|(k, _)| *k == key);
                    let value = same.and_then(|(_, v)| join(v.clone(), value));
                    (key, value)
                })
                .collect();
            pairs.extend(missing.into_iter().map(|key| (key, None)));
            Some(Table(pairs))
        }
        (one, other) => {
            let class = one.class().filter(|c| other.class() == Some(*c))?;
            Some(match (one.characters(), other.characters()) {
                (Some(one), Some(other)) => Known::Text(one.min(other)),
                _ => Known::Of(class),
            })
        }
    }
}

/// Whether a String of at least `size` characters has something at the place.
fn within(at: i64, size: usize) -> bool {
    let size = size as i64;
    (-size..size).contains(&at)
}

/// The list and the name of the parameter that holds each element of it, for a block that runs on
/// them.
fn element(node: &Node) -> Option<(&str, &Node)> {
    let call = node.child_node(0).filter(|c| c.ty == "send")?;
    let method = call.children[1].sym()?;
    let kept = || nodes(node).skip(1).any(holds_block);
    if !EACH.contains(&method) && (!EACH_BACK.contains(&method) || kept()) {
        return None;
    }
    let first = node.child_node(1)?.child_node(0)?;
    if !matches!(first.ty, "procarg0" | "arg") {
        return None;
    }
    Some((first.children.first()?.sym()?, call.child_node(0)?))
}

fn holds_block(node: &Node) -> bool {
    matches!(node.ty, "block" | "numblock" | "itblock") || nodes(node).any(holds_block)
}

/// What the code of one method does with its locals, by name.
#[derive(Default)]
struct Uses<'n> {
    /// How often a name is bound: a write, a parameter, a name in a pattern.
    bound: HashMap<&'n str, usize>,
    /// The names that some code may change or hand on.
    other: HashSet<&'n str>,
    values: HashMap<&'n str, Held<'n>>,
    /// Whether code may reach the locals without a word of their names.
    open: bool,
}

impl<'n> Uses<'n> {
    fn count(&mut self, node: &'n Node) {
        if scope(node) {
            // The constant of `class << row` and of `def row.name` is read in this scope.
            self.open |= matches!(node.ty, "sclass" | "defs");
            return;
        }
        let name = node.children.first().and_then(Value::sym);
        match node.ty {
            "lvasgn" => {
                if let Some(name) = name {
                    *self.bound.entry(name).or_default() += 1;
                    if let Some(value) = node.child_node(1) {
                        self.values.insert(name, Held::Value(value));
                    }
                }
            }
            "block" => {
                if let Some((name, list)) = element(node) {
                    self.values.insert(name, Held::Element(list));
                }
            }
            "match_with_lvasgn" => self.open = true,
            // `row[:a] ||= 1` holds `row[:a]` as a read.
            "op_asgn" | "or_asgn" | "and_asgn" => {
                self.other.extend(
                    node.child_node(0)
                        .and_then(|target| target.child_node(0))
                        .filter(|receiver| receiver.ty == "lvar")
                        .and_then(|receiver| receiver.children[0].sym()),
                );
            }
            "lvar" => {
                self.other.extend(name);
            }
            "send" | "csend" => {
                let method = node.children[1].sym().unwrap_or("");
                self.open |= FRAMES.contains(&method);
                let mut children = nodes(node);
                if let Some(receiver) = node.child_node(0) {
                    children.next();
                    if !(receiver.ty == "lvar" && READS.contains(&method)) {
                        self.count(receiver);
                    }
                }
                for child in children {
                    self.count(child);
                }
                return;
            }
            "match_var" | "arg" | "optarg" | "restarg" | "kwarg" | "kwoptarg" | "kwrestarg"
            | "blockarg" | "shadowarg" | "procarg0" => {
                if let Some(name) = name {
                    *self.bound.entry(name).or_default() += 1;
                }
            }
            _ => {}
        }
        for child in nodes(node) {
            self.count(child);
        }
    }
}
