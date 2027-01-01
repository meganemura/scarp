//! Keep the values seen by construction for JSON. Only saved typings contribute,
//! so trying a different overload cannot leave a second answer behind.
use crate::construction::TypeConstruction;
use crate::diagnostic::Position;
use crate::hashed::HashSet;
use crate::json_output::{optional, string};
use crate::method_name::MethodName;
use crate::rbs::ast::{Function, Member, MethodType, Type};
use crate::rbs::types::free_variables;
use crate::ruby::ast::{Node, Range, Value};
use crate::type_inference::method_call::CallKind;
use crate::types::Factory;
use crate::types::Ty;
use crate::types::ty::NameKind;
use crate::typing::Typing;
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
    Local(String),
    /// The value a block ends with, by the name of the call it is
    /// given to.
    Block(String),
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
    loose: Loose,
}

/// What makes a value's type hold for part of its values only. A reader
/// that writes types exact or not at all needs both, and the type alone
/// does not say them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Loose {
    /// A call in the value took one of several overloads by an untyped
    /// argument: the checker takes the first overload that fits untyped,
    /// so `Array(x)` gives the `[]` of `Array(nil)`.
    chosen_by_untyped: bool,
    /// A branch the value can end with is untyped: a join of untyped with
    /// another type keeps the other alone, so `if x then y end` with an
    /// untyped `y` gives `nil`.
    untyped_branch: bool,
}

impl Loose {
    fn of(c: &TypeConstruction, node: Option<&Node>) -> Loose {
        Loose {
            chosen_by_untyped: node.is_some_and(|n| chosen_value(c, n)),
            untyped_branch: node.is_some_and(|n| untyped_part(&c.typing, n)),
        }
    }
}

const LOCAL_SCOPES: [&str; 5] = ["def", "defs", "class", "module", "sclass"];

fn lambda_block(node: &Node) -> bool {
    matches!(node.ty, "block" | "numblock" | "itblock")
        && node.child_node(0).is_some_and(|call| {
            call.ty == "lambda"
                || (call.ty == "send"
                    && matches!(call.children.first(), Some(Value::Nil))
                    && call.children.get(1).and_then(Value::sym) == Some("lambda"))
        })
}

fn untyped_value(typing: &Typing, node: &Node) -> bool {
    typing
        .type_of(node)
        .is_ok_and(|t| t.to_string() == "untyped")
}

pub(crate) fn untyped_argument(typing: &Typing, node: &Node) -> bool {
    if crate::fixes::enabled() && crate::fixes::argument_shapes::uncertain(node) {
        return true;
    }
    match node.ty {
        "hash" | "kwargs" => node.children.iter().filter_map(Value::node).any(|pair| {
            pair.ty == "pair" && pair.child_node(1).is_some_and(|v| untyped_value(typing, v))
        }),
        "splat" | "block_pass" | "kwsplat" => {
            node.child_node(0).is_some_and(|v| untyped_value(typing, v))
        }
        _ => untyped_value(typing, node),
    }
}

/// Whether the value the node ends with may come from a call that took an
/// overload by an untyped argument. A statement whose value nobody takes
/// says nothing of it, but for the ways through the code its conditions
/// close and the locals it writes: `Array(x)` on a line of its own leaves
/// the last line alone.
fn chosen_value(c: &TypeConstruction, node: &Node) -> bool {
    Choices {
        c,
        locals: chosen_locals(c, node),
    }
    .value(node)
}

/// The locals that such a call may give a value, whichever way through the
/// node runs: each one written, or changed by a call on it with an argument,
/// in a statement with such a call or with a read of such a local.
fn chosen_locals<'n>(c: &TypeConstruction, node: &'n Node) -> HashSet<&'n str> {
    let mut parts = Vec::new();
    statements(node, &mut parts);
    let mut parts: Vec<(&Node, HashSet<&str>)> = parts
        .into_iter()
        .map(|part| {
            let mut names = HashSet::default();
            if !crate::exact_joins::enabled() || !array_query(c, part) {
                changed_locals(part, &mut names);
            }
            (part, names)
        })
        .filter(|(_, names)| !names.is_empty())
        .collect();
    let mut found = HashSet::default();
    loop {
        let (more, rest): (Vec<_>, Vec<_>) = parts
            .into_iter()
            .partition(|(part, _)| reads(part, &found) || chosen_by_untyped(c, part, None));
        if more.is_empty() {
            return found;
        }
        found.extend(more.into_iter().flat_map(|(_, names)| names));
        parts = rest;
    }
}

/// The statements and the conditions that the node runs one after another.
fn statements<'n>(node: &'n Node, found: &mut Vec<&'n Node>) {
    match node.ty {
        "begin" | "kwbegin" | "if" | "rescue" | "resbody" | "ensure" => node
            .children
            .iter()
            .filter_map(Value::node)
            .for_each(|n| statements(n, found)),
        _ => found.push(node),
    }
}

/// A symbol lookup used in an array predicate runs before Array chooses
/// its overload. Nothing here passes the choice back to the indexed local.
/// Check the whole expression: Array can return the very array it was
/// given, so even a later push on the result can change the indexed value.
fn array_query(c: &TypeConstruction, node: &Node) -> bool {
    let calls = |n: &Node, name: &str| {
        n.ty == "send"
            && n.children.get(1).and_then(Value::sym) == name.split_once('#').map(|(_, method)| method)
            && c.typing.call_of(n).is_ok_and(|call| {
                matches!(&call.kind, CallKind::Typed { method_decls, .. }
                    if method_decls.len() == 1 && method_decls[0].method_name.to_string() == name)
            })
    };
    if node.children.len() != 2 || !calls(node, "::Array#any?") {
        return false;
    }
    let Some(mut value) = node.child_node(0) else {
        return false;
    };
    if value.ty == "begin" && value.children.len() == 1 {
        let Some(inner) = value.child_node(0) else {
            return false;
        };
        value = inner;
    }
    if value.children.len() == 3 && calls(value, "::Array#-") {
        let Some(keys) = value.child_node(2) else {
            return false;
        };
        if keys.ty != "array"
            || !keys.children.iter().all(|k| k.node().is_some_and(|n| n.ty == "str"))
        {
            return false;
        }
        let Some(receiver) = value.child_node(0) else {
            return false;
        };
        value = receiver;
    }
    value.children.len() == 3
        && value.child_node(0).is_none()
        && calls(value, "::Kernel#Array")
        && value.child_node(2).is_some_and(symbol_index)
}

fn symbol_index(node: &Node) -> bool {
    node.ty == "send"
        && node.children.len() == 3
        && node.children[1].sym() == Some("[]")
        && node.child_node(0).is_some_and(|r| r.ty == "lvar")
        && node.child_node(2).is_some_and(|k| k.ty == "sym")
}

fn changed_locals<'n>(node: &'n Node, names: &mut HashSet<&'n str>) {
    let changed = match node.ty {
        "lvasgn" => Some(node),
        "send" | "csend" if node.children.len() > 2 => {
            node.child_node(0).filter(|n| n.ty == "lvar")
        }
        _ => None,
    };
    names.extend(changed.and_then(|n| n.children.first().and_then(Value::sym)));
    node.children
        .iter()
        .filter_map(Value::node)
        .for_each(|n| changed_locals(n, names));
}

fn reads(node: &Node, names: &HashSet<&str>) -> bool {
    !names.is_empty()
        && (node.ty == "lvar"
            && node
                .children
                .first()
                .and_then(Value::sym)
                .is_some_and(|name| names.contains(name))
            || node
                .children
                .iter()
                .filter_map(Value::node)
                .any(|n| reads(n, names)))
}

struct Choices<'x, 'n, 'c, 'a> {
    c: &'x TypeConstruction<'c, 'a>,
    locals: HashSet<&'n str>,
}

impl Choices<'_, '_, '_, '_> {
    fn value(&self, node: &Node) -> bool {
        let children: Vec<&Node> = node.children.iter().filter_map(Value::node).collect();
        match node.ty {
            "begin" | "kwbegin" => children.split_last().is_some_and(|(last, before)| {
                before.iter().any(|n| self.closes_way(n)) || self.value(last)
            }),
            "if" => {
                children.first().is_some_and(|n| self.settles_way(n))
                    || children.iter().skip(1).any(|n| self.value(n))
            }
            "rescue" => children.iter().any(|n| self.value(n)),
            "resbody" => node.child_node(2).is_some_and(|n| self.value(n)),
            "ensure" => {
                children.first().is_some_and(|n| self.value(n))
                    || children.iter().skip(1).any(|n| self.closes_way(n))
            }
            _ => self.chosen(node),
        }
    }

    fn chosen(&self, node: &Node) -> bool {
        chosen_by_untyped(self.c, node, None) || reads(node, &self.locals)
    }

    /// Whether a condition of a statement may be typed from such a call, so
    /// the checker may take a way that Ruby takes for one that never runs.
    fn closes_way(&self, node: &Node) -> bool {
        if LOCAL_SCOPES.contains(&node.ty) || lambda_block(node) {
            return false;
        }
        let decides = match node.ty {
            "if" | "and" | "or" | "while" | "until" => {
                node.child_node(0).is_some_and(|n| self.settles_way(n))
            }
            "while_post" | "until_post" | "case" | "case_match" | "rescue" | "for" => {
                self.chosen(node)
            }
            _ => false,
        };
        decides
            || node
                .children
                .iter()
                .filter_map(Value::node)
                .any(|n| self.closes_way(n))
    }

    /// Whether the type of a condition may say which way it goes while an
    /// untyped argument chose that type. A plain `bool` leaves both ways open.
    fn settles_way(&self, node: &Node) -> bool {
        match node.ty {
            "and" | "or" => node
                .children
                .iter()
                .filter_map(Value::node)
                .any(|n| self.settles_way(n)),
            "begin" if node.children.len() == 1 => {
                node.child_node(0).is_some_and(|n| self.settles_way(n))
            }
            _ => {
                self.chosen(node)
                    && !matches!(self.c.typing.type_of(node), Ok(Ty::Boolean | Ty::Any))
            }
        }
    }
}

/// Whether a call in the node, outside a nested def, class, or lambda,
/// has an untyped argument and reached a method whose overloads that the
/// call's shape can reach return different types. Where they all return
/// one type, the checker's type holds whichever of them it took, as
/// `where(id: x)` gives the relation whichever overload takes the hash.
/// `block` is the block node that passes its block to the call, which is
/// where the checker keeps such a call.
fn chosen_by_untyped(c: &TypeConstruction, node: &Node, block: Option<&Node>) -> bool {
    if LOCAL_SCOPES.contains(&node.ty) || lambda_block(node) {
        return false;
    }
    let children = || node.children.iter().filter_map(Value::node);
    if matches!(node.ty, "block" | "numblock" | "itblock") {
        return node
            .child_node(0)
            .is_some_and(|call| chosen_by_untyped(c, call, Some(node)))
            || children().skip(1).any(|n| chosen_by_untyped(c, n, None));
    }
    let typing = &c.typing;
    if matches!(node.ty, "send" | "csend" | "super")
        && node
            .children
            .iter()
            .skip(arguments_from(node))
            .filter_map(Value::node)
            .any(|a| untyped_argument(typing, a))
        && let Ok(call) = typing.call_of(block.unwrap_or(node))
        && let CallKind::Typed { method_decls, .. }
        | CallKind::Special { method_decls, .. }
        | CallKind::Error { method_decls, .. } = &call.kind
    {
        let shape = Shape::of(node, block.is_some());
        // `new` is written as an `initialize` that returns void: only the
        // method the checker makes of it names what the class is made of.
        if crate::fixes::enabled()
            && method_decls
                .iter()
                .any(|d| Overload::of(c.factory(), d.method_type(), 0).filled_by_splat(&shape))
        {
            return true;
        }
        if method_decls
            .iter()
            .any(|d| match d.method_def.member.member() {
                Member::MethodDefinition {
                    overloads,
                    overloading,
                    ..
                } => {
                    // With --with-fixes, a `| ...` member is read as
                    // the whole method (fixes::whole_overloads, Scarp's own reading
                    // beyond Steep); where that cannot be read, as
                    // disagreeing. Without it, by its own overloads.
                    let overloads: Vec<Overload> = if *overloading && crate::fixes::enabled() {
                        match crate::fixes::whole_overloads::whole_method(c, &d.method_name) {
                            Some(types) => types
                                .iter()
                                .enumerate()
                                .map(|(i, t)| Overload::of(c.factory(), t, i))
                                .collect(),
                            None => return true,
                        }
                    } else {
                        overloads
                            .iter()
                            .enumerate()
                            .map(|(i, o)| Overload::of(c.factory(), &o.method_type, i))
                            .collect()
                    };
                    !agree(&overloads, &shape)
                }
                _ => false,
            })
        {
            return true;
        }
    }
    children().any(|n| chosen_by_untyped(c, n, None))
}

/// Where a call's arguments start: a `super` has no receiver and no name in
/// front of them. A bare `super` needs no weighing, since its type is the
/// union of what every overload returns.
fn arguments_from(node: &Node) -> usize {
    if node.ty == "super" { 0 } else { 2 }
}

/// What a call passes: positional arguments, with whether one is a splat
/// (so the count is only a floor), the keywords it names, whether it
/// splats a hash into keywords, and whether it passes a block.
struct Shape {
    positionals: usize,
    splat: bool,
    keywords: Vec<String>,
    keyword_splat: bool,
    block: Option<bool>,
}

impl Shape {
    fn of(node: &Node, block: bool) -> Shape {
        let arguments: Vec<&Node> = node
            .children
            .iter()
            .skip(arguments_from(node))
            .filter_map(Value::node)
            .collect();
        let pairs: Vec<&Node> = arguments
            .iter()
            .filter(|a| a.ty == "kwargs")
            .flat_map(|a| a.children.iter().filter_map(Value::node))
            .collect();
        let positional: Vec<&&Node> = arguments
            .iter()
            .filter(|a| a.ty != "kwargs" && a.ty != "block_pass")
            .collect();
        let literal_key = |pair: &Node| {
            pair.ty == "pair"
                && pair
                    .child_node(0)
                    .is_some_and(|k| matches!(k.ty, "sym" | "str"))
        };
        let fixed = crate::fixes::enabled();
        let forwarded = fixed && positional.iter().any(|a| a.ty == "forwarded_args");
        let spreads = positional
            .iter()
            .filter(|a| {
                a.ty == "splat" || (fixed && matches!(a.ty, "forwarded_restarg" | "forwarded_args"))
            })
            .count();
        let pass = arguments.iter().find(|a| a.ty == "block_pass");
        Shape {
            positionals: positional.len() - spreads,
            splat: spreads > 0,
            keywords: pairs
                .iter()
                .filter(|p| literal_key(p))
                .filter_map(|p| p.child_node(0)?.children.first().and_then(key_text))
                .collect(),
            keyword_splat: forwarded || pairs.iter().any(|p| !literal_key(p)),
            block: if forwarded
                || (fixed && pass.is_some_and(|p| crate::fixes::argument_shapes::uncertain(p)))
            {
                None
            } else {
                Some(block || pass.is_some())
            },
        }
    }
}

fn key_text(v: &Value) -> Option<String> {
    match v {
        Value::Str(bytes) => std::str::from_utf8(bytes).ok().map(str::to_string),
        _ => v.sym().map(str::to_string),
    }
}

/// One overload: its positional parameters, its keywords, whether it
/// takes any keywords and any positionals beyond the named ones (`?` and
/// `...` take everything), its block, and the type it returns.
struct Overload {
    required: usize,
    optional: usize,
    rest: bool,
    required_keywords: Vec<String>,
    optional_keywords: Vec<String>,
    rest_keywords: bool,
    /// None when it takes no block, else whether the block is required.
    block: Option<bool>,
    returns: String,
    any: bool,
    /// Whether a keyword the call does not name, or a positional past the
    /// ones it writes, takes a type parameter that the result is made of.
    keywords_fill: bool,
    positionals_fill: bool,
}

impl Overload {
    /// An overload with type parameters of its own returns what each call
    /// makes of them, so its text says nothing alone: it is written as
    /// returning a type no other overload can, and so disagrees with every
    /// other one.
    fn of(factory: &Factory, method_type: &MethodType, index: usize) -> Overload {
        let returns = if method_type.type_params.is_empty() {
            expanded_alias(factory, &factory.ty(method_type.func.return_type()), 0).to_string()
        } else {
            format!("<generic {index}>")
        };
        let block = method_type.block.as_ref().map(|b| b.required);
        let mut made_of = vec![];
        free_variables(method_type.func.return_type(), &mut made_of);
        made_of.retain(|v| method_type.type_params.iter().any(|p| p.name == *v));
        let fills = |t: &Type| {
            let mut named = vec![];
            free_variables(t, &mut named);
            named.iter().any(|v| made_of.contains(v))
        };
        match &method_type.func {
            Function::Typed { params, .. } => Overload {
                required: params.required.len() + params.trailing.len(),
                optional: params.optional.len(),
                rest: params.rest.is_some(),
                required_keywords: params
                    .required_keywords
                    .iter()
                    .map(|(k, _)| k.clone())
                    .collect(),
                optional_keywords: params
                    .optional_keywords
                    .iter()
                    .map(|(k, _)| k.clone())
                    .collect(),
                rest_keywords: params.rest_keywords.is_some(),
                block,
                returns,
                any: false,
                keywords_fill: params
                    .required_keywords
                    .iter()
                    .chain(&params.optional_keywords)
                    .map(|(_, p)| p)
                    .chain(params.rest_keywords.as_deref())
                    .any(|p| fills(&p.ty)),
                positionals_fill: params
                    .required
                    .iter()
                    .chain(&params.optional)
                    .chain(params.rest.as_deref())
                    .chain(&params.trailing)
                    .any(|p| fills(&p.ty)),
            },
            Function::Untyped { .. } => Overload {
                required: 0,
                optional: 0,
                rest: true,
                required_keywords: vec![],
                optional_keywords: vec![],
                rest_keywords: true,
                block,
                returns,
                any: true,
                keywords_fill: false,
                positionals_fill: false,
            },
        }
    }

    fn reachable(&self, call: &Shape) -> bool {
        if self.any {
            return true;
        }
        if (call.block == Some(true) && self.block.is_none())
            || (call.block == Some(false) && self.block == Some(true))
        {
            return false;
        }
        let takes_keywords = self.takes_keywords();
        let named = !call.keywords.is_empty() || call.keyword_splat;
        // Keywords to a method that takes none are one more positional, a
        // hash, as Ruby passes them.
        if crate::fixes::enabled()
            && !takes_keywords
            && call.keyword_splat
            && call.keywords.is_empty()
            && self.positionals_fit(call.positionals, call.splat)
        {
            return true;
        }
        let positionals = call.positionals + usize::from(named && !takes_keywords);
        if !self.positionals_fit(positionals, call.splat) {
            return false;
        }
        if !named {
            return self.required_keywords.is_empty();
        }
        if !takes_keywords || call.keyword_splat {
            return true;
        }
        let known =
            |k: &String| self.required_keywords.contains(k) || self.optional_keywords.contains(k);
        (self.rest_keywords || call.keywords.iter().all(known))
            && self
                .required_keywords
                .iter()
                .all(|k| call.keywords.contains(k))
    }

    /// Whether a `**` may give a type parameter of the result one more
    /// class: `first(1, **options)` on `[T] (T, ?or: T) -> T` is solved
    /// from the 1 alone. A method that takes no keywords gets the hash as a
    /// positional.
    fn filled_by_splat(&self, call: &Shape) -> bool {
        call.keyword_splat
            && if self.takes_keywords() {
                self.keywords_fill
            } else {
                self.positionals_fill
            }
    }

    fn takes_keywords(&self) -> bool {
        self.rest_keywords
            || !(self.required_keywords.is_empty() && self.optional_keywords.is_empty())
    }

    fn positionals_fit(&self, count: usize, splat: bool) -> bool {
        let most = self.required + self.optional;
        // A splat may pass any number from the count up.
        if splat {
            return self.rest || most >= count;
        }
        count >= self.required && (self.rest || count <= most)
    }
}

/// Whether every overload the call can reach returns the same type, and no
/// `**` of the call may change it.
/// Return types are compared as text, after aliases are written out;
/// never by subtyping.
fn agree(overloads: &[Overload], call: &Shape) -> bool {
    if crate::fixes::enabled()
        && overloads
            .iter()
            .any(|o| o.reachable(call) && o.filled_by_splat(call))
    {
        return false;
    }
    let mut returns: Vec<&str> = overloads
        .iter()
        .filter(|o| o.reachable(call))
        .map(|o| o.returns.as_str())
        .collect();
    returns.sort_unstable();
    returns.dedup();
    returns.len() <= 1
}

/// A type with every alias in it written out, so two overloads that name
/// one type by two names agree. A recursive alias is left as it is past a
/// few steps.
fn expanded_alias(factory: &Factory, t: &Ty, depth: usize) -> Ty {
    if depth > 8 {
        return t.clone();
    }
    if let Ty::Name {
        kind: NameKind::Alias,
        name,
        args,
    } = t
    {
        return match factory.unfold(name, args) {
            Some(e) => expanded_alias(factory, &e, depth + 1),
            None => t.clone(),
        };
    }
    t.map_type(&mut |c| expanded_alias(factory, c, depth + 1))
}

/// Whether a value the node can end with is untyped.
fn untyped_part(typing: &Typing, node: &Node) -> bool {
    let c = &node.children;
    let parts: &[Value] = match node.ty {
        "if" | "case" | "case_match" => c.get(1..).unwrap_or_default(),
        "when" | "in_pattern" | "begin" | "kwbegin" => {
            c.len().checked_sub(1).map_or(&[], |i| &c[i..])
        }
        "or" | "and" | "rescue" => c,
        "resbody" => c.get(2..3).unwrap_or_default(),
        "ensure" => c.get(..1).unwrap_or_default(),
        // A write gives the value written.
        "ivasgn" | "lvasgn" | "gvasgn" | "cvasgn" => c.get(1..2).unwrap_or_default(),
        // `@x ||= y` is typed as y, which a join then drops if untyped.
        "or_asgn" | "and_asgn" => c.get(1..2).unwrap_or_default(),
        _ => return untyped_value(typing, node) || read_from_lossy_hash(typing, node),
    };
    parts
        .iter()
        .filter_map(Value::node)
        .any(|p| untyped_part(typing, p))
}

/// Whether a hash literal holds a key, a value, or a `**` the checker did
/// not type where its own type names a part it did type. Steep's type of
/// such a literal joins only the typed ones: `{ "a" => 1, "b" => x }` with
/// an untyped `x` gives `::Hash[::String, ::Integer]`, so a value read from
/// it leaves out what `x` can be. Where the joined part is untyped itself,
/// as the values of `{ a: x }` in `::Hash[::Symbol, untyped]`, nothing was
/// left out. A literal of another type, such as a record, is held to every
/// element.
fn lossy_hash(typing: &Typing, node: &Node) -> bool {
    // An element that ends with an untyped branch, as `x ? x : 2`, is
    // typed from its typed branch alone, so it counts as untyped too.
    let unread = |n: &Node| {
        typing
            .type_of(n)
            .map_or(true, |t| t.to_string() == "untyped")
            || untyped_part(typing, n)
    };
    let (key, value) = hash_parts(typing, node);
    node.children
        .iter()
        .filter_map(Value::node)
        .any(|element| match element.ty {
            "pair" => {
                (key && element.child_node(0).is_some_and(unread))
                    || (value && element.child_node(1).is_some_and(unread))
            }
            "kwsplat" => (key || value) && element.child_node(0).is_some_and(unread),
            _ => false,
        })
}

/// Whether the key and the value of a hash literal's own type are typed:
/// both false where the literal is `::Hash[untyped, untyped]` or untyped,
/// both true where it is not a `::Hash` at all.
fn hash_parts(typing: &Typing, node: &Node) -> (bool, bool) {
    match typing.type_of(node) {
        Ok(Ty::Any) => (false, false),
        Ok(Ty::Name {
            kind: NameKind::Instance,
            name,
            args,
        }) if name.to_string() == "::Hash" && args.len() == 2 => {
            (!matches!(args[0], Ty::Any), !matches!(args[1], Ty::Any))
        }
        _ => (true, true),
    }
}

/// Whether a value is read from a hash literal that left out an untyped
/// element: the literal itself, or a call on such a value, as `h["b"]`.
fn read_from_lossy_hash(typing: &Typing, node: &Node) -> bool {
    match node.ty {
        "hash" => lossy_hash(typing, node),
        "send" | "csend" => node
            .child_node(0)
            .is_some_and(|r| read_from_lossy_hash(typing, r)),
        "begin" | "kwbegin" => node
            .children
            .last()
            .and_then(Value::node)
            .is_some_and(|n| read_from_lossy_hash(typing, n)),
        _ => false,
    }
}

fn record(c: &TypeConstruction, node: &Node, kind: Kind, ty: String, loose: Loose) {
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
        loose,
    });
}

pub fn write(c: &TypeConstruction, node: &Node, name: &str, ty: &Ty) {
    if enabled() {
        let loose = Loose::of(c, node.child_node(1));
        record(c, node, Kind::Write(name.into()), ty.to_string(), loose)
    }
}
/// A write of a local with a value, as `x = v`, or `x += v` read as
/// `x = x + v`: the type of the value. sigfactory reads these to say when
/// Steep's type of a local holds past a write in a block or a loop, which
/// Steep does not join into the local's type. `x ||= v` holds no value
/// node of its own and is left out, but with `--exact-joins`, which reads it
/// as `x = x || v`.
pub fn local(c: &TypeConstruction, node: &Node, name: &str, ty: &Ty) {
    if enabled()
        && let Some(value) = node.child_node(1)
    {
        record(
            c,
            node,
            Kind::Local(name.into()),
            ty.to_string(),
            Loose::of(c, Some(value)),
        )
    }
}
// A return inside a lambda leaves the lambda. A regular block keeps the outer method.
pub fn lambda(c: &TypeConstruction, node: &Node) {
    if enabled() {
        record(c, node, Kind::Lambda, String::new(), Loose::default())
    }
}
/// `values` holds the returned values as its children: the return itself,
/// or for `return a, b` the array the checker made of them. Such a return
/// is written as the tuple of its values, the type of what it returns.
pub fn returned(c: &TypeConstruction, node: &Node, values: &Node, ty: &Ty) {
    if enabled() {
        let values: Vec<&Node> = values.children.iter().filter_map(Value::node).collect();
        let ty = if values.len() > 1 {
            let types: Vec<String> = values
                .iter()
                .map(|v| c.typing.type_of(v).unwrap_or(Ty::Any).to_string())
                .collect();
            format!("[{}]", types.join(", "))
        } else {
            ty.to_string()
        };
        let loose = values.iter().fold(Loose::default(), |all, v| {
            let one = Loose::of(c, Some(v));
            Loose {
                chosen_by_untyped: all.chosen_by_untyped || one.chosen_by_untyped,
                untyped_branch: all.untyped_branch || one.untyped_branch,
            }
        });
        record(c, node, Kind::Return, ty, loose)
    }
}
/// Code that the checker takes as untyped without a look inside, as the
/// branches of a `case ... in`: Steep has no rule for the node. The code runs
/// all the same, so each exit and each write there is a row with no type.
/// Without the rows, a reader of the document takes the exits it sees for all
/// of them. A class in there has a name that nothing resolved, so it is left
/// out.
pub fn unread(c: &TypeConstruction, node: &Node) {
    if !enabled() {
        return;
    }
    // Each node, whether a return there leaves the method, and the def in
    // there that holds it.
    let mut pending = vec![(node, true, None::<(String, bool)>)];
    while let Some((node, leaves, def)) = pending.pop() {
        let (mut inner_leaves, mut inner_def) = (leaves, def.clone());
        let kind = match node.ty {
            "class" | "module" | "sclass" => continue,
            "def" | "defs" => {
                let at = usize::from(node.ty == "defs");
                let name = node.children.get(at).and_then(Value::sym);
                inner_leaves = true;
                inner_def = name.map(|name| (name.to_string(), node.ty == "defs"));
                Some(Kind::Body)
            }
            "return" if leaves => Some(Kind::Return),
            "ivasgn" => node
                .children
                .first()
                .and_then(Value::sym)
                .map(|name| Kind::Write(name.into())),
            "lvasgn" if node.child_node(1).is_some() => node
                .children
                .first()
                .and_then(Value::sym)
                .map(|name| Kind::Local(name.into())),
            "block" | "numblock" | "itblock" => {
                inner_leaves = leaves && !node.child_node(0).is_some_and(is_lambda);
                None
            }
            _ => None,
        };
        if let Some(kind) = kind
            && let Some(range) = node.expression()
            && !c
                .typing
                .observations()
                .iter()
                .any(|o| o.range == range && o.kind == kind)
        {
            record(c, node, kind, Ty::Any.to_string(), Loose::default());
            if let Some((method, singleton)) = &inner_def
                && let Some(last) = c.typing.observations().last_mut()
            {
                last.method = Some(method.as_str().into());
                last.singleton = *singleton;
            }
        }
        let inner = node.children.iter().filter_map(Value::node);
        pending.extend(inner.map(|n| (n, inner_leaves, inner_def.clone())));
    }
}

/// `->` and `lambda`, whose block a `return` leaves in place of the method.
fn is_lambda(call: &Node) -> bool {
    call.ty == "lambda"
        || (call.ty == "send"
            && matches!(call.children.first(), Some(Value::Nil))
            && call.children.get(1).and_then(Value::sym) == Some("lambda"))
}

pub fn body(c: &TypeConstruction, node: &Node, body: Option<&Node>) {
    if enabled() && c.method_context().is_some_and(|m| m.method.is_some()) {
        // The checker keeps no type for `@x ||= v` as a whole. Its value is
        // the variable's after the write, the type of the write it makes.
        let value = body.map(|n| match n.child_node(0) {
            Some(target)
                if matches!(n.ty, "or_asgn" | "and_asgn")
                    && matches!(target.ty, "lvasgn" | "ivasgn" | "gvasgn") =>
            {
                target
            }
            _ => n,
        });
        let ty = value.map_or(Ty::Nil, |n| c.typing.type_of(n).unwrap_or(Ty::Any));
        record(c, node, Kind::Body, ty.to_string(), Loose::of(c, value))
    }
}

/// The value a block given to a call with no receiver ends with, as
/// `let(:user) { create(:user) }`: sigfactory reads it where a library
/// makes a method of such a block, and the method returns that value.
pub fn block(c: &TypeConstruction, node: &Node, body: &Node, ty: &Ty) {
    if !enabled() || node.ty != "block" {
        return;
    }
    let Some(call) = node.child_node(0) else {
        return;
    };
    if call.ty != "send" || !matches!(call.children.first(), Some(Value::Nil)) {
        return;
    }
    let Some(name) = call.children.get(1).and_then(Value::sym) else {
        return;
    };
    record(
        c,
        node,
        Kind::Block(name.into()),
        ty.to_string(),
        Loose::of(c, Some(body)),
    )
}

pub fn append(out: &mut String, items: &[Observation]) {
    if !enabled() {
        return;
    }
    let mut ordered: Vec<_> = items.iter().collect();
    ordered.sort_by_key(|o| (o.range, &o.kind));
    ordered.dedup_by_key(|o| (o.range, &o.kind));
    let mut returns = crate::hashed::HashMap::<Range, Vec<&Observation>>::default();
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
                    returns.entry(b.range).or_default().push(o)
                }
            }
            _ => {}
        }
    }
    for key in ["results", "assignments", "locals", "blocks"] {
        out.push_str(&format!(",\"{key}\":["));
        let mut first = true;
        for o in &ordered {
            let listed = matches!(
                (key, &o.kind),
                ("results", Kind::Body)
                    | ("assignments", Kind::Write(_))
                    | ("locals", Kind::Local(_))
                    | ("blocks", Kind::Block(_))
            );
            if !listed {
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
            if let Kind::Block(name) = &o.kind {
                out.push_str("\"call_name\":");
                string(out, name);
                out.push_str(",\"body_type\":");
                string(out, &o.ty);
                loose(out, o.loose);
            } else if let Kind::Write(name) | Kind::Local(name) = &o.kind {
                out.push_str("\"name\":");
                string(out, name);
                out.push_str(",\"type\":");
                string(out, &o.ty);
                loose(out, o.loose);
            } else {
                out.push_str("\"body_type\":");
                string(out, &o.ty);
                loose(out, o.loose);
                out.push_str(",\"returns\":[");
                for (i, r) in returns.get(&o.range).into_iter().flatten().enumerate() {
                    if i > 0 {
                        out.push(',')
                    }
                    out.push_str("{\"type\":");
                    string(out, &r.ty);
                    loose(out, r.loose);
                    out.push('}');
                }
                out.push(']');
            }
            out.push('}');
        }
        out.push(']');
    }
}

// Written only when it holds, as `built` is in a call.
fn loose(out: &mut String, loose: Loose) {
    if loose.chosen_by_untyped {
        out.push_str(",\"chosen_by_untyped\":true");
    }
    if loose.untyped_branch {
        out.push_str(",\"untyped_branch\":true");
    }
}
