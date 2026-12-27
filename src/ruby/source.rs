//! `Steep::Source`: a Ruby file as Steep type checks it. Its comments become annotations, type
//! assertions (`#: T`) and type applications (`#$ T`), and `steep:ignore` comments; the type
//! comments become `assertion` and `tapp` nodes in the tree (`insert_type_node`), and each
//! annotation is attached to the node whose lines it sits in (`construct_mapping`).
//!
//! The boundary: parsing and attaching. Nodes are keyed by identity, as Steep's
//! `compare_by_identity` hash keys them: the tree is boxed and never changes after `parse`, so a
//! node's address names it. Lookups must be given nodes of this source's own tree.
//! The language-server helpers of `Source` (`find_nodes`, `without_unrelated_defs`, the heredoc
//! walk) are not ported.

use crate::hashed::HashMap;
use std::collections::BTreeMap;

use super::ast::{Map, MapKind, Node, Range, TypeComment, TypeCommentKind, Value};
use super::node_helper::{
    deconstruct_case_node, deconstruct_if_node, deconstruct_rescue_node, deconstruct_send_node,
    deconstruct_sendish_and_block_nodes, deconstruct_when_node, deconstruct_whileish_node,
    each_child_node, module_name_from_node,
};
use crate::annotation::ignore::{self, Ignore};
use crate::annotation::parser::{AnnotationParser, ParseFailure};
use crate::annotation::rbs_text;
use crate::annotation::{Annotation, Collection};
use crate::rbs::env::Context;
use crate::rbs::resolver::TypeNameResolver;
use crate::types::Factory;

/// Line numbers of byte offsets, as `Parser::Source::Buffer` counts them: 1-based.
pub struct Lines {
    starts: Vec<usize>,
}

impl Lines {
    pub fn new(src: &[u8]) -> Lines {
        let mut starts = vec![0];
        for (i, b) in src.iter().enumerate() {
            if *b == b'\n' {
                starts.push(i + 1);
            }
        }
        Lines { starts }
    }

    pub fn line(&self, byte: usize) -> usize {
        match self.starts.binary_search(&byte) {
            Ok(i) => i + 1,
            Err(i) => i,
        }
    }
}

/// Why `Source.parse` raised.
#[derive(Clone, Debug, PartialEq)]
pub enum SourceError {
    /// `Parser::SyntaxError`: prism's message.
    Ruby(String),
    /// `AnnotationParser::SyntaxError`, which Steep reports as `Ruby::AnnotationSyntaxError`.
    Annotation(crate::annotation::SyntaxError),
    /// A `RuntimeError` from the annotation parser; the type check service keeps no result.
    Runtime,
}

pub struct Source {
    /// The text Steep's buffer holds: `\r\n` read as `\n`.
    pub text: Vec<u8>,
    pub path: String,
    pub node: Option<Box<Node>>,
    /// Annotations by node address; key 0 holds what a file with no tree could not attach.
    mapping: HashMap<usize, Vec<Annotation>>,
    /// Every comment, sorted by start.
    pub comments: Vec<Range>,
    pub ignores: Vec<Ignore>,
    pub lines: Lines,
}

fn key(node: Option<&Node>) -> usize {
    node.map_or(0, |n| n as *const Node as usize)
}

type TypeComments = BTreeMap<usize, TypeComment>;

/// `String#lstrip`/`rstrip` whitespace. `rstrip` also takes NUL.
fn lspace(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

impl Source {
    /// `Source.parse(source_code, path:, factory:)`.
    pub fn parse(code: &[u8], path: &str, factory: &Factory) -> Result<Source, SourceError> {
        Self::parse_in(code, false, path, factory)
    }

    /// `Source.parse` of a source that is ASCII-8BIT when `binary`, else UTF-8.
    pub fn parse_in(
        code: &[u8],
        binary: bool,
        path: &str,
        factory: &Factory,
    ) -> Result<Source, SourceError> {
        let text = super::translate::buffer_source(code);
        let (node, mut comments) = super::translate::parse_with_comments_in(&text, path, binary)
            .map_err(SourceError::Ruby)?;
        let lines = Lines::new(&text);
        let parser = AnnotationParser::new(factory);
        let mut annotations: Vec<Annotation> = Vec::new();
        let mut type_comments: TypeComments = BTreeMap::new();
        comments.sort_by_key(|c| c.start);
        for c in &comments {
            let ctext = &text[c.start..c.end];
            if ctext.first() != Some(&b'#') {
                continue;
            }
            let rest = &ctext[1..];
            let lead = rest.iter().take_while(|&&b| lspace(b) || b == 0).count();
            let body = &rest[lead..];
            let trail = body
                .iter()
                .rev()
                .take_while(|&&b| lspace(b) || b == 0)
                .count();
            let content = &body[..body.len() - trail];
            let prefix = 1 + lead;
            let location = Range::new(c.start + prefix, c.end - trail);
            let Ok(content) = std::str::from_utf8(content) else {
                continue;
            };
            let line = lines.line(location.start);
            match parser.parse(content, location, line) {
                Ok(Some(a)) => {
                    annotations.push(a);
                    continue;
                }
                Ok(None) => {}
                Err(ParseFailure::Syntax(e)) => return Err(SourceError::Annotation(e)),
                Err(ParseFailure::Runtime) => return Err(SourceError::Runtime),
            }
            if let Some(kind) = type_comment_kind(content) {
                type_comments.insert(
                    line,
                    TypeComment {
                        kind,
                        location,
                        source: content.to_string(),
                    },
                );
            }
        }

        let mut source = Source {
            path: path.to_string(),
            node: None,
            mapping: HashMap::default(),
            comments,
            ignores: Vec::new(),
            lines,
            text: Vec::new(),
        };
        if let Some(n) = node {
            let n = insert_type_node(n, &mut type_comments, &source.lines);
            source.node = Some(Box::new(n));
            let root = source.node.as_deref().unwrap();
            let mut mapping = HashMap::default();
            construct_mapping(
                root,
                &mut annotations,
                &mut mapping,
                None,
                &source.lines,
                &text,
            );
            source.mapping = mapping;
        }
        let root_key = key(source.node.as_deref());
        for a in annotations {
            source.mapping.entry(root_key).or_default().push(a);
        }
        source.ignores = source
            .comments
            .iter()
            .filter_map(|c| ignore::parse(&text, *c, &|b| source.lines.line(b)))
            .collect();
        source.text = text;
        Ok(source)
    }

    /// The annotations attached to `node`.
    pub fn node_annotations(&self, node: &Node) -> &[Annotation] {
        self.mapping
            .get(&key(Some(node)))
            .map_or(&[], Vec::as_slice)
    }

    /// `annotations(block:, factory:, context:)`.
    pub fn annotations<'a>(
        &self,
        block: Option<&Node>,
        factory: &'a Factory<'a>,
        resolver: &'a TypeNameResolver,
        context: Context,
    ) -> Collection<'a> {
        let annotations = block
            .map(|b| self.node_annotations(b).to_vec())
            .unwrap_or_default();
        Collection::new(annotations, factory, resolver, context)
    }

    /// `each_annotation`: every node with annotations, in tree order, and the annotations no
    /// node took when the file has no tree.
    pub fn each_annotation(&self) -> Vec<(Option<&Node>, &[Annotation])> {
        let mut out = Vec::new();
        if let Some(root) = self.node.as_deref() {
            fn walk<'a>(
                n: &'a Node,
                s: &'a Source,
                out: &mut Vec<(Option<&'a Node>, &'a [Annotation])>,
            ) {
                if let Some(a) = s.mapping.get(&key(Some(n))) {
                    out.push((Some(n), a.as_slice()));
                }
                for c in each_child_node(n) {
                    walk(c, s, out);
                }
            }
            walk(root, self, &mut out);
        } else if let Some(a) = self.mapping.get(&0) {
            out.push((None, a.as_slice()));
        }
        out
    }

    /// `find_block_node(nodes)`: the first node that has annotations of its own.
    pub fn find_block_node<'n>(&self, nodes: &[&'n Node]) -> Option<&'n Node> {
        nodes
            .iter()
            .copied()
            .find(|n| self.mapping.contains_key(&key(Some(n))))
    }

    /// `Parser::Source::Range#line` of a byte offset.
    pub fn line(&self, byte: usize) -> usize {
        self.lines.line(byte)
    }
}

/// `TypeAssertion.parse` then `TypeApplication.parse` on a comment's content.
fn type_comment_kind(content: &str) -> Option<TypeCommentKind> {
    let stripped = content.trim_matches(|c: char| lspace(c as u8) && c.is_ascii() || c == '\0');
    if let Some(rest) = stripped.strip_prefix(':') {
        // `/\A:\s*(.+)/`, then the rest must read as one type and nothing more.
        let ty = rest.trim_start_matches(|c: char| c.is_ascii() && lspace(c as u8));
        if !ty.is_empty()
            && !ty.starts_with('\n')
            && matches!(rbs_text::parse_type(ty, true), Ok(Some(_)))
        {
            return Some(TypeCommentKind::Assertion);
        }
    }
    if let Some(rest) = content.strip_prefix('$') {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii() && lspace(c as u8));
        if !rest.is_empty() {
            return Some(TypeCommentKind::Application);
        }
    }
    None
}

impl TypeComment {
    /// `type_str`: the text after `:` or `$` and the spaces after it.
    pub fn type_str(&self) -> &str {
        let prefix = match self.kind {
            TypeCommentKind::Assertion => ':',
            TypeCommentKind::Application => '$',
        };
        let s = self.source.strip_prefix(prefix).unwrap_or(&self.source);
        s.trim_start_matches(|c: char| c.is_ascii() && lspace(c as u8))
    }

    /// `type_location`: the range of `type_str`.
    pub fn type_location(&self) -> Range {
        let offset = self.source.len() - self.type_str().len();
        Range::new(self.location.start + offset, self.location.end)
    }
}

fn first_line(n: &Node, lines: &Lines) -> Option<usize> {
    n.expression().map(|e| lines.line(e.start))
}

fn last_line(n: &Node, lines: &Lines) -> Option<usize> {
    n.expression().map(|e| lines.line(e.end))
}

fn except(comments: &TypeComments, line: usize) -> TypeComments {
    let mut c = comments.clone();
    c.remove(&line);
    c
}

/// `map_child_node`: each child node replaced by `f`'s answer; other children as they are.
fn map_child_node(mut node: Node, mut f: impl FnMut(Node) -> Node) -> Node {
    node.children = std::mem::take(&mut node.children)
        .into_iter()
        .map(|c| match c {
            Value::Node(n) => Value::Node(Box::new(f(*n))),
            v => v,
        })
        .collect();
    node
}

/// `adjust_location`: an expression that ends before a child's end is stretched to it, as a
/// type comment child extends past its parent.
fn adjust_location(mut node: Node) -> Node {
    if let Some(e) = node.expression()
        && let Some(last) = each_child_node(&node)
            .filter_map(|c| c.expression().map(|r| r.end))
            .max()
        && last > e.end
    {
        node.loc.expression = Some(Range::new(e.start, last));
    }
    node
}

fn assertion_node(node: Node, comment: TypeComment) -> Node {
    let e = node.expression().expect("an asserted node has a range");
    let map = Map::new(
        MapKind::Map,
        Some(Range::new(e.start, comment.location.end)),
        &[],
    );
    Node::new(
        "assertion",
        vec![Value::from(node), Value::TypeComment(comment)],
        map,
    )
}

fn type_application_node(node: Node, comment: TypeComment) -> Node {
    let e = node.expression().expect("an applied node has a range");
    let end = if e.end > comment.location.end {
        e.end
    } else {
        comment.location.end
    };
    let map = Map::new(MapKind::Map, Some(Range::new(e.start, end)), &[]);
    Node::new(
        "tapp",
        vec![Value::from(node), Value::TypeComment(comment)],
        map,
    )
}

/// `sendish_node?`: the line of the method name of a call written with one, through a block.
fn sendish_node(node: &Node, lines: &Lines) -> Option<usize> {
    let send = match node.ty {
        "send" | "csend" => node,
        "block" | "numblock" | "itblock" => {
            let s = node.child_node(0)?;
            if matches!(s.ty, "send" | "csend") {
                s
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let (receiver, _, _, loc) = deconstruct_send_node(send)?;
    if receiver.is_some() {
        match (loc.get("dot"), loc.get("selector")) {
            (Some(_), Some(sel)) => Some(lines.line(sel.start)),
            _ => None,
        }
    } else {
        loc.get("selector").map(|s| lines.line(s.start))
    }
}

/// `skip_arg_assertions`: `Data.define(...)` and `Struct.new(...)`, whose arguments keep their
/// own assertions.
fn skip_arg_assertions(node: &Node) -> bool {
    let Some((send, _)) = deconstruct_sendish_and_block_nodes(Some(node), None) else {
        return false;
    };
    if send.ty != "send" {
        return false;
    }
    let Some((Some(receiver), method, _, _)) = deconstruct_send_node(send) else {
        return false;
    };
    if receiver.ty != "const" {
        return false;
    }
    let name = receiver.children.get(1).and_then(Value::sym).unwrap_or("");
    match module_name_from_node(receiver.child_node(0), name) {
        Some(t) if t.path.is_empty() => {
            (t.name == "Data" && method == "define") || (t.name == "Struct" && method == "new")
        }
        _ => false,
    }
}

/// `insert_type_node(node, comments)`. `comments` is shared and changed in place where Steep's
/// `delete_if` changes the hash it was given.
fn insert_type_node(node: Node, comments: &mut TypeComments, lines: &Lines) -> Node {
    if let (Some(first), Some(last)) = (first_line(&node, lines), last_line(&node, lines)) {
        if !(first..=last).any(|l| comments.contains_key(&l)) {
            return node;
        }
        let last_comment = comments.get(&last).cloned();
        if let Some(lc) = last_comment.filter(|c| c.kind == TypeCommentKind::Assertion) {
            match node.ty {
                "lvasgn" | "ivasgn" | "gvasgn" | "cvasgn" | "casgn" | "return" | "break"
                | "next" | "def" | "defs" | "kwargs" | "when" => {}
                "pair" => {
                    let mut node = node;
                    let mut it = std::mem::take(&mut node.children).into_iter();
                    let k = it.next().and_then(|v| match v {
                        Value::Node(n) => Some(*n),
                        _ => None,
                    });
                    let v = it.next().and_then(|v| match v {
                        Value::Node(n) => Some(*n),
                        _ => None,
                    });
                    let mut key_comments = except(comments, last);
                    let k = k.map(|k| insert_type_node(k, &mut key_comments, lines));
                    let v = v.map(|v| insert_type_node(v, comments, lines));
                    node.children = vec![Value::from(k), Value::from(v)];
                    return adjust_location(node);
                }
                "masgn" => {
                    let mut node = node;
                    if let Some(Value::Node(rhs)) = node.children.pop() {
                        let rhs = insert_type_node(*rhs, comments, lines);
                        node.children.push(Value::from(rhs));
                    }
                    return adjust_location(node);
                }
                "begin" if node.loc.get("begin").is_none() => {}
                "begin" => {
                    let mut child = except(comments, last);
                    let node = map_child_node(node, |c| insert_type_node(c, &mut child, lines));
                    return assertion_node(adjust_location(node), lc);
                }
                _ => {
                    let mut child = except(comments, last);
                    if let Some((None, name, _, _)) = deconstruct_send_node(&node)
                        && matches!(name, "attr_reader" | "attr_writer" | "attr_accessor")
                    {
                        let node = map_child_node(node, |c| insert_type_node(c, &mut child, lines));
                        return adjust_location(node);
                    }
                    let node = map_child_node(node, |c| insert_type_node(c, &mut child, lines));
                    return assertion_node(adjust_location(node), lc);
                }
            }
        } else if let Some(selector_line) = sendish_node(&node, lines)
            && let Some(comment) = comments
                .get(&selector_line)
                .filter(|c| c.kind == TypeCommentKind::Application)
                .cloned()
        {
            let mut child = except(comments, selector_line);
            let node = match node.ty {
                "block" => {
                    let mut node = node;
                    let children = std::mem::take(&mut node.children);
                    node.children = children
                        .into_iter()
                        .enumerate()
                        .map(|(i, c)| match c {
                            Value::Node(n) if i == 0 => Value::from(map_child_node(*n, |c| {
                                insert_type_node(c, &mut child, lines)
                            })),
                            Value::Node(n) => Value::from(insert_type_node(*n, &mut child, lines)),
                            v => v,
                        })
                        .collect();
                    node
                }
                "numblock" | "itblock" => {
                    let mut node = node;
                    let children = std::mem::take(&mut node.children);
                    node.children = children
                        .into_iter()
                        .enumerate()
                        .map(|(i, c)| match c {
                            Value::Node(n) if i == 0 => Value::from(map_child_node(*n, |c| {
                                insert_type_node(c, &mut child, lines)
                            })),
                            Value::Node(n) if i == 2 => {
                                Value::from(insert_type_node(*n, &mut child, lines))
                            }
                            v => v,
                        })
                        .collect();
                    node
                }
                _ => map_child_node(node, |c| insert_type_node(c, &mut child, lines)),
            };
            return type_application_node(adjust_location(node), comment);
        }
    }

    match node.ty {
        "class" => {
            let mut node = node;
            if let Some(Value::Node(body)) = node.children.get_mut(2) {
                let b = std::mem::replace(body.as_mut(), Node::new("nil", vec![], Map::none()));
                **body = insert_type_node(b, comments, lines);
            }
            adjust_location(node)
        }
        "module" => {
            let mut node = node;
            if let Some(Value::Node(body)) = node.children.get_mut(1) {
                let b = std::mem::replace(body.as_mut(), Node::new("nil", vec![], Map::none()));
                **body = insert_type_node(b, comments, lines);
            }
            adjust_location(node)
        }
        "def" | "defs" => {
            let (args_i, body_i) = if node.ty == "def" { (1, 2) } else { (2, 3) };
            let assertion_line = node
                .child_node(args_i)
                .and_then(|a| a.expression())
                .or_else(|| node.loc.get("name"))
                .map(|r| lines.line(r.end))
                .unwrap_or(0);
            let mut no_assertion = except(comments, assertion_line);
            let mut node = node;
            let mut children = std::mem::take(&mut node.children);
            for (i, c) in children.iter_mut().enumerate() {
                if let Value::Node(n) = c {
                    let inner =
                        std::mem::replace(n.as_mut(), Node::new("nil", vec![], Map::none()));
                    **n = if i == body_i {
                        insert_type_node(inner, comments, lines)
                    } else if i == args_i || (node.ty == "defs" && i == 0) {
                        insert_type_node(inner, &mut no_assertion, lines)
                    } else {
                        inner
                    };
                }
            }
            node.children = children;
            adjust_location(node)
        }
        _ => {
            if skip_arg_assertions(&node)
                && let (Some(first), Some(last)) =
                    (first_line(&node, lines), last_line(&node, lines))
            {
                comments.retain(|line, _| !(first < *line && *line < last));
                let node = map_child_node(node, |c| insert_type_node(c, comments, lines));
                return adjust_location(node);
            }
            adjust_location(map_child_node(node, |c| {
                insert_type_node(c, comments, lines)
            }))
        }
    }
}

/// `construct_mapping`: attaches to `node` and its descendants the annotations whose line falls
/// in each one's lines, and leaves the rest in `annotations`.
fn construct_mapping(
    node: &Node,
    annotations: &mut Vec<Annotation>,
    mapping: &mut HashMap<usize, Vec<Annotation>>,
    line_range: Option<(usize, usize)>,
    lines: &Lines,
    text: &[u8],
) {
    let line = |r: Option<Range>| r.map(|r| lines.line(r.start));
    let last = |r: Option<Range>| r.map(|r| lines.line(r.end));
    let node_last = |n: &Node| last_line(n, lines).unwrap_or(0);
    let src = |r: Range| &text[r.start..r.end];
    let mut recurse =
        |n: &Node, range: Option<(usize, usize)>, annotations: &mut Vec<Annotation>| {
            construct_mapping(n, annotations, mapping, range, lines, text);
        };

    match node.ty {
        "if" => {
            let (cond, truthy, falsy, loc) = deconstruct_if_node(node).unwrap();
            if loc.kind == MapKind::Ternary {
                for c in each_child_node(node) {
                    recurse(c, None, annotations);
                }
            } else {
                let keyword = loc.get("keyword").expect("if has a keyword");
                if loc.expression.map(|e| e.start) == Some(keyword.start) {
                    let cond = cond.expect("if has a condition");
                    recurse(cond, None, annotations);
                    let is_if = matches!(src(keyword), b"if" | b"elsif");
                    let then_range = || {
                        let start = last(loc.get("begin")).unwrap_or_else(|| node_last(cond));
                        let end = line(loc.get("else"))
                            .unwrap_or_else(|| last(loc.expression).unwrap_or(0));
                        (start, end)
                    };
                    let else_range = || {
                        let start = last(loc.get("else")).expect("else");
                        let end = last(loc.expression).unwrap_or(0);
                        (start, end)
                    };
                    if let Some(t) = truthy {
                        let r = if is_if { then_range() } else { else_range() };
                        recurse(t, Some(r), annotations);
                    }
                    if let Some(f) = falsy {
                        let r = if is_if { else_range() } else { then_range() };
                        recurse(f, Some(r), annotations);
                    }
                } else {
                    for c in each_child_node(node) {
                        recurse(c, None, annotations);
                    }
                }
            }
        }
        "while" | "until" => {
            let (cond, body, loc) = deconstruct_whileish_node(node).unwrap();
            let keyword = loc.get("keyword").expect("while has a keyword");
            if loc.expression.map(|e| e.start) == Some(keyword.start) {
                let cond = cond.expect("while has a condition");
                recurse(cond, None, annotations);
                if let Some(b) = body {
                    let r = (
                        node_last(cond),
                        line(loc.get("end")).expect("while has an end"),
                    );
                    recurse(b, Some(r), annotations);
                }
            } else {
                for c in each_child_node(node) {
                    recurse(c, None, annotations);
                }
            }
        }
        "while_post" | "until_post" => {
            let (cond, body, loc) = deconstruct_whileish_node(node).unwrap();
            if let Some(c) = cond {
                recurse(c, None, annotations);
            }
            if let Some(b) = body {
                let r = (
                    line(loc.expression).unwrap_or(0),
                    line(loc.get("keyword")).unwrap_or(0),
                );
                recurse(b, Some(r), annotations);
            }
        }
        "case" => {
            let (cond, whens, else_, loc) = deconstruct_case_node(node).unwrap();
            if let Some(c) = cond {
                recurse(c, None, annotations);
            }
            if let Some(e) = else_ {
                let r = (
                    last(loc.get("else")).expect("else"),
                    line(loc.get("end")).expect("end"),
                );
                recurse(e, Some(r), annotations);
            }
            for w in whens {
                if w.ty == "when" {
                    recurse(w, None, annotations);
                }
            }
        }
        "when" => {
            let (operands, body, loc) = deconstruct_when_node(node).unwrap();
            let last_cond = *operands.last().expect("when has a condition");
            for o in &operands {
                recurse(o, None, annotations);
            }
            if let Some(b) = body {
                let cond_end = last(loc.get("begin")).unwrap_or_else(|| node_last(last_cond) + 1);
                let r = (cond_end, node_last(b));
                recurse(b, Some(r), annotations);
            }
        }
        "rescue" => {
            let (_, _, else_, loc) = deconstruct_rescue_node(node).unwrap();
            if let Some(e) = else_ {
                let r = (
                    last(loc.get("else")).expect("else"),
                    last(loc.expression).unwrap_or(0),
                );
                recurse(e, Some(r), annotations);
            }
            for c in each_child_node(node) {
                recurse(c, None, annotations);
            }
        }
        _ => {
            for c in each_child_node(node) {
                recurse(c, None, annotations);
            }
        }
    }

    let own = matches!(
        node.ty,
        "def"
            | "module"
            | "class"
            | "block"
            | "numblock"
            | "itblock"
            | "ensure"
            | "defs"
            | "resbody"
    );
    let (associated, other): (Vec<Annotation>, Vec<Annotation>) =
        std::mem::take(annotations).into_iter().partition(|a| {
            if own {
                let (start, end) = (
                    line(node.expression()).unwrap_or(0),
                    last(node.expression()).unwrap_or(0),
                );
                start <= a.line && a.line < end
            } else if let Some((b, e)) = line_range {
                b <= a.line && a.line < e
            } else {
                false
            }
        });
    if !associated.is_empty() {
        mapping
            .entry(key(Some(node)))
            .or_default()
            .extend(associated);
    }
    *annotations = other;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::declared::Declared;

    fn parse(src: &str) -> Source {
        let d = Declared::new(&[]);
        let f = Factory::new(&d);
        Source::parse(src.as_bytes(), "a.rb", &f).unwrap()
    }

    fn mapping(s: &Source) -> Vec<String> {
        s.each_annotation()
            .iter()
            .map(|(n, a)| {
                let n = n.unwrap();
                let e = n.expression().unwrap();
                format!(
                    "{}@{}-{}: {}",
                    n.ty,
                    e.start,
                    e.end,
                    a.iter()
                        .map(|a| a.kind.class_name())
                        .collect::<Vec<_>>()
                        .join(",")
                )
            })
            .collect()
    }

    #[test]
    fn attaches_to_defs_and_branches() {
        let s = parse(
            "class A\n  # @type ivar @x: Integer\n  def foo\n    # @type var y: String\n    y = 1\n  end\nend\nif x\n  # @type var z: Integer\n  z\nelse\n  # @type var w: Integer\n  w\nend\n",
        );
        assert_eq!(
            mapping(&s),
            vec![
                "class@0-90: IvarType",
                "def@37-86: VarType",
                "send@123-124: VarType",
                "send@157-158: VarType"
            ]
        );
    }

    #[test]
    fn inserts_type_nodes() {
        let s = parse("x = [] #: Array[Integer]\nfoo(1) #$ String\n");
        let root = s.node.as_deref().unwrap();
        let tys: Vec<&str> = each_child_node(root).map(|n| n.ty).collect();
        assert_eq!(tys, vec!["lvasgn", "tapp"]);
        assert_eq!(
            root.child_node(0).unwrap().child_node(1).unwrap().ty,
            "assertion"
        );
    }
}
