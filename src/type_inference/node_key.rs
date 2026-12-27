//! How the type checker keys its tables by node.
//!
//! Steep keys two kinds of table by node. `Typing` and the parameter
//! tables use `compare_by_identity`: two nodes with the same text at two
//! places are two keys. `TypeEnv#pure_method_calls` uses a plain Ruby hash,
//! where `Parser::AST::Node#eql?` compares the type and the children and
//! ignores the location, so `x.foo` read twice is one key. This module
//! gives both comparisons and an insertion-ordered table over each, since
//! Ruby hashes keep insertion order and Steep iterates them.
//!
//! The boundary: keys and tables only. Identity is the node's address,
//! which is stable because `Source` boxes the tree and never moves it.

use std::hash::{Hash, Hasher};

use crate::ruby::ast::{Node, Value};

/// The identity of a node, as `compare_by_identity` sees it.
pub fn id(node: &Node) -> usize {
    node as *const Node as usize
}

/// `Parser::AST::Node#==`: the same type and equal children, anywhere.
pub fn same(a: &Node, b: &Node) -> bool {
    a.ty == b.ty
        && a.children.len() == b.children.len()
        && a.children
            .iter()
            .zip(&b.children)
            .all(|(x, y)| value_same(x, y))
}

fn value_same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Node(x), Value::Node(y)) => same(x, y),
        (Value::Complex(a1, a2), Value::Complex(b1, b2)) => {
            value_same(a1, b1) && value_same(a2, b2)
        }
        (Value::TypeComment(x), Value::TypeComment(y)) => x.kind == y.kind && x.source == y.source,
        _ => a == b,
    }
}

/// A hash agreeing with `same`.
pub fn structural_hash(node: &Node) -> u64 {
    let mut h = crate::hashed::FxHasher::default();
    hash_node(node, &mut h);
    h.finish()
}

fn hash_node(node: &Node, h: &mut impl Hasher) {
    node.ty.hash(h);
    node.children.len().hash(h);
    for c in &node.children {
        match c {
            Value::Node(n) => hash_node(n, h),
            Value::Nil => 0u8.hash(h),
            Value::Sym(s) => s.hash(h),
            Value::Str(s) => s.hash(h),
            Value::Int(s) => s.hash(h),
            Value::Float(f) => f.to_bits().hash(h),
            Value::Rational(a, b) => (a, b).hash(h),
            Value::Complex(..) => 1u8.hash(h),
            Value::TypeComment(t) => t.source.hash(h),
        }
    }
}

/// An insertion-ordered table keyed by node identity.
#[derive(Clone, Debug)]
pub struct IdMap<'a, V> {
    entries: Vec<(&'a Node, V)>,
    index: crate::hashed::HashMap<usize, usize>,
}

impl<V> Default for IdMap<'_, V> {
    fn default() -> Self {
        IdMap {
            entries: Vec::new(),
            index: crate::hashed::HashMap::default(),
        }
    }
}

impl<'a, V> IdMap<'a, V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, node: &'a Node, value: V) {
        match self.index.get(&id(node)) {
            Some(&i) => self.entries[i].1 = value,
            None => {
                self.index.insert(id(node), self.entries.len());
                self.entries.push((node, value));
            }
        }
    }

    pub fn get(&self, node: &Node) -> Option<&V> {
        self.index.get(&id(node)).map(|&i| &self.entries[i].1)
    }

    pub fn contains(&self, node: &Node) -> bool {
        self.index.contains_key(&id(node))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&'a Node, &V)> {
        self.entries.iter().map(|(n, v)| (*n, v))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// An insertion-ordered table keyed by node structure (`same`). Ruby's
/// `Hash#merge` keeps the first position of a key and takes the new value;
/// `insert` does the same. The entries are shared between copies, because a type
/// environment is copied at every step and changed at few of them; a write copies first.
#[derive(Clone, Debug)]
pub struct StructMap<'a, V> {
    entries: std::rc::Rc<Vec<(&'a Node, u64, V)>>,
}

impl<V> Default for StructMap<'_, V> {
    fn default() -> Self {
        StructMap {
            entries: std::rc::Rc::new(Vec::new()),
        }
    }
}

impl<'a, V> StructMap<'a, V> {
    pub fn new() -> Self {
        Self::default()
    }

    fn position(&self, node: &Node) -> Option<usize> {
        let h = structural_hash(node);
        self.entries
            .iter()
            .position(|(n, nh, _)| *nh == h && same(n, node))
    }

    pub fn get(&self, node: &Node) -> Option<&V> {
        self.position(node).map(|i| &self.entries[i].2)
    }

    pub fn contains(&self, node: &Node) -> bool {
        self.position(node).is_some()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&'a Node, &V)> {
        self.entries.iter().map(|(n, _, v)| (*n, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &'a Node> + '_ {
        self.entries.iter().map(|(n, _, _)| *n)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<'a, V: Clone> StructMap<'a, V> {
    pub fn insert(&mut self, node: &'a Node, value: V) {
        match self.position(node) {
            Some(i) => std::rc::Rc::make_mut(&mut self.entries)[i].2 = value,
            None => {
                let h = structural_hash(node);
                std::rc::Rc::make_mut(&mut self.entries).push((node, h, value));
            }
        }
    }

    /// `Hash#merge`.
    pub fn merge(&self, other: &StructMap<'a, V>) -> StructMap<'a, V> {
        let mut out = self.clone();
        for (n, v) in other.iter() {
            out.insert(n, v.clone());
        }
        out
    }
}
