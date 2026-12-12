//! The Ruby syntax tree Steep type checks: the tree of the parser gem, as
//! `Prism::Translation::Parser34` builds it with Steep's builder settings.
//!
//! Steep's checker matches on parser-gem node types (`send`, `lvasgn`, `kwbegin`, ...) and reports
//! ranges from parser-gem location maps (`selector`, `keyword`, `name`, ...). Building the same
//! tree lets the checker be ported rule by rule and lets every range be compared with Steep's.
//! Offsets are bytes; the dump and the diagnostics turn them into characters.

/// A byte range in the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Range {
    pub start: usize,
    pub end: usize,
}

impl Range {
    pub fn new(start: usize, end: usize) -> Range {
        Range { start, end }
    }

    /// `Parser::Source::Range#join`: the smallest range that covers both.
    pub fn join(self, other: Range) -> Range {
        Range {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

/// The class of a parser-gem location map. It decides which fields a map has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapKind {
    /// A node built with no location (`numargs`, the inner `Encoding` of `__ENCODING__`).
    None,
    Map,
    Collection,
    Condition,
    Constant,
    Definition,
    For,
    Heredoc,
    Index,
    Keyword,
    MethodDefinition,
    Operator,
    RescueBody,
    Send,
    Ternary,
    Variable,
}

impl MapKind {
    pub fn class_name(self) -> &'static str {
        match self {
            MapKind::None => "nil",
            MapKind::Map => "Map",
            MapKind::Collection => "Collection",
            MapKind::Condition => "Condition",
            MapKind::Constant => "Constant",
            MapKind::Definition => "Definition",
            MapKind::For => "For",
            MapKind::Heredoc => "Heredoc",
            MapKind::Index => "Index",
            MapKind::Keyword => "Keyword",
            MapKind::MethodDefinition => "MethodDefinition",
            MapKind::Operator => "Operator",
            MapKind::RescueBody => "RescueBody",
            MapKind::Send => "Send",
            MapKind::Ternary => "Ternary",
            MapKind::Variable => "Variable",
        }
    }
}

/// A location map: its class, its expression, and the named ranges that are set.
#[derive(Clone, Debug, PartialEq)]
pub struct Map {
    pub kind: MapKind,
    pub expression: Option<Range>,
    fields: Vec<(&'static str, Range)>,
}

impl Map {
    pub fn none() -> Map {
        Map {
            kind: MapKind::None,
            expression: None,
            fields: Vec::new(),
        }
    }

    pub fn new(
        kind: MapKind,
        expression: Option<Range>,
        fields: &[(&'static str, Option<Range>)],
    ) -> Map {
        Map {
            kind,
            expression,
            fields: fields
                .iter()
                .filter_map(|(k, v)| v.map(|r| (*k, r)))
                .collect(),
        }
    }

    pub fn get(&self, name: &str) -> Option<Range> {
        self.fields
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, r)| *r)
    }

    pub fn fields(&self) -> &[(&'static str, Range)] {
        &self.fields
    }

    pub fn with(mut self, name: &'static str, range: Option<Range>) -> Map {
        self.fields.retain(|(k, _)| *k != name);
        if let Some(r) = range {
            self.fields.push((name, r));
        }
        self
    }

    pub fn with_expression(mut self, range: Option<Range>) -> Map {
        self.expression = range;
        self
    }
}

/// A child of a node, as the parser gem's children array holds it.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Nil,
    Node(Box<Node>),
    Sym(String),
    /// String contents, as bytes: a literal can hold any bytes.
    Str(Vec<u8>),
    /// An integer in decimal.
    Int(String),
    Float(f64),
    /// Numerator and denominator in decimal, reduced.
    Rational(String, String),
    Complex(Box<Value>, Box<Value>),
    /// The type comment of an `assertion` or `tapp` node, which Steep's `Source` puts in the tree
    /// as the second child (`AST::Node::TypeAssertion`, `AST::Node::TypeApplication`). It is not
    /// a node: `each_child_node` passes over it, as it passes over every non-node child.
    TypeComment(TypeComment),
}

impl Value {
    /// `inspect` of a child that is not a node, as Ruby prints the parser gem's value.
    pub fn inspect(&self) -> String {
        match self {
            Value::Nil => "nil".to_string(),
            Value::Node(n) => n.inspect(),
            Value::Sym(s) => crate::types::inspect::symbol(s),
            Value::Str(bytes) => match std::str::from_utf8(bytes) {
                Ok(s) => crate::types::inspect::string(s),
                Err(_) => crate::ruby::dump::inspect_bytes(bytes),
            },
            Value::Int(s) => s.clone(),
            Value::Float(f) => {
                if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e16 {
                    format!("{f:.1}")
                } else {
                    format!("{f}")
                }
            }
            Value::Rational(n, d) => format!("({n}/{d})"),
            Value::Complex(re, im) => format!("({}+{}i)", re.inspect(), im.inspect()),
            Value::TypeComment(_) => "#<type comment>".to_string(),
        }
    }
}

/// Which Steep object a `TypeComment` stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeCommentKind {
    /// `#: T`, an `AST::Node::TypeAssertion`.
    Assertion,
    /// `#$ T, U`, an `AST::Node::TypeApplication`.
    Application,
}

/// A type comment: its kind and the range of its text after `#` and the spaces around it, the
/// `location` Steep gives the object.
#[derive(Clone, Debug, PartialEq)]
pub struct TypeComment {
    pub kind: TypeCommentKind,
    pub location: Range,
    /// The text of `location`.
    pub source: String,
}

impl Value {
    pub fn node(&self) -> Option<&Node> {
        match self {
            Value::Node(n) => Some(n),
            _ => None,
        }
    }

    pub fn sym(&self) -> Option<&str> {
        match self {
            Value::Sym(s) => Some(s),
            _ => None,
        }
    }
}

impl From<Node> for Value {
    fn from(n: Node) -> Value {
        Value::Node(Box::new(n))
    }
}

impl From<Option<Node>> for Value {
    fn from(n: Option<Node>) -> Value {
        match n {
            Some(n) => Value::Node(Box::new(n)),
            None => Value::Nil,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub ty: &'static str,
    pub children: Vec<Value>,
    pub loc: Map,
}

impl Node {
    pub fn new(ty: &'static str, children: Vec<Value>, loc: Map) -> Node {
        Node { ty, children, loc }
    }

    /// `AST::Node#inspect`: `s(:type, child, ...)`, each child node on a line of its own and
    /// indented two spaces a level. Steep's `UnknownNodeError` puts it in its message.
    pub fn inspect(&self) -> String {
        let mut out = String::new();
        self.inspect_into(&mut out, 0);
        out
    }

    fn inspect_into(&self, out: &mut String, indent: usize) {
        out.push_str(&"  ".repeat(indent));
        out.push_str("s(:");
        out.push_str(self.ty);
        for child in &self.children {
            match child {
                Value::Node(n) => {
                    out.push_str(",\n");
                    n.inspect_into(out, indent + 1);
                }
                v => {
                    out.push_str(", ");
                    out.push_str(&v.inspect());
                }
            }
        }
        out.push(')');
    }

    pub fn expression(&self) -> Option<Range> {
        self.loc.expression
    }

    /// `AST::Node#updated(type)`.
    pub fn updated(mut self, ty: &'static str) -> Node {
        self.ty = ty;
        self
    }

    pub fn child_node(&self, i: usize) -> Option<&Node> {
        self.children.get(i).and_then(Value::node)
    }
}

/// The first of the private-use characters that stand for a byte of a symbol's name that is no
/// part of valid UTF-8: `U+F700 + byte`.
const RAW_BYTE: u32 = 0xF700;

/// A symbol's name as `Value::Sym` holds it. A symbol of an ASCII-8BIT source can hold bytes
/// that are not UTF-8 (`:"\xCD"`); each such byte becomes the private-use character
/// `U+F700 + byte`, so the name keeps its bytes and stays a `String` everywhere else.
pub fn symbol_name(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        for &b in chunk.invalid() {
            out.push(char::from_u32(RAW_BYTE + u32::from(b)).expect("a private-use character"));
        }
    }
    out
}

/// The bytes of a name `symbol_name` made.
pub fn symbol_bytes(name: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    for c in name.chars() {
        match raw_byte(c) {
            Some(b) => out.push(b),
            None => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    out
}

/// The byte a character of a symbol's name stands for, when it stands for one.
pub fn raw_byte(c: char) -> Option<u8> {
    let n = c as u32;
    (RAW_BYTE + 0x80..=RAW_BYTE + 0xFF)
        .contains(&n)
        .then(|| (n - RAW_BYTE) as u8)
}
