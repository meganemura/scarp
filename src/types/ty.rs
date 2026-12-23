//! Steep's types (`Steep::AST::Types`): what each type is, how it prints,
//! when two are equal, and the operations every type answers (`subst`,
//! `free_variables`, `level`, `each_child`, `map_type`), with the
//! normalisation of `Union.build` and `Intersection.build`.
//!
//! The boundary: a type here holds names as they were written or resolved
//! upstream; nothing here looks a name up. What needs declarations goes
//! through `Hierarchy`.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};

use super::block::Block;
use super::function::Function;
use super::inspect;
use super::substitution::Substitution;
use crate::rbs::ast::TypeName;

/// The Ruby value of a literal type. An integer keeps its decimal digits,
/// so a literal wider than 64 bits prints as Ruby prints it.
///
/// The text is shared, as a type's lists are, which also keeps every `Ty` at 32 bytes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Lit {
    Integer(std::rc::Rc<str>),
    String(std::rc::Rc<str>),
    Symbol(std::rc::Rc<str>),
    Bool(bool),
}

impl Lit {
    /// The value from the digits the RBS parser read: `1_000`, `+5`, `007`.
    pub fn integer(source: &str) -> Lit {
        let s: String = source.chars().filter(|c| *c != '_').collect();
        let (neg, digits) = match s.strip_prefix('-') {
            Some(d) => (true, d),
            None => (false, s.strip_prefix('+').unwrap_or(&s)),
        };
        let digits = digits.trim_start_matches('0');
        if digits.is_empty() {
            Lit::Integer("0".to_string().into())
        } else if neg {
            Lit::Integer(format!("-{digits}").into())
        } else {
            Lit::Integer(digits.to_string().into())
        }
    }

    /// `value.inspect`.
    pub fn inspect(&self) -> String {
        match self {
            Lit::Integer(s) => s.to_string(),
            Lit::String(s) => inspect::string(s),
            Lit::Symbol(s) => inspect::symbol(s),
            Lit::Bool(b) => b.to_string(),
        }
    }

    /// `value.to_s`, which `Record#to_s` sorts keys by.
    pub fn to_s(&self) -> String {
        match self {
            Lit::Integer(s) | Lit::String(s) | Lit::Symbol(s) => s.to_string(),
            Lit::Bool(b) => b.to_string(),
        }
    }
}

/// `Name::Instance`, `Name::Singleton`, `Name::Interface`, `Name::Alias`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NameKind {
    Instance,
    Singleton,
    Interface,
    Alias,
}

/// The `Logic::*` types the type checker uses to narrow on a test. `Env`,
/// which carries type environments, is not here: it belongs to the type
/// checker, which scarp has not ported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Logic {
    Not,
    ReceiverIsNil,
    ReceiverIsNotNil,
    ReceiverIsArg,
    ArgIsReceiver,
    ArgEqualsReceiver,
    ArgIsAncestor,
}

impl Logic {
    fn class_name(self) -> &'static str {
        match self {
            Logic::Not => "Not",
            Logic::ReceiverIsNil => "ReceiverIsNil",
            Logic::ReceiverIsNotNil => "ReceiverIsNotNil",
            Logic::ReceiverIsArg => "ReceiverIsArg",
            Logic::ArgIsReceiver => "ArgIsReceiver",
            Logic::ArgEqualsReceiver => "ArgEqualsReceiver",
            Logic::ArgIsAncestor => "ArgIsAncestor",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Record {
    /// In the order the keys were written, as the Ruby hash keeps them.
    pub elements: Vec<(Lit, Ty)>,
    pub required_keys: Vec<Lit>,
}

impl Record {
    pub fn get(&self, key: &Lit) -> Option<&Ty> {
        self.elements.iter().find(|(k, _)| k == key).map(|(_, t)| t)
    }

    pub fn required(&self, key: &Lit) -> bool {
        self.required_keys.contains(key)
    }

    pub fn optional(&self, key: &Lit) -> bool {
        !self.required(key)
    }
}

#[derive(Clone, Debug)]
pub struct Proc {
    pub ty: Function,
    pub block: Option<Block>,
    pub self_type: Option<Ty>,
}

/// The members or arguments of a type, shared: a type is copied far more often than it is
/// built, into cache keys, check results, shapes, and the typing of each node, and a copy
/// of a shared list copies no type.
pub type Tys = std::rc::Rc<[Ty]>;

#[derive(Clone, Debug)]
pub enum Ty {
    Any,
    Bot,
    Top,
    Void,
    Nil,
    Boolean,
    SelfType,
    Instance,
    Class,
    Var(String),
    Literal(Lit),
    /// A `Name::*` type. A singleton has no arguments.
    Name {
        kind: NameKind,
        name: TypeName,
        args: Tys,
    },
    Union(Tys),
    Intersection(Tys),
    Tuple(Tys),
    /// Boxed: a record is rare, and its two lists would make every type larger.
    Record(Box<Record>),
    Proc(Box<Proc>),
    Logic(Logic),
}

/// A member of `free_variables`: a variable's name, or one of the three
/// types Steep puts in the set as themselves.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FreeVar {
    Var(String),
    SelfType,
    Instance,
    Class,
}

pub type FreeVars = BTreeSet<FreeVar>;

thread_local! {
    // Per thread, because each of Steep's worker processes numbers its own fresh variables
    // and scarp runs each emulated worker on a thread of its own.
    static FRESH: Cell<u64> = const { Cell::new(0) };
}

impl Ty {
    pub fn instance(name: TypeName, args: Vec<Ty>) -> Ty {
        Ty::Name {
            kind: NameKind::Instance,
            name,
            args: args.into(),
        }
    }

    pub fn singleton(name: TypeName) -> Ty {
        Ty::Name {
            kind: NameKind::Singleton,
            name,
            args: vec![].into(),
        }
    }

    pub fn interface(name: TypeName, args: Vec<Ty>) -> Ty {
        Ty::Name {
            kind: NameKind::Interface,
            name,
            args: args.into(),
        }
    }

    pub fn alias(name: TypeName, args: Vec<Ty>) -> Ty {
        Ty::Name {
            kind: NameKind::Alias,
            name,
            args: args.into(),
        }
    }

    pub fn var(name: &str) -> Ty {
        Ty::Var(name.to_string())
    }

    /// `Var.fresh_name`: one counter, as Steep's is in each process, so a fresh name never
    /// repeats. `steep check` keeps one counter per type check worker; `swap_fresh_counter`
    /// lets the caller keep them.
    pub fn fresh_name(name: &str) -> String {
        let n = FRESH.with(|c| {
            c.set(c.get() + 1);
            c.get()
        });
        format!("{name}({n})")
    }

    /// Sets the counter of fresh names to `value` and returns what it was, so one emulated
    /// worker's numbering can be put aside while another worker runs.
    pub fn swap_fresh_counter(value: u64) -> u64 {
        FRESH.with(|c| c.replace(value))
    }

    pub fn fresh(name: &str) -> Ty {
        Ty::Var(Ty::fresh_name(name))
    }

    /// `Union.build`.
    pub fn union(types: Vec<Ty>) -> Ty {
        if types.is_empty() {
            return Ty::Bot;
        }
        if types.len() == 1 {
            return types.into_iter().next().unwrap();
        }
        let mut tys: Vec<Ty> = Vec::new();
        for ty in types.into_iter().flat_map(|t| match t {
            Ty::Union(ts) => ts.to_vec(),
            t => vec![t],
        }) {
            match ty {
                Ty::Any => return Ty::Any,
                Ty::Top => return Ty::Top,
                Ty::Bot => {}
                ty => {
                    if !tys.contains(&ty) {
                        tys.push(ty)
                    }
                }
            }
        }
        match tys.len() {
            0 => Ty::Bot,
            1 => tys.pop().unwrap(),
            _ => Ty::Union(tys.into()),
        }
    }

    /// `Intersection.build`.
    pub fn intersection(types: Vec<Ty>) -> Ty {
        let mut tys: Vec<Ty> = Vec::new();
        for ty in types.into_iter().flat_map(|t| match t {
            Ty::Intersection(ts) => ts.to_vec(),
            t => vec![t],
        }) {
            match ty {
                Ty::Any => return Ty::Any,
                Ty::Bot => return Ty::Bot,
                Ty::Top => {}
                ty => {
                    if !tys.contains(&ty) {
                        tys.push(ty)
                    }
                }
            }
        }
        match tys.len() {
            0 => Ty::Top,
            1 => tys.pop().unwrap(),
            _ => Ty::Intersection(tys.into()),
        }
    }

    /// `Builtin.optional`.
    pub fn optional(ty: Ty) -> Ty {
        Ty::union(vec![ty, Ty::Nil])
    }

    pub fn subst(&self, s: &Substitution) -> Ty {
        match self {
            Ty::Any
            | Ty::Bot
            | Ty::Top
            | Ty::Void
            | Ty::Nil
            | Ty::Boolean
            | Ty::Literal(_)
            | Ty::Logic(_) => self.clone(),
            Ty::Class => s.module_type.clone().unwrap_or(Ty::Class),
            Ty::Instance => s.instance_type.clone().unwrap_or(Ty::Instance),
            Ty::SelfType => s.self_type.clone().unwrap_or(Ty::SelfType),
            Ty::Var(name) => s.get(name).cloned().unwrap_or_else(|| self.clone()),
            Ty::Name {
                kind: NameKind::Singleton,
                ..
            } => self.clone(),
            Ty::Name { kind, name, args } => {
                let domain = s.domain();
                if self.free_variables().iter().any(|v| domain.contains(v)) {
                    Ty::Name {
                        kind: *kind,
                        name: name.clone(),
                        args: args.iter().map(|a| a.subst(s)).collect(),
                    }
                } else {
                    self.clone()
                }
            }
            Ty::Union(ts) => Ty::union(ts.iter().map(|t| t.subst(s)).collect()),
            Ty::Intersection(ts) => Ty::intersection(ts.iter().map(|t| t.subst(s)).collect()),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| t.subst(s)).collect()),
            Ty::Record(r) => Ty::Record(Box::new(Record {
                elements: r
                    .elements
                    .iter()
                    .map(|(k, t)| (k.clone(), t.subst(s)))
                    .collect(),
                required_keys: r.required_keys.clone(),
            })),
            Ty::Proc(p) => Ty::Proc(Box::new(Proc {
                ty: p.ty.subst(s),
                block: p.block.as_ref().map(|b| b.subst(s)),
                self_type: p.self_type.as_ref().map(|t| t.subst(s)),
            })),
        }
    }

    pub fn free_variables(&self) -> FreeVars {
        let mut set = FreeVars::new();
        self.collect_free_variables(&mut set);
        set
    }

    pub(crate) fn collect_free_variables(&self, set: &mut FreeVars) {
        match self {
            Ty::Class => {
                set.insert(FreeVar::Class);
            }
            Ty::Instance => {
                set.insert(FreeVar::Instance);
            }
            Ty::SelfType => {
                set.insert(FreeVar::SelfType);
            }
            Ty::Var(name) => {
                set.insert(FreeVar::Var(name.clone()));
            }
            Ty::Name {
                kind: NameKind::Singleton,
                ..
            } => {}
            Ty::Name { args: ts, .. } | Ty::Union(ts) | Ty::Intersection(ts) | Ty::Tuple(ts) => {
                ts.iter().for_each(|t| t.collect_free_variables(set))
            }
            Ty::Record(r) => r
                .elements
                .iter()
                .for_each(|(_, t)| t.collect_free_variables(set)),
            Ty::Proc(p) => {
                set.extend(p.ty.free_variables());
                if let Some(b) = &p.block {
                    set.extend(b.free_variables());
                }
                if let Some(t) = &p.self_type {
                    t.collect_free_variables(set);
                }
            }
            _ => {}
        }
    }

    /// `level`: a measure of how general a type is, used to pick between
    /// the bounds of a constraint.
    pub fn level(&self) -> Vec<i64> {
        match self {
            Ty::Any => vec![1],
            Ty::Bot | Ty::Top => vec![2],
            Ty::Name {
                kind: NameKind::Singleton,
                ..
            } => vec![0],
            Ty::Name { args: ts, .. } | Ty::Union(ts) | Ty::Intersection(ts) | Ty::Tuple(ts) => {
                with_children_level(ts.iter())
            }
            Ty::Record(r) => with_children_level(r.elements.iter().map(|(_, t)| t)),
            Ty::Proc(p) => {
                // Steep reads `type.params&.each_type.to_a + [...]`, which
                // raises on an untyped function; scarp counts the return type.
                let mut children: Vec<&Ty> = Vec::new();
                if let Some(ps) = &p.ty.params {
                    children.extend(ps.each_type());
                }
                children.push(&p.ty.return_type);
                if let Some(b) = &p.block {
                    if let Some(ps) = &b.ty.params {
                        children.extend(ps.each_type());
                    }
                    children.push(&b.ty.return_type);
                }
                if let Some(t) = &p.self_type {
                    children.push(t);
                }
                with_children_level(children.into_iter())
            }
            _ => vec![0],
        }
    }

    /// `each_child`. A proc yields the children of its self type, not the
    /// self type itself, as Steep's does.
    pub fn each_child(&self) -> Vec<&Ty> {
        match self {
            Ty::Name {
                kind: NameKind::Singleton,
                ..
            } => vec![],
            Ty::Name { args: ts, .. } | Ty::Union(ts) | Ty::Intersection(ts) | Ty::Tuple(ts) => {
                ts.iter().collect()
            }
            Ty::Record(r) => r.elements.iter().map(|(_, t)| t).collect(),
            Ty::Proc(p) => {
                let mut v = p.ty.each_type();
                if let Some(b) = &p.block {
                    v.extend(b.ty.each_type());
                }
                if let Some(t) = &p.self_type {
                    v.extend(t.each_child());
                }
                v
            }
            _ => vec![],
        }
    }

    /// `map_type`.
    pub fn map_type(&self, f: &mut dyn FnMut(&Ty) -> Ty) -> Ty {
        match self {
            Ty::Name {
                kind: NameKind::Singleton,
                ..
            } => self.clone(),
            Ty::Name { kind, name, args } => Ty::Name {
                kind: *kind,
                name: name.clone(),
                args: args.iter().map(&mut *f).collect(),
            },
            Ty::Union(ts) => Ty::union(ts.iter().map(&mut *f).collect()),
            Ty::Intersection(ts) => Ty::intersection(ts.iter().map(&mut *f).collect()),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(&mut *f).collect()),
            Ty::Record(r) => Ty::Record(Box::new(Record {
                elements: r.elements.iter().map(|(k, t)| (k.clone(), f(t))).collect(),
                required_keys: r.required_keys.clone(),
            })),
            Ty::Proc(p) => Ty::Proc(Box::new(Proc {
                ty: p.ty.map_type(f),
                block: p.block.as_ref().map(|b| b.map_type(f)),
                self_type: p.self_type.as_ref().map(&mut *f),
            })),
            _ => self.clone(),
        }
    }

    pub fn is_name(&self) -> bool {
        matches!(self, Ty::Name { .. })
    }

    pub fn is_alias(&self) -> bool {
        matches!(
            self,
            Ty::Name {
                kind: NameKind::Alias,
                ..
            }
        )
    }

    /// `back_type` of a literal: the class of its value.
    pub fn literal_back_type(lit: &Lit) -> Ty {
        use super::builtin;
        let b = match lit {
            Lit::Integer(_) => builtin::INTEGER,
            Lit::String(_) => builtin::STRING,
            Lit::Symbol(_) => builtin::SYMBOL,
            Lit::Bool(true) => builtin::TRUE_CLASS,
            Lit::Bool(false) => builtin::FALSE_CLASS,
        };
        b.instance_type(vec![])
    }

    /// `Proc#one_arg?`.
    pub fn proc_one_arg(p: &Proc) -> bool {
        match &p.ty.params {
            Some(ps) => {
                ps.required().len() == 1
                    && ps.optional().is_empty()
                    && ps.rest().is_none()
                    && ps.keywords.requireds.is_empty()
                    && ps.keywords.optionals.is_empty()
                    && ps.keywords.rest.is_none()
            }
            None => true,
        }
    }
}

/// `Helper::ChildrenLevel`, then the `[0] + ...` every compound type adds.
fn with_children_level<'a>(children: impl Iterator<Item = &'a Ty>) -> Vec<i64> {
    let mut acc: Vec<i64> = Vec::new();
    for l in children.map(|c| c.level()) {
        for (i, x) in l.into_iter().enumerate() {
            if i < acc.len() {
                acc[i] += x;
            } else {
                acc.push(x);
            }
        }
    }
    let mut v = vec![0];
    v.extend(acc);
    v
}

fn hash_one<T: Hash + ?Sized>(t: &T) -> u64 {
    let mut h = DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

/// Ruby's `Hash#==`: the same keys with equal values, in any order.
pub(crate) fn same_map<K: PartialEq, V: PartialEq>(a: &[(K, V)], b: &[(K, V)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .all(|(k, v)| b.iter().any(|(k2, v2)| k == k2 && v == v2))
}

/// Ruby's `Set#==`.
pub(crate) fn same_set<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    a.iter().all(|x| b.contains(x)) && b.iter().all(|x| a.contains(x))
}

/// A hash for a value compared as a map or a set: independent of order.
pub(crate) fn unordered_hash<T: Hash>(items: impl Iterator<Item = T>) -> u64 {
    items.map(|t| hash_one(&t)).fold(0, |a, b| a ^ b)
}

impl PartialEq for Ty {
    fn eq(&self, other: &Ty) -> bool {
        match (self, other) {
            (Ty::Any, Ty::Any)
            | (Ty::Bot, Ty::Bot)
            | (Ty::Top, Ty::Top)
            | (Ty::Void, Ty::Void)
            | (Ty::Nil, Ty::Nil)
            | (Ty::Boolean, Ty::Boolean)
            | (Ty::SelfType, Ty::SelfType)
            | (Ty::Instance, Ty::Instance)
            | (Ty::Class, Ty::Class) => true,
            (Ty::Var(a), Ty::Var(b)) => a == b,
            (Ty::Literal(a), Ty::Literal(b)) => a == b,
            (
                Ty::Name {
                    kind: k1,
                    name: n1,
                    args: a1,
                },
                Ty::Name {
                    kind: k2,
                    name: n2,
                    args: a2,
                },
            ) => k1 == k2 && n1 == n2 && a1 == a2,
            // A union is a set; an intersection is a list.
            (Ty::Union(a), Ty::Union(b)) => same_set(a, b),
            (Ty::Intersection(a), Ty::Intersection(b)) => a == b,
            (Ty::Tuple(a), Ty::Tuple(b)) => a == b,
            (Ty::Record(a), Ty::Record(b)) => {
                same_map(&a.elements, &b.elements) && same_set(&a.required_keys, &b.required_keys)
            }
            (Ty::Proc(a), Ty::Proc(b)) => {
                a.ty == b.ty && a.block == b.block && a.self_type == b.self_type
            }
            (Ty::Logic(a), Ty::Logic(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Ty {}

impl Hash for Ty {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Ty::Var(n) => n.hash(state),
            Ty::Literal(l) => l.hash(state),
            Ty::Name { kind, name, args } => {
                kind.hash(state);
                name.hash(state);
                args.hash(state);
            }
            Ty::Union(ts) => unordered_hash(ts.iter()).hash(state),
            Ty::Intersection(ts) | Ty::Tuple(ts) => ts.hash(state),
            Ty::Record(r) => {
                unordered_hash(r.elements.iter()).hash(state);
                unordered_hash(r.required_keys.iter()).hash(state);
            }
            Ty::Proc(p) => {
                p.ty.hash(state);
                p.block.hash(state);
                p.self_type.hash(state);
            }
            Ty::Logic(l) => l.hash(state),
            _ => {}
        }
    }
}

fn join<T: fmt::Display>(items: &[T], sep: &str) -> String {
    items
        .iter()
        .map(|t| t.to_string())
        .collect::<Vec<_>>()
        .join(sep)
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Any => f.write_str("untyped"),
            Ty::Bot => f.write_str("bot"),
            Ty::Top => f.write_str("top"),
            Ty::Void => f.write_str("void"),
            Ty::Nil => f.write_str("nil"),
            Ty::Boolean => f.write_str("bool"),
            Ty::SelfType => f.write_str("self"),
            Ty::Instance => f.write_str("instance"),
            Ty::Class => f.write_str("class"),
            Ty::Var(n) => f.write_str(n),
            Ty::Literal(l) => f.write_str(&l.inspect()),
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => {
                write!(f, "singleton({})", name.to_s())
            }
            Ty::Name { name, args, .. } => {
                if args.is_empty() {
                    f.write_str(&name.to_s())
                } else {
                    write!(f, "{}[{}]", name.to_s(), join(args, ", "))
                }
            }
            Ty::Union(ts) => write!(f, "({})", join(ts, " | ")),
            Ty::Intersection(ts) => write!(f, "({})", join(ts, " & ")),
            Ty::Tuple(ts) => write!(f, "[{}]", join(ts, ", ")),
            Ty::Record(r) => {
                let mut keys: Vec<&(Lit, Ty)> = r.elements.iter().collect();
                keys.sort_by_key(|(k, _)| k.to_s());
                let strings: Vec<String> = keys
                    .iter()
                    .map(|(k, t)| {
                        let q = if r.optional(k) { "?" } else { "" };
                        format!("{q}{} => {t}", k.inspect())
                    })
                    .collect();
                write!(f, "{{ {} }}", strings.join(", "))
            }
            Ty::Proc(p) => {
                let s = match &p.self_type {
                    Some(t) => format!("[self: {t}] "),
                    None => String::new(),
                };
                let params =
                    p.ty.params
                        .as_ref()
                        .map(|p| p.to_string())
                        .unwrap_or_default();
                match &p.block {
                    Some(b) => write!(f, "^{params} {s}{b} -> {}", p.ty.return_type),
                    None => write!(f, "^{params} {s}-> {}", p.ty.return_type),
                }
            }
            Ty::Logic(l) => write!(f, "<% Steep::AST::Types::Logic::{} %>", l.class_name()),
        }
    }
}
