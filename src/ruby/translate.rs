//! Builds the parser-gem tree from a prism tree, as `Prism::Translation::Parser34` does with
//! Steep's builder (`emit_lambda`, `emit_procarg0`, `emit_kwargs`, and `emit_forward_arg` on; the
//! other parser-gem switches off).
//!
//! The code follows the prism gem's `Translation::Parser::Compiler` method by method, and the
//! parser gem's `Builders::Default` for each builder call, so a difference can be traced to one
//! line of either. The parser gem's checks that only report errors are left out: Steep makes every
//! parse error fatal, and prism reports the same errors first.

use ruby_prism::{Location, Node as P};

use super::ast::{Map, MapKind, Node, Range, Value};

/// A token as the compiler hands it to the builder: its source text and range.
#[derive(Clone, Debug)]
struct Token {
    text: Vec<u8>,
    range: Range,
}

type Tok = Option<Token>;

fn r(loc: &Location<'_>) -> Range {
    Range::new(loc.start() as usize, loc.end() as usize)
}

fn bytes_str(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// `loc(token)`.
fn lc(t: &Tok) -> Option<Range> {
    t.as_ref().map(|t| t.range)
}

fn expr(n: &Node) -> Range {
    n.loc.expression.expect("a node with an expression")
}

fn expr_of(v: &Option<Node>) -> Option<Range> {
    v.as_ref().and_then(|n| n.loc.expression)
}

fn join_exprs(a: &Node, b: &Node) -> Range {
    expr(a).join(expr(b))
}

/// The call operator token: `.`, `&.`, or `::`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dot {
    Dot,
    AndDot,
    Colon2,
}

pub struct Translator<'s> {
    src: &'s [u8],
    /// The buffer name, which `__FILE__` becomes.
    path: String,
    forwarding: Vec<&'static str>,
    in_destructure: bool,
    in_pattern: bool,
}

/// `n(type, children, map)`.
fn n(ty: &'static str, children: Vec<Value>, loc: Map) -> Node {
    Node::new(ty, children, loc)
}

fn n0(ty: &'static str, loc: Map) -> Node {
    Node::new(ty, Vec::new(), loc)
}

fn vals(nodes: Vec<Node>) -> Vec<Value> {
    nodes.into_iter().map(Value::from).collect()
}

// ----- source maps (Builders::Default, private section) -----

fn token_map(t: &Tok) -> Map {
    Map::new(MapKind::Map, lc(t), &[])
}

fn expr_map(range: Option<Range>) -> Map {
    Map::new(MapKind::Map, range, &[])
}

fn unquoted_map(t: &Tok) -> Map {
    Map::new(MapKind::Collection, lc(t), &[])
}

fn prefix_string_map(t: &Tok) -> Map {
    let range = lc(t).unwrap();
    Map::new(
        MapKind::Collection,
        Some(range),
        &[("begin", Some(Range::new(range.start, range.start + 1)))],
    )
}

/// `collection_map`: `parts` holds the expression of each part, `None` for a nil part.
fn collection_map(begin_t: &Tok, parts: &[Option<Range>], end_t: &Tok) -> Map {
    let expr_l = if begin_t.is_none() || end_t.is_none() {
        if parts.iter().any(Option::is_some) {
            Some(parts[0].unwrap().join(parts[parts.len() - 1].unwrap()))
        } else if begin_t.is_some() {
            lc(begin_t)
        } else {
            lc(end_t)
        }
    } else {
        Some(lc(begin_t).unwrap().join(lc(end_t).unwrap()))
    };
    Map::new(
        MapKind::Collection,
        expr_l,
        &[("begin", lc(begin_t)), ("end", lc(end_t))],
    )
}

fn exprs(nodes: &[Node]) -> Vec<Option<Range>> {
    nodes.iter().map(|n| n.loc.expression).collect()
}

fn opt_exprs(nodes: &[Option<Node>]) -> Vec<Option<Range>> {
    nodes.iter().map(|n| expr_of(n)).collect()
}

fn string_map(begin_t: &Tok, parts: &[Node], end_t: &Tok) -> Map {
    if let Some(b) = begin_t {
        if b.text.starts_with(b"<<") {
            let expr_l = if !parts.is_empty() {
                join_exprs(&parts[0], &parts[parts.len() - 1])
            } else {
                let e = lc(end_t).unwrap();
                Range::new(e.start, e.start)
            };
            return Map::new(
                MapKind::Heredoc,
                Some(b.range),
                &[("heredoc_body", Some(expr_l)), ("heredoc_end", lc(end_t))],
            );
        }
    }
    collection_map(begin_t, &exprs(parts), end_t)
}

fn constant_map(scope: Option<&Node>, colon2_t: &Tok, name_t: &Tok) -> Map {
    let name = lc(name_t).unwrap();
    let expr_l = match scope {
        None => name,
        Some(s) => expr(s).join(name),
    };
    Map::new(
        MapKind::Constant,
        Some(expr_l),
        &[("double_colon", lc(colon2_t)), ("name", Some(name))],
    )
}

fn variable_map(t: &Tok) -> Map {
    Map::new(MapKind::Variable, lc(t), &[("name", lc(t))])
}

fn binary_op_map(l: &Node, op_t: &Tok, rr: &Node) -> Map {
    Map::new(
        MapKind::Operator,
        Some(join_exprs(l, rr)),
        &[("operator", lc(op_t))],
    )
}

fn unary_op_map(op_t: &Tok, arg: Option<&Node>) -> Map {
    let op = lc(op_t).unwrap();
    let expr_l = match arg {
        None => op,
        Some(a) => op.join(expr(a)),
    };
    Map::new(MapKind::Operator, Some(expr_l), &[("operator", Some(op))])
}

fn range_map(start: Option<&Node>, op_t: &Tok, end: Option<&Node>) -> Map {
    let op = lc(op_t).unwrap();
    let expr_l = match (start, end) {
        (Some(s), Some(e)) => join_exprs(s, e),
        (Some(s), None) => expr(s).join(op),
        (None, Some(e)) => op.join(expr(e)),
        (None, None) => op,
    };
    Map::new(MapKind::Operator, Some(expr_l), &[("operator", Some(op))])
}

fn arg_prefix_map(op_t: &Tok, name_t: &Tok) -> Map {
    let op = lc(op_t).unwrap();
    let expr_l = match lc(name_t) {
        None => op,
        Some(n) => op.join(n),
    };
    Map::new(MapKind::Variable, Some(expr_l), &[("name", lc(name_t))])
}

fn kwarg_map(name_t: &Tok, value: Option<&Node>) -> Map {
    let label = lc(name_t).unwrap();
    let name = Range::new(label.start, label.end - 1);
    let expr_l = match value {
        Some(v) => label.join(expr(v)),
        None => label,
    };
    Map::new(MapKind::Variable, Some(expr_l), &[("name", Some(name))])
}

fn module_definition_map(
    keyword_t: &Tok,
    name: Option<&Node>,
    operator_t: &Tok,
    end_t: &Tok,
) -> Map {
    let k = lc(keyword_t).unwrap();
    let e = lc(end_t).unwrap();
    Map::new(
        MapKind::Definition,
        Some(k.join(e)),
        &[
            ("keyword", Some(k)),
            ("operator", lc(operator_t)),
            ("name", name.and_then(|n| n.loc.expression)),
            ("end", Some(e)),
        ],
    )
}

fn definition_map(keyword_t: &Tok, operator_t: &Tok, name_t: &Tok, end_t: &Tok) -> Map {
    let k = lc(keyword_t).unwrap();
    let e = lc(end_t).unwrap();
    Map::new(
        MapKind::MethodDefinition,
        Some(k.join(e)),
        &[
            ("keyword", Some(k)),
            ("operator", lc(operator_t)),
            ("name", lc(name_t)),
            ("end", Some(e)),
        ],
    )
}

fn endless_definition_map(
    keyword_t: &Tok,
    operator_t: &Tok,
    name_t: &Tok,
    assignment_t: &Tok,
    body: &Node,
) -> Map {
    let k = lc(keyword_t).unwrap();
    Map::new(
        MapKind::MethodDefinition,
        Some(k.join(expr(body))),
        &[
            ("keyword", Some(k)),
            ("operator", lc(operator_t)),
            ("name", lc(name_t)),
            ("assignment", lc(assignment_t)),
        ],
    )
}

fn send_map(
    receiver: Option<&Node>,
    dot: Option<Range>,
    selector_t: &Tok,
    begin_t: &Tok,
    args: &[Node],
    end_t: &Tok,
) -> Map {
    let begin_l = match receiver {
        Some(rcv) => Some(expr(rcv)),
        None => lc(selector_t),
    };
    let end_l = if end_t.is_some() {
        lc(end_t)
    } else if let Some(last) = args.last() {
        Some(expr(last))
    } else {
        lc(selector_t)
    };
    let expression = match (begin_l, end_l) {
        (Some(b), Some(e)) => Some(b.join(e)),
        _ => None,
    };
    Map::new(
        MapKind::Send,
        expression,
        &[
            ("dot", dot),
            ("selector", lc(selector_t)),
            ("begin", lc(begin_t)),
            ("end", lc(end_t)),
        ],
    )
}

fn send_binary_op_map(lhs: &Node, selector_t: &Tok, rhs: &Node) -> Map {
    Map::new(
        MapKind::Send,
        Some(join_exprs(lhs, rhs)),
        &[("selector", lc(selector_t))],
    )
}

fn send_unary_op_map(selector_t: &Tok, arg: Option<&Node>) -> Map {
    let s = lc(selector_t).unwrap();
    let expr_l = match arg {
        None => s,
        Some(a) => s.join(expr(a)),
    };
    Map::new(MapKind::Send, Some(expr_l), &[("selector", Some(s))])
}

fn send_index_map(receiver: &Node, lbrack_t: &Tok, rbrack_t: &Tok) -> Map {
    let selector = lc(lbrack_t).unwrap().join(lc(rbrack_t).unwrap());
    Map::new(
        MapKind::Send,
        Some(expr(receiver).join(lc(rbrack_t).unwrap())),
        &[("selector", Some(selector))],
    )
}

fn block_map(receiver_l: Range, begin_t: &Tok, end_t: &Tok) -> Map {
    Map::new(
        MapKind::Collection,
        Some(receiver_l.join(lc(end_t).unwrap())),
        &[("begin", lc(begin_t)), ("end", lc(end_t))],
    )
}

/// `keyword_map`: `args` holds each argument's expression, `None` for a nil one.
fn keyword_map(keyword_t: &Tok, begin_t: &Tok, args: &[Option<Range>], end_t: &Tok) -> Map {
    let k = lc(keyword_t).unwrap();
    let end_l = if end_t.is_some() {
        lc(end_t).unwrap()
    } else if !args.is_empty() && args[args.len() - 1].is_some() {
        args[args.len() - 1].unwrap()
    } else if args.len() > 1 {
        args[args.len() - 2].unwrap()
    } else {
        k
    };
    Map::new(
        MapKind::Keyword,
        Some(k.join(end_l)),
        &[
            ("keyword", Some(k)),
            ("begin", lc(begin_t)),
            ("end", lc(end_t)),
        ],
    )
}

fn keyword_mod_map(pre: &Node, keyword_t: &Tok, post: &Node) -> Map {
    Map::new(
        MapKind::Keyword,
        Some(join_exprs(pre, post)),
        &[("keyword", lc(keyword_t))],
    )
}

#[allow(clippy::too_many_arguments)]
fn condition_map(
    keyword_t: &Tok,
    cond: Option<&Node>,
    begin_t: &Tok,
    body: Option<&Node>,
    else_t: &Tok,
    else_e: Option<&Node>,
    end_t: &Tok,
) -> Map {
    let end_l = if end_t.is_some() {
        lc(end_t)
    } else if let Some(e) = else_e.and_then(|e| e.loc.expression) {
        Some(e)
    } else if else_t.is_some() {
        lc(else_t)
    } else if let Some(b) = body.and_then(|b| b.loc.expression) {
        Some(b)
    } else if begin_t.is_some() {
        lc(begin_t)
    } else {
        cond.and_then(|c| c.loc.expression)
    };
    let k = lc(keyword_t).unwrap();
    Map::new(
        MapKind::Condition,
        Some(match end_l {
            Some(e) => k.join(e),
            None => k,
        }),
        &[
            ("keyword", Some(k)),
            ("begin", lc(begin_t)),
            ("else", lc(else_t)),
            ("end", lc(end_t)),
        ],
    )
}

fn eh_keyword_map(
    compstmt: Option<&Node>,
    keyword_t: &Tok,
    bodies: &[Option<Range>],
    else_t: &Tok,
    else_e: Option<&Node>,
) -> Map {
    let begin_l = match compstmt {
        None => match keyword_t {
            None => bodies[0].unwrap(),
            Some(k) => k.range,
        },
        Some(c) => expr(c),
    };
    let end_l = if else_t.is_some() {
        match else_e {
            None => lc(else_t).unwrap(),
            Some(e) => expr(e),
        }
    } else if let Some(Some(last)) = bodies.last() {
        *last
    } else {
        lc(keyword_t).unwrap()
    };
    Map::new(
        MapKind::Condition,
        Some(begin_l.join(end_l)),
        &[("keyword", lc(keyword_t)), ("else", lc(else_t))],
    )
}

fn rescue_body_map(
    keyword_t: &Tok,
    exc_list: Option<&Node>,
    assoc_t: &Tok,
    exc_var: Option<&Node>,
    then_t: &Tok,
    body: Option<&Node>,
) -> Map {
    let k = lc(keyword_t).unwrap();
    let end_l = body
        .and_then(|b| b.loc.expression)
        .or_else(|| lc(then_t))
        .or_else(|| exc_var.and_then(|v| v.loc.expression))
        .or_else(|| exc_list.and_then(|v| v.loc.expression))
        .unwrap_or(k);
    Map::new(
        MapKind::RescueBody,
        Some(k.join(end_l)),
        &[
            ("keyword", Some(k)),
            ("assoc", lc(assoc_t)),
            ("begin", lc(then_t)),
        ],
    )
}

fn guard_map(keyword_t: &Tok, body: &Node) -> Map {
    let k = lc(keyword_t).unwrap();
    Map::new(
        MapKind::Keyword,
        Some(k.join(expr(body))),
        &[("keyword", Some(k))],
    )
}

fn ternary_map(cond: &Node, question_t: &Tok, colon_t: &Tok, else_e: &Node) -> Map {
    Map::new(
        MapKind::Ternary,
        Some(join_exprs(cond, else_e)),
        &[("question", lc(question_t)), ("colon", lc(colon_t))],
    )
}

fn for_map(keyword_t: &Tok, in_t: &Tok, begin_t: &Tok, end_t: &Tok) -> Map {
    let k = lc(keyword_t).unwrap();
    Map::new(
        MapKind::For,
        Some(k.join(lc(end_t).unwrap())),
        &[
            ("keyword", Some(k)),
            ("in", lc(in_t)),
            ("begin", lc(begin_t)),
            ("end", lc(end_t)),
        ],
    )
}

/// `rewrite_hash_args_to_kwargs`.
fn rewrite_kwargs(args: &mut [Node]) {
    fn kwargs(n: &Node) -> bool {
        n.ty == "hash" && n.loc.get("begin").is_none() && n.loc.get("end").is_none()
    }
    let len = args.len();
    if len > 0 && kwargs(&args[len - 1]) {
        args[len - 1].ty = "kwargs";
    } else if len > 1 && args[len - 1].ty == "block_pass" && kwargs(&args[len - 2]) {
        args[len - 2].ty = "kwargs";
    }
}

/// `check_condition`.
fn check_condition(cond: Node) -> Node {
    match cond.ty {
        "begin" if cond.children.len() == 1 => {
            let Node {
                ty,
                mut children,
                loc,
            } = cond;
            if let Some(Value::Node(inner)) = children.pop() {
                children.push(Value::from(check_condition(*inner)));
            } else {
                children.push(Value::Nil);
            }
            Node { ty, children, loc }
        }
        "and" | "or" => {
            let Node { ty, children, loc } = cond;
            let children = children
                .into_iter()
                .map(|c| match c {
                    Value::Node(inner) => Value::from(check_condition(*inner)),
                    other => other,
                })
                .collect();
            Node { ty, children, loc }
        }
        "irange" | "erange" => {
            let ty = if cond.ty == "irange" {
                "iflipflop"
            } else {
                "eflipflop"
            };
            let Node { children, loc, .. } = cond;
            let children = children
                .into_iter()
                .map(|c| match c {
                    Value::Node(inner) => Value::from(check_condition(*inner)),
                    other => other,
                })
                .collect();
            Node { ty, children, loc }
        }
        "regexp" => {
            let e = cond.loc.expression;
            n("match_current_line", vec![Value::from(cond)], expr_map(e))
        }
        _ => cond,
    }
}

fn collapse_string_parts(parts: &[Node]) -> bool {
    parts.len() == 1 && matches!(parts[0].ty, "str" | "dstr")
}

/// A big integer from prism's little-endian 32-bit digits, in decimal.
fn integer_string(int: &ruby_prism::Integer<'_>) -> String {
    let (negative, digits) = int.to_u32_digits();
    let mut words: Vec<u32> = digits.to_vec();
    if words.iter().all(|&w| w == 0) {
        return "0".to_string();
    }
    let mut out = Vec::new();
    while words.iter().any(|&w| w != 0) {
        let mut rem: u64 = 0;
        for w in words.iter_mut().rev() {
            let cur = (rem << 32) | *w as u64;
            *w = (cur / 1_000_000_000) as u32;
            rem = cur % 1_000_000_000;
        }
        out.push(rem as u32);
    }
    let mut s = String::new();
    if negative {
        s.push('-');
    }
    s.push_str(&out.last().unwrap().to_string());
    for chunk in out.iter().rev().skip(1) {
        s.push_str(&format!("{chunk:09}"));
    }
    s
}

fn gcd(a: u128, b: u128) -> u128 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// `Rational(num, den)`, reduced when both fit in 128 bits.
fn rational(num: String, den: String) -> Value {
    let negative = num.starts_with('-');
    let digits = num.trim_start_matches('-');
    match (digits.parse::<u128>(), den.parse::<u128>()) {
        (Ok(a), Ok(b)) if b != 0 => {
            let g = gcd(a, b).max(1);
            let a = (a / g).to_string();
            Value::Rational(
                if negative && a != "0" {
                    format!("-{a}")
                } else {
                    a
                },
                (b / g).to_string(),
            )
        }
        _ => Value::Rational(num, den),
    }
}

/// The text of the line before `offset`: `Location#start_line_slice`.
fn line_start(src: &[u8], offset: usize) -> usize {
    src[..offset]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1)
}

impl<'s> Translator<'s> {
    pub fn new(src: &'s [u8], path: &str) -> Translator<'s> {
        Translator {
            src,
            path: path.to_string(),
            forwarding: Vec::new(),
            in_destructure: false,
            in_pattern: false,
        }
    }

    fn tok(&self, loc: Option<Location<'_>>) -> Tok {
        loc.map(|l| Token {
            text: l.as_slice().to_vec(),
            range: r(&l),
        })
    }

    fn tok_r(&self, range: Range) -> Tok {
        Some(Token {
            text: self.src[range.start..range.end].to_vec(),
            range,
        })
    }

    fn tok_v(&self, text: &[u8], range: Range) -> Tok {
        Some(Token {
            text: text.to_vec(),
            range,
        })
    }

    fn slice(&self, range: Range) -> &'s [u8] {
        &self.src[range.start..range.end]
    }

    /// `srange_semicolon`: a `;` after `start`, with only spaces before it, as a token.
    fn srange_semicolon(&self, start: usize, end: Option<usize>) -> Tok {
        let end = end.unwrap_or(self.src.len()).min(self.src.len());
        if start > end {
            return None;
        }
        let s = &self.src[start..end];
        let mut i = 0;
        while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\x0b') {
            i += 1;
        }
        if i < s.len() && s[i] == b';' {
            let fin = start + i + 1;
            return self.tok_v(b";", Range::new(fin - 1, fin));
        }
        None
    }

    fn with<T>(
        &mut self,
        forwarding: Option<Vec<&'static str>>,
        in_destructure: Option<bool>,
        in_pattern: Option<bool>,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let saved = (
            self.forwarding.clone(),
            self.in_destructure,
            self.in_pattern,
        );
        if let Some(fw) = forwarding {
            self.forwarding = fw;
        }
        if let Some(d) = in_destructure {
            self.in_destructure = d;
        }
        if let Some(p) = in_pattern {
            self.in_pattern = p;
        }
        let out = f(self);
        self.forwarding = saved.0;
        self.in_destructure = saved.1;
        self.in_pattern = saved.2;
        out
    }

    // ----- builder: literals -----

    fn b_numeric(&self, ty: &'static str, value: Value, range: Range) -> Node {
        n(
            ty,
            vec![value],
            Map::new(MapKind::Operator, Some(range), &[]),
        )
    }

    fn b_string_internal(&self, t: &Tok) -> Node {
        n(
            "str",
            vec![Value::Str(t.as_ref().unwrap().text.clone())],
            unquoted_map(t),
        )
    }

    fn b_string_compose(&self, begin_t: &Tok, parts: Vec<Node>, end_t: &Tok) -> Node {
        if collapse_string_parts(&parts) {
            if begin_t.is_none() && end_t.is_none() {
                parts.into_iter().next().unwrap()
            } else {
                let map = string_map(begin_t, &parts, end_t);
                let first = parts.into_iter().next().unwrap();
                n("str", first.children, map)
            }
        } else {
            let map = string_map(begin_t, &parts, end_t);
            n("dstr", vals(parts), map)
        }
    }

    fn b_symbol_compose(&self, begin_t: &Tok, parts: Vec<Node>, end_t: &Tok) -> Node {
        if collapse_string_parts(&parts) {
            let s = parts.into_iter().next().unwrap();
            let map = collection_map(begin_t, &[s.loc.expression], end_t);
            let name = match &s.children[0] {
                Value::Str(b) => super::ast::symbol_name(b),
                _ => String::new(),
            };
            // A collapsed `dstr` has no single value; the parser gem would raise on it too.
            n("sym", vec![Value::Sym(name)], map)
        } else {
            let map = collection_map(begin_t, &exprs(&parts), end_t);
            n("dsym", vals(parts), map)
        }
    }

    fn b_xstring_compose(&self, begin_t: &Tok, parts: Vec<Node>, end_t: &Tok) -> Node {
        let map = string_map(begin_t, &parts, end_t);
        n("xstr", vals(parts), map)
    }

    fn b_regexp_compose(
        &self,
        begin_t: &Tok,
        mut parts: Vec<Node>,
        end_t: &Tok,
        options: Node,
    ) -> Node {
        let b = lc(begin_t).unwrap();
        let map = Map::new(
            MapKind::Collection,
            Some(b.join(expr(&options))),
            &[("begin", Some(b)), ("end", lc(end_t))],
        );
        parts.push(options);
        n("regexp", vals(parts), map)
    }

    fn b_regexp_options(&self, t: &Tok) -> Node {
        let mut chars: Vec<char> = bytes_str(&t.as_ref().unwrap().text).chars().collect();
        chars.sort();
        chars.dedup();
        n(
            "regopt",
            chars
                .into_iter()
                .map(|c| Value::Sym(c.to_string()))
                .collect(),
            token_map(t),
        )
    }

    fn b_array(&self, begin_t: &Tok, elements: Vec<Node>, end_t: &Tok) -> Node {
        let map = collection_map(begin_t, &exprs(&elements), end_t);
        n("array", vals(elements), map)
    }

    fn b_splat(&self, star_t: &Tok, arg: Option<Node>) -> Node {
        match arg {
            None => n0("splat", unary_op_map(star_t, None)),
            Some(a) => {
                let map = unary_op_map(star_t, Some(&a));
                n("splat", vec![Value::from(a)], map)
            }
        }
    }

    fn b_pair(&self, key: Node, assoc_t: &Tok, value: Node) -> Node {
        let map = binary_op_map(&key, assoc_t, &value);
        n("pair", vec![Value::from(key), Value::from(value)], map)
    }

    fn b_pair_keyword(&self, key_t: &Tok, value: Node) -> Node {
        let key_range = lc(key_t).unwrap();
        let key_l = Range::new(key_range.start, key_range.end - 1);
        let colon_l = Range::new(key_range.end - 1, key_range.end);
        let key = n(
            "sym",
            vec![Value::Sym(bytes_str(&key_t.as_ref().unwrap().text))],
            Map::new(MapKind::Collection, Some(key_l), &[]),
        );
        let pair_map = Map::new(
            MapKind::Operator,
            Some(key_range.join(expr(&value))),
            &[("operator", Some(colon_l))],
        );
        n("pair", vec![Value::from(key), Value::from(value)], pair_map)
    }

    fn b_pair_quoted(&self, begin_t: &Tok, parts: Vec<Node>, end_t: &Tok, value: Node) -> Node {
        let end_l = lc(end_t).unwrap();
        let quote_l = Range::new(end_l.end - 2, end_l.end - 1);
        let colon_l = Range::new(end_l.end - 1, end_l.end);
        let new_end = Some(Token {
            text: end_t.as_ref().unwrap().text.clone(),
            range: quote_l,
        });
        let pair_map = Map::new(
            MapKind::Operator,
            Some(lc(begin_t).unwrap().join(expr(&value))),
            &[("operator", Some(colon_l))],
        );
        let key = self.b_symbol_compose(begin_t, parts, &new_end);
        n("pair", vec![Value::from(key), Value::from(value)], pair_map)
    }

    fn b_associate(&self, begin_t: &Tok, pairs: Vec<Node>, end_t: &Tok) -> Node {
        let map = collection_map(begin_t, &exprs(&pairs), end_t);
        n("hash", vals(pairs), map)
    }

    fn b_ident(&self, t: &Tok) -> Node {
        n(
            "ident",
            vec![Value::Sym(bytes_str(&t.as_ref().unwrap().text))],
            variable_map(t),
        )
    }

    fn b_var(&self, ty: &'static str, t: &Tok) -> Node {
        n(
            ty,
            vec![Value::Sym(bytes_str(&t.as_ref().unwrap().text))],
            variable_map(t),
        )
    }

    fn b_const(&self, name: &str, range: Range) -> Node {
        let t = self.tok_v(name.as_bytes(), range);
        n(
            "const",
            vec![Value::Nil, Value::Sym(name.to_string())],
            constant_map(None, &None, &t),
        )
    }

    fn b_assignable(&self, node: Node) -> Node {
        match node.ty {
            "cvar" => node.updated("cvasgn"),
            "ivar" => node.updated("ivasgn"),
            "gvar" => node.updated("gvasgn"),
            "const" => node.updated("casgn"),
            "ident" => node.updated("lvasgn"),
            _ => node,
        }
    }

    fn b_assign(&self, lhs: Node, eql_t: &Tok, rhs: Node) -> Node {
        let e = join_exprs(&lhs, &rhs);
        let Node {
            ty,
            mut children,
            loc,
        } = lhs;
        let loc = loc.with("operator", lc(eql_t)).with_expression(Some(e));
        children.push(Value::from(rhs));
        Node { ty, children, loc }
    }

    fn b_op_assign(&self, lhs: Node, op: &[u8], op_range: Range, rhs: Node) -> Node {
        let e = join_exprs(&lhs, &rhs);
        let map = lhs
            .loc
            .clone()
            .with("operator", Some(op_range))
            .with_expression(Some(e));
        let lhs = if lhs.ty == "index" {
            lhs.updated("indexasgn")
        } else {
            lhs
        };
        match op {
            b"&&" => n("and_asgn", vec![Value::from(lhs), Value::from(rhs)], map),
            b"||" => n("or_asgn", vec![Value::from(lhs), Value::from(rhs)], map),
            _ => n(
                "op_asgn",
                vec![
                    Value::from(lhs),
                    Value::Sym(bytes_str(op)),
                    Value::from(rhs),
                ],
                map,
            ),
        }
    }

    fn b_args(&self, begin_t: &Tok, args: Vec<Node>, end_t: &Tok) -> Node {
        let map = collection_map(begin_t, &exprs(&args), end_t);
        n("args", vals(args), map)
    }

    fn b_call_method(
        &self,
        receiver: Option<Node>,
        dot: Option<(Dot, Range)>,
        selector: Option<(String, Range)>,
        lparen_t: &Tok,
        mut args: Vec<Node>,
        rparen_t: &Tok,
    ) -> Node {
        let ty = if matches!(dot, Some((Dot::AndDot, _))) {
            "csend"
        } else {
            "send"
        };
        rewrite_kwargs(&mut args);
        let selector_t = selector.as_ref().map(|(s, r)| Token {
            text: s.as_bytes().to_vec(),
            range: *r,
        });
        let map = send_map(
            receiver.as_ref(),
            dot.map(|d| d.1),
            &selector_t,
            lparen_t,
            &args,
            rparen_t,
        );
        let name = match &selector {
            None => "call".to_string(),
            Some((s, _)) => s.clone(),
        };
        let mut children = vec![Value::from(receiver), Value::Sym(name)];
        children.extend(vals(args));
        n(ty, children, map)
    }

    fn b_attr_asgn(
        &self,
        receiver: Option<Node>,
        dot: Option<(Dot, Range)>,
        selector_t: &Tok,
    ) -> Node {
        let ty = if matches!(dot, Some((Dot::AndDot, _))) {
            "csend"
        } else {
            "send"
        };
        let name = format!("{}=", bytes_str(&selector_t.as_ref().unwrap().text));
        let map = send_map(
            receiver.as_ref(),
            dot.map(|d| d.1),
            selector_t,
            &None,
            &[],
            &None,
        );
        n(ty, vec![Value::from(receiver), Value::Sym(name)], map)
    }

    fn b_index(
        &self,
        receiver: Node,
        lbrack_t: &Tok,
        mut indexes: Vec<Node>,
        rbrack_t: &Tok,
        name: &str,
    ) -> Node {
        rewrite_kwargs(&mut indexes);
        let map = send_index_map(&receiver, lbrack_t, rbrack_t);
        let mut children = vec![Value::from(receiver), Value::Sym(name.to_string())];
        children.extend(vals(indexes));
        n("send", children, map)
    }

    fn b_keyword_cmd(
        &self,
        ty: &'static str,
        keyword_t: &Tok,
        lparen_t: &Tok,
        mut args: Vec<Node>,
        rparen_t: &Tok,
    ) -> Node {
        if ty == "yield" || ty == "super" {
            rewrite_kwargs(&mut args);
        }
        let map = keyword_map(keyword_t, lparen_t, &exprs(&args), rparen_t);
        n(ty, vals(args), map)
    }

    fn b_block(
        &self,
        call: Node,
        begin_t: &Tok,
        args: Value,
        body: Option<Node>,
        end_t: &Tok,
    ) -> Node {
        let (block_type, args) = match &args {
            Value::Node(a) if a.ty == "numargs" => ("numblock", a.children[0].clone()),
            Value::Node(a) if a.ty == "itarg" => ("itblock", Value::Sym("it".to_string())),
            _ => ("block", args),
        };
        if matches!(
            call.ty,
            "send" | "csend" | "index" | "super" | "zsuper" | "lambda"
        ) {
            let map = block_map(expr(&call), begin_t, end_t);
            n(
                block_type,
                vec![Value::from(call), args, Value::from(body)],
                map,
            )
        } else {
            let Node { ty, children, loc } = call;
            let actual = children.into_iter().next().and_then(|v| match v {
                Value::Node(n) => Some(*n),
                _ => None,
            });
            let actual = actual.expect("a keyword command with a call");
            let map = block_map(expr(&actual), begin_t, end_t);
            let block = n(
                block_type,
                vec![Value::from(actual), args, Value::from(body)],
                map,
            );
            let e = loc.expression.unwrap().join(expr(&block));
            n(ty, vec![Value::from(block)], loc.with_expression(Some(e)))
        }
    }

    fn b_begin(&self, begin_t: &Tok, body: Option<Node>, end_t: &Tok) -> Node {
        match body {
            None => n0("begin", collection_map(begin_t, &[], end_t)),
            Some(b)
                if b.ty == "mlhs"
                    || (b.ty == "begin"
                        && b.loc.get("begin").is_none()
                        && b.loc.get("end").is_none()) =>
            {
                let map = collection_map(begin_t, &opt_child_exprs(&b.children), end_t);
                n(b.ty, b.children, map)
            }
            Some(b) => {
                let map = collection_map(begin_t, &[b.loc.expression], end_t);
                n("begin", vec![Value::from(b)], map)
            }
        }
    }

    fn b_begin_keyword(&self, begin_t: &Tok, body: Option<Node>, end_t: &Tok) -> Node {
        match body {
            None => n0("kwbegin", collection_map(begin_t, &[], end_t)),
            Some(b)
                if b.ty == "begin"
                    && b.loc.get("begin").is_none()
                    && b.loc.get("end").is_none() =>
            {
                let map = collection_map(begin_t, &opt_child_exprs(&b.children), end_t);
                n("kwbegin", b.children, map)
            }
            Some(b) => {
                let map = collection_map(begin_t, &[b.loc.expression], end_t);
                n("kwbegin", vec![Value::from(b)], map)
            }
        }
    }

    fn b_compstmt(&self, mut statements: Vec<Node>) -> Option<Node> {
        match statements.len() {
            0 => None,
            1 => statements.pop(),
            _ => {
                let map = collection_map(&None, &exprs(&statements), &None);
                Some(n("begin", vals(statements), map))
            }
        }
    }

    fn b_begin_body(
        &self,
        compound: Option<Node>,
        rescue_bodies: Vec<Node>,
        else_t: &Tok,
        else_: Option<Node>,
        ensure_t: &Tok,
        ensure_: Option<Node>,
    ) -> Option<Node> {
        let mut compound = compound;
        if !rescue_bodies.is_empty() {
            let bodies_exprs: Vec<Option<Range>> =
                rescue_bodies.iter().map(|b| b.loc.expression).collect();
            if else_t.is_some() {
                let map = eh_keyword_map(
                    compound.as_ref(),
                    &None,
                    &bodies_exprs,
                    else_t,
                    else_.as_ref(),
                );
                let mut children = vec![Value::from(compound)];
                children.extend(vals(rescue_bodies));
                children.push(Value::from(else_));
                compound = Some(n("rescue", children, map));
            } else {
                let map = eh_keyword_map(compound.as_ref(), &None, &bodies_exprs, &None, None);
                let mut children = vec![Value::from(compound)];
                children.extend(vals(rescue_bodies));
                children.push(Value::Nil);
                compound = Some(n("rescue", children, map));
            }
        } else if else_t.is_some() {
            let mut statements: Vec<Value> = Vec::new();
            if let Some(c) = compound {
                if c.ty == "begin" {
                    statements.extend(c.children);
                } else {
                    statements.push(Value::from(c));
                }
            }
            let else_expr = expr_of(&else_);
            let else_begin = n(
                "begin",
                vec![Value::from(else_)],
                collection_map(else_t, &[else_expr], &None),
            );
            statements.push(Value::from(else_begin));
            let map = collection_map(&None, &opt_child_exprs(&statements), &None);
            compound = Some(n("begin", statements, map));
        }
        if ensure_t.is_some() {
            let ensure_expr = expr_of(&ensure_);
            let map = eh_keyword_map(compound.as_ref(), ensure_t, &[ensure_expr], &None, None);
            compound = Some(n(
                "ensure",
                vec![Value::from(compound), Value::from(ensure_)],
                map,
            ));
        }
        compound
    }

    // ----- the compiler -----

    pub fn visit_opt(&mut self, node: Option<P<'_>>) -> Option<Node> {
        node.and_then(|n| self.visit(&n))
    }

    fn visit_all(&mut self, list: &ruby_prism::NodeList<'_>) -> Vec<Node> {
        let mut out = Vec::new();
        for n in list {
            if let Some(v) = self.visit(&n) {
                out.push(v);
            }
        }
        out
    }

    fn visit_stmts(&mut self, s: Option<ruby_prism::StatementsNode<'_>>) -> Option<Node> {
        s.and_then(|s| self.visit(&s.as_node()))
    }

    fn call_dot(&self, loc: Option<Location<'_>>) -> Option<(Dot, Range)> {
        loc.map(|l| {
            let d = match l.as_slice() {
                b"." => Dot::Dot,
                b"&." => Dot::AndDot,
                _ => Dot::Colon2,
            };
            (d, r(&l))
        })
    }

    fn op_token(&self, loc: &Location<'_>) -> (Vec<u8>, Range) {
        let s = loc.as_slice();
        let s = s.strip_suffix(b"=").unwrap_or(s);
        (s.to_vec(), r(loc))
    }

    /// Visits one node. Prism's statements, programs, and a few wrappers may produce nothing.
    pub fn visit(&mut self, node: &P<'_>) -> Option<Node> {
        Some(match node {
            P::AliasMethodNode { .. } => {
                let x = node.as_alias_method_node().unwrap();
                let k = self.tok(Some(x.keyword_loc()));
                let a = self.visit(&x.new_name()).unwrap();
                let b = self.visit(&x.old_name()).unwrap();
                let map = keyword_map(&k, &None, &[a.loc.expression, b.loc.expression], &None);
                n("alias", vec![Value::from(a), Value::from(b)], map)
            }
            P::AliasGlobalVariableNode { .. } => {
                let x = node.as_alias_global_variable_node().unwrap();
                let k = self.tok(Some(x.keyword_loc()));
                let a = self.visit(&x.new_name()).unwrap();
                let b = self.visit(&x.old_name()).unwrap();
                let map = keyword_map(&k, &None, &[a.loc.expression, b.loc.expression], &None);
                n("alias", vec![Value::from(a), Value::from(b)], map)
            }
            P::AlternationPatternNode { .. } => {
                let x = node.as_alternation_pattern_node().unwrap();
                let a = self.visit(&x.left()).unwrap();
                let b = self.visit(&x.right()).unwrap();
                let map = binary_op_map(&a, &self.tok(Some(x.operator_loc())), &b);
                n("match_alt", vec![Value::from(a), Value::from(b)], map)
            }
            P::AndNode { .. } => {
                let x = node.as_and_node().unwrap();
                let a = self.visit(&x.left()).unwrap();
                let b = self.visit(&x.right()).unwrap();
                let map = binary_op_map(&a, &self.tok(Some(x.operator_loc())), &b);
                n("and", vec![Value::from(a), Value::from(b)], map)
            }
            P::OrNode { .. } => {
                let x = node.as_or_node().unwrap();
                let a = self.visit(&x.left()).unwrap();
                let b = self.visit(&x.right()).unwrap();
                let map = binary_op_map(&a, &self.tok(Some(x.operator_loc())), &b);
                n("or", vec![Value::from(a), Value::from(b)], map)
            }
            P::ArrayNode { .. } => self.visit_array(node),
            P::ArrayPatternNode { .. } => self.visit_array_pattern(node),
            P::ArgumentsNode { .. } => unreachable!("arguments are visited through their parent"),
            P::AssocNode { .. } => self.visit_assoc(node),
            P::AssocSplatNode { .. } => {
                let x = node.as_assoc_splat_node().unwrap();
                let op = self.tok(Some(x.operator_loc()));
                if self.in_pattern {
                    let name = x.value().map(|v| v.location());
                    self.b_match_rest(&op, &self.tok(name))
                } else if x.value().is_none() && self.forwarding.contains(&"**") {
                    n0("forwarded_kwrestarg", token_map(&op))
                } else {
                    let v = self.visit_opt(x.value()).unwrap();
                    let map = unary_op_map(&op, Some(&v));
                    n("kwsplat", vec![Value::from(v)], map)
                }
            }
            P::BackReferenceReadNode { .. } => {
                let t = self.tok(Some(node.location()));
                n(
                    "back_ref",
                    vec![Value::Sym(bytes_str(&t.as_ref().unwrap().text))],
                    token_map(&t),
                )
            }
            P::BeginNode { .. } => return self.visit_begin(node),
            P::BlockArgumentNode { .. } => {
                let x = node.as_block_argument_node().unwrap();
                let op = self.tok(Some(x.operator_loc()));
                // `&` with no expression is an anonymous block argument.
                match self.visit_opt(x.expression()) {
                    Some(v) => {
                        let map = unary_op_map(&op, Some(&v));
                        n("block_pass", vec![Value::from(v)], map)
                    }
                    None => n("block_pass", vec![Value::Nil], unary_op_map(&op, None)),
                }
            }
            P::BlockLocalVariableNode { .. } => {
                self.b_var("shadowarg", &self.tok(Some(node.location())))
            }
            P::BlockParameterNode { .. } => {
                let x = node.as_block_parameter_node().unwrap();
                let name_t = self.tok(x.name_loc());
                let map = arg_prefix_map(&self.tok(Some(x.operator_loc())), &name_t);
                let name = match &name_t {
                    Some(t) => Value::Sym(bytes_str(&t.text)),
                    None => Value::Nil,
                };
                n("blockarg", vec![name], map)
            }
            P::BreakNode { .. } => {
                let x = node.as_break_node().unwrap();
                let args = x
                    .arguments()
                    .map(|a| self.visit_all(&a.arguments()))
                    .unwrap_or_default();
                self.b_keyword_cmd(
                    "break",
                    &self.tok(Some(x.keyword_loc())),
                    &None,
                    args,
                    &None,
                )
            }
            P::NextNode { .. } => {
                let x = node.as_next_node().unwrap();
                let args = x
                    .arguments()
                    .map(|a| self.visit_all(&a.arguments()))
                    .unwrap_or_default();
                self.b_keyword_cmd("next", &self.tok(Some(x.keyword_loc())), &None, args, &None)
            }
            P::ReturnNode { .. } => {
                let x = node.as_return_node().unwrap();
                let args = x
                    .arguments()
                    .map(|a| self.visit_all(&a.arguments()))
                    .unwrap_or_default();
                self.b_keyword_cmd(
                    "return",
                    &self.tok(Some(x.keyword_loc())),
                    &None,
                    args,
                    &None,
                )
            }
            P::RedoNode { .. } => self.b_keyword_cmd(
                "redo",
                &self.tok(Some(node.location())),
                &None,
                Vec::new(),
                &None,
            ),
            P::RetryNode { .. } => self.b_keyword_cmd(
                "retry",
                &self.tok(Some(node.location())),
                &None,
                Vec::new(),
                &None,
            ),
            P::YieldNode { .. } => {
                let x = node.as_yield_node().unwrap();
                let args = x
                    .arguments()
                    .map(|a| self.visit_all(&a.arguments()))
                    .unwrap_or_default();
                self.b_keyword_cmd(
                    "yield",
                    &self.tok(Some(x.keyword_loc())),
                    &self.tok(x.lparen_loc()),
                    args,
                    &self.tok(x.rparen_loc()),
                )
            }
            P::CallNode { .. } => self.visit_call(node),
            P::CallOperatorWriteNode { .. } => {
                let x = node.as_call_operator_write_node().unwrap();
                let rcv = self.visit_opt(x.receiver());
                let sel = x
                    .message_loc()
                    .map(|m| (bytes_str(x.read_name().as_slice()), r(&m)));
                let call = self.b_call_method(
                    rcv,
                    self.call_dot(x.call_operator_loc()),
                    sel,
                    &None,
                    Vec::new(),
                    &None,
                );
                let (op, range) = self.op_token(&x.binary_operator_loc());
                let v = self.visit(&x.value()).unwrap();
                self.b_op_assign(call, &op, range, v)
            }
            P::CallAndWriteNode { .. } => {
                let x = node.as_call_and_write_node().unwrap();
                let rcv = self.visit_opt(x.receiver());
                let sel = x
                    .message_loc()
                    .map(|m| (bytes_str(x.read_name().as_slice()), r(&m)));
                let call = self.b_call_method(
                    rcv,
                    self.call_dot(x.call_operator_loc()),
                    sel,
                    &None,
                    Vec::new(),
                    &None,
                );
                let (op, range) = self.op_token(&x.operator_loc());
                let v = self.visit(&x.value()).unwrap();
                self.b_op_assign(call, &op, range, v)
            }
            P::CallOrWriteNode { .. } => {
                let x = node.as_call_or_write_node().unwrap();
                let rcv = self.visit_opt(x.receiver());
                let sel = x
                    .message_loc()
                    .map(|m| (bytes_str(x.read_name().as_slice()), r(&m)));
                let call = self.b_call_method(
                    rcv,
                    self.call_dot(x.call_operator_loc()),
                    sel,
                    &None,
                    Vec::new(),
                    &None,
                );
                let (op, range) = self.op_token(&x.operator_loc());
                let v = self.visit(&x.value()).unwrap();
                self.b_op_assign(call, &op, range, v)
            }
            P::CallTargetNode { .. } => {
                let x = node.as_call_target_node().unwrap();
                let rcv = self.visit(&x.receiver());
                self.b_attr_asgn(
                    rcv,
                    self.call_dot(Some(x.call_operator_loc())),
                    &self.tok(Some(x.message_loc())),
                )
            }
            P::CapturePatternNode { .. } => {
                let x = node.as_capture_pattern_node().unwrap();
                let v = self.visit(&x.value()).unwrap();
                let t = self.visit(&x.target().as_node()).unwrap();
                let map = binary_op_map(&v, &self.tok(Some(x.operator_loc())), &t);
                n("match_as", vec![Value::from(v), Value::from(t)], map)
            }
            P::CaseNode { .. } => {
                let x = node.as_case_node().unwrap();
                let pred = self.visit_opt(x.predicate());
                let mut whens = self.visit_all(&x.conditions());
                let else_t = self.tok(x.else_clause().map(|e| e.else_keyword_loc()));
                let else_body = x
                    .else_clause()
                    .and_then(|e| self.visit_stmts(e.statements()));
                let case_t = self.tok(Some(x.case_keyword_loc()));
                let end_t = self.tok(Some(x.end_keyword_loc()));
                let map = condition_map(
                    &case_t,
                    pred.as_ref(),
                    &None,
                    None,
                    &else_t,
                    else_body.as_ref(),
                    &end_t,
                );
                let mut children = vec![Value::from(pred)];
                children.extend(whens.drain(..).map(Value::from));
                children.push(Value::from(else_body));
                n("case", children, map)
            }
            P::CaseMatchNode { .. } => {
                let x = node.as_case_match_node().unwrap();
                let pred = self.visit_opt(x.predicate());
                let ins = self.visit_all(&x.conditions());
                let else_t = self.tok(x.else_clause().map(|e| e.else_keyword_loc()));
                let mut else_body = x
                    .else_clause()
                    .and_then(|e| self.visit_stmts(e.statements()));
                if else_t.is_some() && else_body.is_none() {
                    else_body = Some(n("empty_else", Vec::new(), token_map(&else_t)));
                }
                let case_t = self.tok(Some(x.case_keyword_loc()));
                let end_t = self.tok(Some(x.end_keyword_loc()));
                let map = condition_map(
                    &case_t,
                    pred.as_ref(),
                    &None,
                    None,
                    &else_t,
                    else_body.as_ref(),
                    &end_t,
                );
                let mut children = vec![Value::from(pred)];
                children.extend(vals(ins));
                children.push(Value::from(else_body));
                n("case_match", children, map)
            }
            P::ClassNode { .. } => {
                let x = node.as_class_node().unwrap();
                let name = self.visit(&x.constant_path()).unwrap();
                let sup = self.visit_opt(x.superclass());
                let body = self.with(Some(Vec::new()), None, None, |t| t.visit_opt(x.body()));
                let map = module_definition_map(
                    &self.tok(Some(x.class_keyword_loc())),
                    Some(&name),
                    &self.tok(x.inheritance_operator_loc()),
                    &self.tok(Some(x.end_keyword_loc())),
                );
                n(
                    "class",
                    vec![Value::from(name), Value::from(sup), Value::from(body)],
                    map,
                )
            }
            P::ModuleNode { .. } => {
                let x = node.as_module_node().unwrap();
                let name = self.visit(&x.constant_path()).unwrap();
                let body = self.with(Some(Vec::new()), None, None, |t| t.visit_opt(x.body()));
                let map = module_definition_map(
                    &self.tok(Some(x.module_keyword_loc())),
                    Some(&name),
                    &None,
                    &self.tok(Some(x.end_keyword_loc())),
                );
                n("module", vec![Value::from(name), Value::from(body)], map)
            }
            P::SingletonClassNode { .. } => {
                let x = node.as_singleton_class_node().unwrap();
                let e = self.visit(&x.expression()).unwrap();
                let body = self.with(Some(Vec::new()), None, None, |t| t.visit_opt(x.body()));
                let map = module_definition_map(
                    &self.tok(Some(x.class_keyword_loc())),
                    None,
                    &self.tok(Some(x.operator_loc())),
                    &self.tok(Some(x.end_keyword_loc())),
                );
                n("sclass", vec![Value::from(e), Value::from(body)], map)
            }
            P::ClassVariableReadNode { .. } => self.b_var("cvar", &self.tok(Some(node.location()))),
            P::InstanceVariableReadNode { .. } => {
                self.b_var("ivar", &self.tok(Some(node.location())))
            }
            P::GlobalVariableReadNode { .. } => {
                self.b_var("gvar", &self.tok(Some(node.location())))
            }
            P::ClassVariableTargetNode { .. } => {
                self.b_assignable(self.b_var("cvar", &self.tok(Some(node.location()))))
            }
            P::InstanceVariableTargetNode { .. } => {
                self.b_assignable(self.b_var("ivar", &self.tok(Some(node.location()))))
            }
            P::GlobalVariableTargetNode { .. } => {
                self.b_assignable(self.b_var("gvar", &self.tok(Some(node.location()))))
            }
            P::ClassVariableWriteNode { .. } => {
                let x = node.as_class_variable_write_node().unwrap();
                let lhs = self.b_assignable(self.b_var("cvar", &self.tok(Some(x.name_loc()))));
                let v = self.visit(&x.value()).unwrap();
                self.b_assign(lhs, &self.tok(Some(x.operator_loc())), v)
            }
            P::InstanceVariableWriteNode { .. } => {
                let x = node.as_instance_variable_write_node().unwrap();
                let lhs = self.b_assignable(self.b_var("ivar", &self.tok(Some(x.name_loc()))));
                let v = self.visit(&x.value()).unwrap();
                self.b_assign(lhs, &self.tok(Some(x.operator_loc())), v)
            }
            P::GlobalVariableWriteNode { .. } => {
                let x = node.as_global_variable_write_node().unwrap();
                let lhs = self.b_assignable(self.b_var("gvar", &self.tok(Some(x.name_loc()))));
                let v = self.visit(&x.value()).unwrap();
                self.b_assign(lhs, &self.tok(Some(x.operator_loc())), v)
            }
            P::LocalVariableWriteNode { .. } => {
                let x = node.as_local_variable_write_node().unwrap();
                let lhs = self.b_assignable(self.b_ident(&self.tok(Some(x.name_loc()))));
                let v = self.visit(&x.value()).unwrap();
                self.b_assign(lhs, &self.tok(Some(x.operator_loc())), v)
            }
            P::ConstantWriteNode { .. } => {
                let x = node.as_constant_write_node().unwrap();
                let lhs = self
                    .b_assignable(self.b_const(&bytes_str(x.name().as_slice()), r(&x.name_loc())));
                let v = self.visit(&x.value()).unwrap();
                self.b_assign(lhs, &self.tok(Some(x.operator_loc())), v)
            }
            P::ConstantPathWriteNode { .. } => {
                let x = node.as_constant_path_write_node().unwrap();
                let lhs = self.visit(&x.target().as_node()).unwrap();
                let lhs = self.b_assignable(lhs);
                let v = self.visit(&x.value()).unwrap();
                self.b_assign(lhs, &self.tok(Some(x.operator_loc())), v)
            }
            P::ClassVariableOperatorWriteNode { .. }
            | P::ClassVariableAndWriteNode { .. }
            | P::ClassVariableOrWriteNode { .. }
            | P::InstanceVariableOperatorWriteNode { .. }
            | P::InstanceVariableAndWriteNode { .. }
            | P::InstanceVariableOrWriteNode { .. }
            | P::GlobalVariableOperatorWriteNode { .. }
            | P::GlobalVariableAndWriteNode { .. }
            | P::GlobalVariableOrWriteNode { .. }
            | P::LocalVariableOperatorWriteNode { .. }
            | P::LocalVariableAndWriteNode { .. }
            | P::LocalVariableOrWriteNode { .. }
            | P::ConstantOperatorWriteNode { .. }
            | P::ConstantAndWriteNode { .. }
            | P::ConstantOrWriteNode { .. }
            | P::ConstantPathOperatorWriteNode { .. }
            | P::ConstantPathAndWriteNode { .. }
            | P::ConstantPathOrWriteNode { .. } => self.visit_variable_op_write(node),
            P::ConstantReadNode { .. } => {
                let x = node.as_constant_read_node().unwrap();
                self.b_const(&bytes_str(x.name().as_slice()), r(&node.location()))
            }
            P::ConstantTargetNode { .. } => {
                let x = node.as_constant_target_node().unwrap();
                self.b_assignable(
                    self.b_const(&bytes_str(x.name().as_slice()), r(&node.location())),
                )
            }
            P::ConstantPathNode { .. } => {
                let x = node.as_constant_path_node().unwrap();
                let parent = self.visit_opt(x.parent());
                self.b_const_path(
                    parent,
                    x.delimiter_loc(),
                    x.name()
                        .map(|c| bytes_str(c.as_slice()))
                        .unwrap_or_default(),
                    x.name_loc(),
                )
            }
            P::ConstantPathTargetNode { .. } => {
                let x = node.as_constant_path_target_node().unwrap();
                let parent = self.visit_opt(x.parent());
                let c = self.b_const_path(
                    parent,
                    x.delimiter_loc(),
                    x.name()
                        .map(|c| bytes_str(c.as_slice()))
                        .unwrap_or_default(),
                    x.name_loc(),
                );
                self.b_assignable(c)
            }
            P::DefNode { .. } => self.visit_def(node),
            P::DefinedNode { .. } => {
                let x = node.as_defined_node().unwrap();
                let k = self.tok(Some(x.keyword_loc()));
                let multiline = x.lparen_loc().is_some_and(|lp| {
                    let s = x.keyword_loc().start() as usize;
                    self.src[s..lp.end() as usize].contains(&b'\n')
                });
                let v = self.visit(&x.value()).unwrap();
                if multiline {
                    let b = self.b_begin(
                        &self.tok(x.lparen_loc()),
                        Some(v),
                        &self.tok(x.rparen_loc()),
                    );
                    self.b_keyword_cmd("defined?", &k, &None, vec![b], &None)
                } else {
                    self.b_keyword_cmd(
                        "defined?",
                        &k,
                        &self.tok(x.lparen_loc()),
                        vec![v],
                        &self.tok(x.rparen_loc()),
                    )
                }
            }
            P::ElseNode { .. } => {
                let x = node.as_else_node().unwrap();
                return self.visit_stmts(x.statements());
            }
            P::EmbeddedStatementsNode { .. } => {
                let x = node.as_embedded_statements_node().unwrap();
                let body = self.visit_stmts(x.statements());
                self.b_begin(
                    &self.tok(Some(x.opening_loc())),
                    body,
                    &self.tok(Some(x.closing_loc())),
                )
            }
            P::EmbeddedVariableNode { .. } => {
                let x = node.as_embedded_variable_node().unwrap();
                return self.visit(&x.variable());
            }
            P::FalseNode { .. } => n0("false", token_map(&self.tok(Some(node.location())))),
            P::TrueNode { .. } => n0("true", token_map(&self.tok(Some(node.location())))),
            P::NilNode { .. } => n0("nil", token_map(&self.tok(Some(node.location())))),
            P::SelfNode { .. } => n0("self", token_map(&self.tok(Some(node.location())))),
            P::FindPatternNode { .. } => {
                let x = node.as_find_pattern_node().unwrap();
                let mut elements = vec![self.visit(&x.left().as_node()).unwrap()];
                elements.extend(self.visit_all(&x.requireds()));
                elements.push(self.visit(&x.right().as_node()).unwrap());
                let opening = self.tok(x.opening_loc());
                let closing = self.tok(x.closing_loc());
                match x.constant() {
                    Some(c) => {
                        let c = self.visit(&c).unwrap();
                        let pat = n("find_pattern", Vec::new(), Map::none());
                        let map = collection_map(&None, &exprs(&elements), &None);
                        let pat = n(pat.ty, vals(elements), map);
                        self.b_const_pattern(c, &opening, pat, &closing)
                    }
                    None => {
                        let map = collection_map(&opening, &exprs(&elements), &closing);
                        n("find_pattern", vals(elements), map)
                    }
                }
            }
            P::FloatNode { .. } => {
                let x = node.as_float_node().unwrap();
                let v = self.b_numeric("float", Value::Float(x.value()), r(&node.location()));
                self.visit_numeric(node, v)
            }
            P::IntegerNode { .. } => {
                let x = node.as_integer_node().unwrap();
                let v = self.b_numeric(
                    "int",
                    Value::Int(integer_string(&x.value())),
                    r(&node.location()),
                );
                self.visit_numeric(node, v)
            }
            P::RationalNode { .. } => {
                let x = node.as_rational_node().unwrap();
                let value = rational(
                    integer_string(&x.numerator()),
                    integer_string(&x.denominator()),
                );
                let v = self.b_numeric("rational", value, r(&node.location()));
                self.visit_numeric(node, v)
            }
            P::ImaginaryNode { .. } => {
                let x = node.as_imaginary_node().unwrap();
                let inner = self.visit(&x.numeric()).unwrap();
                let inner = if inner.ty == "send" { inner } else { inner };
                let imaginary = numeric_value(&inner);
                let value =
                    Value::Complex(Box::new(Value::Int("0".to_string())), Box::new(imaginary));
                let v = self.b_numeric("complex", value, r(&node.location()));
                self.visit_numeric(node, v)
            }
            P::ForNode { .. } => {
                let x = node.as_for_node().unwrap();
                let index = self.visit(&x.index()).unwrap();
                let coll = self.visit(&x.collection()).unwrap();
                let do_t = match x.do_keyword_loc() {
                    Some(d) => self.tok(Some(d)),
                    None => {
                        let next = x
                            .statements()
                            .map(|s| s.location().start())
                            .unwrap_or(x.end_keyword_loc().start());
                        self.srange_semicolon(
                            x.collection().location().end() as usize,
                            Some(next as usize),
                        )
                    }
                };
                let body = self.visit_stmts(x.statements());
                let map = for_map(
                    &self.tok(Some(x.for_keyword_loc())),
                    &self.tok(Some(x.in_keyword_loc())),
                    &do_t,
                    &self.tok(Some(x.end_keyword_loc())),
                );
                n(
                    "for",
                    vec![Value::from(index), Value::from(coll), Value::from(body)],
                    map,
                )
            }
            P::ForwardingArgumentsNode { .. } => n0(
                "forwarded_args",
                token_map(&self.tok(Some(node.location()))),
            ),
            P::ForwardingParameterNode { .. } => {
                n0("forward_arg", token_map(&self.tok(Some(node.location()))))
            }
            P::ForwardingSuperNode { .. } => {
                let x = node.as_forwarding_super_node().unwrap();
                let s = node.location().start() as usize;
                let k = self.tok_v(b"super", Range::new(s, s + 5));
                let call = n0("zsuper", keyword_map(&k, &None, &[], &None));
                match x.block() {
                    Some(b) => self.visit_block(call, &b),
                    None => call,
                }
            }
            P::HashNode { .. } => {
                let x = node.as_hash_node().unwrap();
                let elements = self.visit_all(&x.elements());
                self.b_associate(
                    &self.tok(Some(x.opening_loc())),
                    elements,
                    &self.tok(Some(x.closing_loc())),
                )
            }
            P::KeywordHashNode { .. } => {
                let x = node.as_keyword_hash_node().unwrap();
                let elements = self.visit_all(&x.elements());
                self.b_associate(&None, elements, &None)
            }
            P::HashPatternNode { .. } => {
                let x = node.as_hash_pattern_node().unwrap();
                let mut elements = self.visit_all(&x.elements());
                if let Some(rest) = x.rest() {
                    elements.extend(self.visit(&rest));
                }
                let opening = self.tok(x.opening_loc());
                let closing = self.tok(x.closing_loc());
                match x.constant() {
                    Some(c) => {
                        let c = self.visit(&c).unwrap();
                        let map = collection_map(&None, &exprs(&elements), &None);
                        let pat = n("hash_pattern", vals(elements), map);
                        self.b_const_pattern(c, &opening, pat, &closing)
                    }
                    None => {
                        let map = collection_map(&opening, &exprs(&elements), &closing);
                        n("hash_pattern", vals(elements), map)
                    }
                }
            }
            P::IfNode { .. } => self.visit_if(node),
            P::UnlessNode { .. } => self.visit_unless(node),
            P::InNode { .. } => self.visit_in(node),
            P::IndexOperatorWriteNode { .. }
            | P::IndexAndWriteNode { .. }
            | P::IndexOrWriteNode { .. } => self.visit_index_op_write(node),
            P::IndexTargetNode { .. } => {
                let x = node.as_index_target_node().unwrap();
                let rcv = self.visit(&x.receiver()).unwrap();
                let args = x
                    .arguments()
                    .map(|a| self.visit_all(&a.arguments()))
                    .unwrap_or_default();
                self.b_index(
                    rcv,
                    &self.tok(Some(x.opening_loc())),
                    args,
                    &self.tok(Some(x.closing_loc())),
                    "[]=",
                )
            }
            P::InterpolatedRegularExpressionNode { .. } => {
                let x = node.as_interpolated_regular_expression_node().unwrap();
                self.visit_regexp_parts(x.opening_loc(), &x.parts(), x.closing_loc())
            }
            P::InterpolatedMatchLastLineNode { .. } => {
                let x = node.as_interpolated_match_last_line_node().unwrap();
                self.visit_regexp_parts(x.opening_loc(), &x.parts(), x.closing_loc())
            }
            P::InterpolatedStringNode { .. } => {
                let x = node.as_interpolated_string_node().unwrap();
                let opening = self.tok(x.opening_loc());
                if is_heredoc(&opening) {
                    let parts = self.interp_parts_raw(&x.parts());
                    let closing_loc = x.closing_loc().unwrap();
                    return Some(self.visit_heredoc(&opening, parts, closing_loc, false));
                }
                let parts = self.string_nodes_from_interpolation(&x.parts(), &opening);
                self.b_string_compose(&opening, parts, &self.tok(x.closing_loc()))
            }
            P::InterpolatedSymbolNode { .. } => {
                let x = node.as_interpolated_symbol_node().unwrap();
                let opening = self.tok(x.opening_loc());
                let parts = self.string_nodes_from_interpolation(&x.parts(), &opening);
                self.b_symbol_compose(&opening, parts, &self.tok(x.closing_loc()))
            }
            P::InterpolatedXStringNode { .. } => {
                let x = node.as_interpolated_x_string_node().unwrap();
                let opening = self.tok(Some(x.opening_loc()));
                if is_heredoc(&opening) {
                    let parts = self.interp_parts_raw(&x.parts());
                    return Some(self.visit_heredoc(&opening, parts, x.closing_loc(), true));
                }
                let parts = self.string_nodes_from_interpolation(&x.parts(), &opening);
                self.b_xstring_compose(&opening, parts, &self.tok(Some(x.closing_loc())))
            }
            P::ItLocalVariableReadNode { .. } => {
                let range = r(&node.location());
                self.b_ident(&self.tok_v(b"it", range)).updated("lvar")
            }
            P::ItParametersNode { .. } => {
                n("itarg", vec![Value::Sym("it".to_string())], Map::none())
            }
            P::NumberedParametersNode { .. } => {
                let x = node.as_numbered_parameters_node().unwrap();
                n(
                    "numargs",
                    vec![Value::Int(x.maximum().to_string())],
                    Map::none(),
                )
            }
            P::KeywordRestParameterNode { .. } => {
                let x = node.as_keyword_rest_parameter_node().unwrap();
                let op = self.tok(Some(x.operator_loc()));
                match (x.name(), x.name_loc()) {
                    (Some(name), Some(loc)) => {
                        let name_t = self.tok_v(name.as_slice(), r(&loc));
                        n(
                            "kwrestarg",
                            vec![Value::Sym(bytes_str(name.as_slice()))],
                            arg_prefix_map(&op, &name_t),
                        )
                    }
                    _ => n0("kwrestarg", arg_prefix_map(&op, &None)),
                }
            }
            P::LambdaNode { .. } => self.visit_lambda(node),
            P::LocalVariableReadNode { .. } => {
                let x = node.as_local_variable_read_node().unwrap();
                self.b_ident(&self.tok_v(x.name().as_slice(), r(&node.location())))
                    .updated("lvar")
            }
            P::LocalVariableTargetNode { .. } => {
                let x = node.as_local_variable_target_node().unwrap();
                if self.in_pattern {
                    self.b_match_var(&self.tok_v(x.name().as_slice(), r(&node.location())))
                } else {
                    self.b_assignable(self.b_ident(&self.tok(Some(node.location()))))
                }
            }
            P::MatchPredicateNode { .. } => {
                let x = node.as_match_predicate_node().unwrap();
                let v = self.visit(&x.value()).unwrap();
                let p = self
                    .with(None, None, Some(true), |t| t.visit(&x.pattern()))
                    .unwrap();
                let map = binary_op_map(&v, &self.tok(Some(x.keyword_loc())), &p);
                n("match_pattern_p", vec![Value::from(v), Value::from(p)], map)
            }
            P::MatchRequiredNode { .. } => {
                let x = node.as_match_required_node().unwrap();
                let v = self.visit(&x.value()).unwrap();
                let p = self
                    .with(None, None, Some(true), |t| t.visit(&x.pattern()))
                    .unwrap();
                let map = binary_op_map(&v, &self.tok(Some(x.operator_loc())), &p);
                n("match_pattern", vec![Value::from(v), Value::from(p)], map)
            }
            P::MatchWriteNode { .. } => {
                let x = node.as_match_write_node().unwrap();
                let call = x.call();
                let rcv = self.visit_opt(call.receiver()).unwrap();
                let arg = call
                    .arguments()
                    .and_then(|a| a.arguments().first())
                    .and_then(|a| self.visit(&a))
                    .unwrap();
                self.b_match_op(rcv, &self.tok(call.message_loc()), arg)
            }
            P::MultiTargetNode { .. } => {
                let x = node.as_multi_target_node().unwrap();
                let elements = self.multi_target_elements(&x.lefts(), x.rest(), &x.rights());
                let map = collection_map(
                    &self.tok(x.lparen_loc()),
                    &exprs(&elements),
                    &self.tok(x.rparen_loc()),
                );
                n("mlhs", vals(elements), map)
            }
            P::MultiWriteNode { .. } => self.visit_multi_write(node),
            P::NoKeywordsParameterNode { .. } => {
                let x = node.as_no_keywords_parameter_node().unwrap();
                let map = arg_prefix_map(
                    &self.tok(Some(x.operator_loc())),
                    &self.tok(Some(x.keyword_loc())),
                );
                n0(
                    if self.in_pattern {
                        "match_nil_pattern"
                    } else {
                        "kwnilarg"
                    },
                    map,
                )
            }
            P::NumberedReferenceReadNode { .. } => {
                let x = node.as_numbered_reference_read_node().unwrap();
                n(
                    "nth_ref",
                    vec![Value::Int(x.number().to_string())],
                    token_map(&self.tok(Some(node.location()))),
                )
            }
            P::OptionalKeywordParameterNode { .. } => {
                let x = node.as_optional_keyword_parameter_node().unwrap();
                let name_t = self.tok_v(x.name().as_slice(), r(&x.name_loc()));
                let v = self.visit(&x.value()).unwrap();
                let map = kwarg_map(&name_t, Some(&v));
                n(
                    "kwoptarg",
                    vec![Value::Sym(bytes_str(x.name().as_slice())), Value::from(v)],
                    map,
                )
            }
            P::OptionalParameterNode { .. } => {
                let x = node.as_optional_parameter_node().unwrap();
                let name_t = self.tok(Some(x.name_loc()));
                let v = self.visit(&x.value()).unwrap();
                let name_l = r(&x.name_loc());
                let map = variable_map(&name_t)
                    .with("operator", Some(r(&x.operator_loc())))
                    .with_expression(Some(name_l.join(expr(&v))));
                n(
                    "optarg",
                    vec![Value::Sym(bytes_str(&name_t.unwrap().text)), Value::from(v)],
                    map,
                )
            }
            P::ParametersNode { .. } => unreachable!("parameters are visited through their parent"),
            P::ParenthesesNode { .. } => {
                let x = node.as_parentheses_node().unwrap();
                let body = self.visit_opt(x.body());
                self.b_begin(
                    &self.tok(Some(x.opening_loc())),
                    body,
                    &self.tok(Some(x.closing_loc())),
                )
            }
            P::PinnedExpressionNode { .. } => {
                let x = node.as_pinned_expression_node().unwrap();
                let e = self.with(None, None, Some(false), |t| t.visit(&x.expression()));
                let b = self.b_begin(
                    &self.tok(Some(x.lparen_loc())),
                    e,
                    &self.tok(Some(x.rparen_loc())),
                );
                let op = self.tok(Some(x.operator_loc()));
                let map = send_unary_op_map(&op, Some(&b));
                n("pin", vec![Value::from(b)], map)
            }
            P::PinnedVariableNode { .. } => {
                let x = node.as_pinned_variable_node().unwrap();
                let v = self.visit(&x.variable()).unwrap();
                let op = self.tok(Some(x.operator_loc()));
                let map = send_unary_op_map(&op, Some(&v));
                n("pin", vec![Value::from(v)], map)
            }
            P::PostExecutionNode { .. } => {
                let x = node.as_post_execution_node().unwrap();
                let body = self.visit_stmts(x.statements());
                let map = keyword_map(
                    &self.tok(Some(x.keyword_loc())),
                    &self.tok(Some(x.opening_loc())),
                    &[],
                    &self.tok(Some(x.closing_loc())),
                );
                n("postexe", vec![Value::from(body)], map)
            }
            P::PreExecutionNode { .. } => {
                let x = node.as_pre_execution_node().unwrap();
                let body = self.visit_stmts(x.statements());
                let map = keyword_map(
                    &self.tok(Some(x.keyword_loc())),
                    &self.tok(Some(x.opening_loc())),
                    &[],
                    &self.tok(Some(x.closing_loc())),
                );
                n("preexe", vec![Value::from(body)], map)
            }
            P::ProgramNode { .. } => {
                let x = node.as_program_node().unwrap();
                return self.visit(&x.statements().as_node());
            }
            P::RangeNode { .. } => {
                let x = node.as_range_node().unwrap();
                let a = self.visit_opt(x.left());
                let b = self.visit_opt(x.right());
                let map = range_map(a.as_ref(), &self.tok(Some(x.operator_loc())), b.as_ref());
                n(
                    if x.is_exclude_end() {
                        "erange"
                    } else {
                        "irange"
                    },
                    vec![Value::from(a), Value::from(b)],
                    map,
                )
            }
            P::FlipFlopNode { .. } => {
                let x = node.as_flip_flop_node().unwrap();
                let a = self.visit_opt(x.left());
                let b = self.visit_opt(x.right());
                let map = range_map(a.as_ref(), &self.tok(Some(x.operator_loc())), b.as_ref());
                n(
                    if x.is_exclude_end() {
                        "erange"
                    } else {
                        "irange"
                    },
                    vec![Value::from(a), Value::from(b)],
                    map,
                )
            }
            P::RegularExpressionNode { .. } => {
                let x = node.as_regular_expression_node().unwrap();
                self.visit_regexp_literal(
                    x.opening_loc(),
                    x.content_loc(),
                    x.unescaped(),
                    x.closing_loc(),
                )
            }
            P::MatchLastLineNode { .. } => {
                let x = node.as_match_last_line_node().unwrap();
                self.visit_regexp_literal(
                    x.opening_loc(),
                    x.content_loc(),
                    x.unescaped(),
                    x.closing_loc(),
                )
            }
            P::RequiredKeywordParameterNode { .. } => {
                let x = node.as_required_keyword_parameter_node().unwrap();
                let name_t = self.tok_v(x.name().as_slice(), r(&x.name_loc()));
                n(
                    "kwarg",
                    vec![Value::Sym(bytes_str(x.name().as_slice()))],
                    kwarg_map(&name_t, None),
                )
            }
            P::RequiredParameterNode { .. } => {
                let t = self.tok(Some(node.location()));
                n(
                    "arg",
                    vec![Value::Sym(bytes_str(&t.as_ref().unwrap().text))],
                    variable_map(&t),
                )
            }
            P::RescueModifierNode { .. } => {
                let x = node.as_rescue_modifier_node().unwrap();
                let e = self.visit(&x.expression());
                let re = self.visit(&x.rescue_expression());
                let body = self.b_rescue_body(
                    &self.tok(Some(x.keyword_loc())),
                    None,
                    &None,
                    None,
                    &None,
                    re,
                );
                return self.b_begin_body(e, vec![body], &None, None, &None, None);
            }
            P::RestParameterNode { .. } => {
                let x = node.as_rest_parameter_node().unwrap();
                let name_t = self.tok(x.name_loc());
                self.b_restarg(&self.tok(Some(x.operator_loc())), &name_t)
            }
            P::ShareableConstantNode { .. } => {
                let x = node.as_shareable_constant_node().unwrap();
                return self.visit(&x.write());
            }
            P::SourceEncodingNode { .. } => {
                let inner = n(
                    "const",
                    vec![Value::Nil, Value::Sym("Encoding".to_string())],
                    Map::none(),
                );
                n(
                    "const",
                    vec![Value::from(inner), Value::Sym("UTF_8".to_string())],
                    token_map(&self.tok(Some(node.location()))),
                )
            }
            P::SourceFileNode { .. } => n(
                "str",
                vec![Value::Str(self.path.as_bytes().to_vec())],
                token_map(&self.tok(Some(node.location()))),
            ),
            P::SourceLineNode { .. } => {
                let s = node.location().start() as usize;
                let line = self.src[..s].iter().filter(|&&b| b == b'\n').count() + 1;
                n(
                    "int",
                    vec![Value::Int(line.to_string())],
                    token_map(&self.tok(Some(node.location()))),
                )
            }
            P::SplatNode { .. } => {
                let x = node.as_splat_node().unwrap();
                let op = self.tok(Some(x.operator_loc()));
                if x.expression().is_none() && self.forwarding.contains(&"*") {
                    n0("forwarded_restarg", token_map(&op))
                } else if self.in_destructure {
                    let name = self.tok(x.expression().map(|e| e.location()));
                    self.b_restarg(&op, &name)
                } else if self.in_pattern {
                    let name = self.tok(x.expression().map(|e| e.location()));
                    self.b_match_rest(&op, &name)
                } else {
                    let e = self.visit_opt(x.expression());
                    self.b_splat(&op, e)
                }
            }
            P::StatementsNode { .. } => {
                let x = node.as_statements_node().unwrap();
                let body = self.visit_all(&x.body());
                return self.b_compstmt(body);
            }
            P::StringNode { .. } => self.visit_string(node),
            P::SuperNode { .. } => {
                let x = node.as_super_node().unwrap();
                let mut args = x
                    .arguments()
                    .map(|a| self.visit_all(&a.arguments()))
                    .unwrap_or_default();
                let mut block = x.block();
                if let Some(b) = &block {
                    if b.as_block_argument_node().is_some() {
                        args.extend(self.visit(b));
                        block = None;
                    }
                }
                let call = self.b_keyword_cmd(
                    "super",
                    &self.tok(Some(x.keyword_loc())),
                    &self.tok(x.lparen_loc()),
                    args,
                    &self.tok(x.rparen_loc()),
                );
                match block.and_then(|b| b.as_block_node()) {
                    Some(b) => self.visit_block(call, &b),
                    None => call,
                }
            }
            P::SymbolNode { .. } => self.visit_symbol(node),
            P::UndefNode { .. } => {
                let x = node.as_undef_node().unwrap();
                let names = self.visit_all(&x.names());
                let map = keyword_map(
                    &self.tok(Some(x.keyword_loc())),
                    &None,
                    &exprs(&names),
                    &None,
                );
                n("undef", vals(names), map)
            }
            P::UntilNode { .. } => {
                let x = node.as_until_node().unwrap();
                self.visit_loop(
                    "until",
                    node,
                    x.until_keyword_loc(),
                    x.predicate(),
                    x.statements(),
                    x.do_keyword_loc(),
                    x.end_keyword_loc(),
                )
            }
            P::WhileNode { .. } => {
                let x = node.as_while_node().unwrap();
                self.visit_loop(
                    "while",
                    node,
                    x.while_keyword_loc(),
                    x.predicate(),
                    x.statements(),
                    x.do_keyword_loc(),
                    x.end_keyword_loc(),
                )
            }
            P::WhenNode { .. } => {
                let x = node.as_when_node().unwrap();
                let mut conds = self.visit_all(&x.conditions());
                let then_t = match x.then_keyword_loc() {
                    Some(t) => self.tok(Some(t)),
                    None => {
                        let last_end = x
                            .conditions()
                            .last()
                            .map(|c| c.location().end() as usize)
                            .unwrap_or(0);
                        self.srange_semicolon(
                            last_end,
                            x.statements().map(|s| s.location().start() as usize),
                        )
                    }
                };
                let body = self.visit_stmts(x.statements());
                let mut children_exprs = exprs(&conds);
                children_exprs.push(expr_of(&body));
                let map = keyword_map(
                    &self.tok(Some(x.when_keyword_loc())),
                    &then_t,
                    &children_exprs,
                    &None,
                );
                let mut children: Vec<Value> = conds.drain(..).map(Value::from).collect();
                children.push(Value::from(body));
                n("when", children, map)
            }
            P::XStringNode { .. } => {
                let x = node.as_x_string_node().unwrap();
                let opening = self.tok(Some(x.opening_loc()));
                if is_heredoc(&opening) {
                    let part = RawPart::Str {
                        unescaped: x.unescaped().to_vec(),
                        content: r(&x.content_loc()),
                        location: r(&x.content_loc()),
                    };
                    return Some(self.visit_heredoc(&opening, vec![part], x.closing_loc(), true));
                }
                let content = r(&x.content_loc());
                let parts = if content.start == content.end {
                    Vec::new()
                } else if self.slice(content).contains(&b'\n') {
                    self.string_nodes_from_line_continuations(
                        x.unescaped(),
                        self.slice(content),
                        content.start,
                        &opening,
                    )
                } else {
                    vec![self.b_string_internal(&self.tok_v(x.unescaped(), content))]
                };
                self.b_xstring_compose(&opening, parts, &self.tok(Some(x.closing_loc())))
            }
            P::BlockNode { .. }
            | P::BlockParametersNode { .. }
            | P::EnsureNode { .. }
            | P::RescueNode { .. }
            | P::ImplicitNode { .. }
            | P::ImplicitRestNode { .. } => {
                unreachable!("visited through its parent")
            }
            P::NoBlockParameterNode { .. } => {
                let x = node.as_no_block_parameter_node().unwrap();
                let map = arg_prefix_map(
                    &self.tok(Some(x.operator_loc())),
                    &self.tok(Some(x.keyword_loc())),
                );
                n0("blocknilarg", map)
            }
            _ => n0("missing", expr_map(Some(r(&node.location())))),
        })
    }
}

/// A second handle on a prism node. `ruby_prism::Node` is a set of raw pointers into the parse
/// result with no `Clone`; copying the pointers is what cloning would do.
fn dup<'a>(node: &P<'a>) -> P<'a> {
    // SAFETY: the node holds only pointers into the parse result and a marker; it owns nothing
    // and has no Drop, so a bitwise copy aliases the same tree for the same lifetime.
    unsafe { std::ptr::read(node) }
}

fn opt_child_exprs(children: &[Value]) -> Vec<Option<Range>> {
    children
        .iter()
        .map(|c| c.node().and_then(|n| n.loc.expression))
        .collect()
}

fn is_heredoc(opening: &Tok) -> bool {
    opening.as_ref().is_some_and(|t| t.text.starts_with(b"<<"))
}

/// The value inside a numeric node, for an imaginary literal's imaginary part.
fn numeric_value(n: &Node) -> Value {
    n.children.first().cloned().unwrap_or(Value::Nil)
}

/// A part of an interpolated string, read before the heredoc logic decides how to visit it.
enum RawPart {
    /// A plain string part: its unescaped bytes, its source content range, and its location.
    Str {
        unescaped: Vec<u8>,
        content: Range,
        location: Range,
    },
    /// Any other part, already visited.
    Other(Node),
}

impl<'s> Translator<'s> {
    fn b_match_var(&self, name_t: &Tok) -> Node {
        n(
            "match_var",
            vec![Value::Sym(bytes_str(&name_t.as_ref().unwrap().text))],
            variable_map(name_t),
        )
    }

    fn b_match_rest(&self, star_t: &Tok, name_t: &Tok) -> Node {
        match name_t {
            None => n0("match_rest", unary_op_map(star_t, None)),
            Some(_) => {
                let name = self.b_match_var(name_t);
                let map = unary_op_map(star_t, Some(&name));
                n("match_rest", vec![Value::from(name)], map)
            }
        }
    }

    fn b_restarg(&self, star_t: &Tok, name_t: &Tok) -> Node {
        match name_t {
            Some(t) => n(
                "restarg",
                vec![Value::Sym(bytes_str(&t.text))],
                arg_prefix_map(star_t, name_t),
            ),
            None => n0("restarg", arg_prefix_map(star_t, &None)),
        }
    }

    fn b_const_pattern(&self, c: Node, ldelim_t: &Tok, pattern: Node, rdelim_t: &Tok) -> Node {
        let e = expr(&c).join(lc(rdelim_t).unwrap());
        let map = Map::new(
            MapKind::Collection,
            Some(e),
            &[("begin", lc(ldelim_t)), ("end", lc(rdelim_t))],
        );
        n(
            "const_pattern",
            vec![Value::from(c), Value::from(pattern)],
            map,
        )
    }

    fn b_const_path(
        &self,
        parent: Option<Node>,
        delimiter: Location<'_>,
        name: String,
        name_loc: Location<'_>,
    ) -> Node {
        let colon = self.tok(Some(delimiter));
        let name_t = self.tok_v(name.as_bytes(), r(&name_loc));
        match parent {
            None => {
                let cbase = n0("cbase", token_map(&colon));
                let map = constant_map(Some(&cbase), &colon, &name_t);
                n("const", vec![Value::from(cbase), Value::Sym(name)], map)
            }
            Some(p) => {
                let map = constant_map(Some(&p), &colon, &name_t);
                n("const", vec![Value::from(p), Value::Sym(name)], map)
            }
        }
    }

    /// `match_op`: a `=~` with a regexp literal receiver that has no interpolation declares its
    /// named captures, which the parser gem marks as `match_with_lvasgn`.
    fn b_match_op(&self, receiver: Node, match_t: &Tok, arg: Node) -> Node {
        let map = send_binary_op_map(&receiver, match_t, &arg);
        let static_regexp = receiver.ty == "regexp"
            && receiver.children[..receiver.children.len() - 1]
                .iter()
                .all(|c| c.node().is_some_and(|n| n.ty == "str"));
        if static_regexp {
            n(
                "match_with_lvasgn",
                vec![Value::from(receiver), Value::from(arg)],
                map,
            )
        } else {
            n(
                "send",
                vec![
                    Value::from(receiver),
                    Value::Sym("=~".to_string()),
                    Value::from(arg),
                ],
                map,
            )
        }
    }

    fn b_rescue_body(
        &self,
        rescue_t: &Tok,
        exc_list: Option<Node>,
        assoc_t: &Tok,
        exc_var: Option<Node>,
        then_t: &Tok,
        body: Option<Node>,
    ) -> Node {
        let map = rescue_body_map(
            rescue_t,
            exc_list.as_ref(),
            assoc_t,
            exc_var.as_ref(),
            then_t,
            body.as_ref(),
        );
        n(
            "resbody",
            vec![
                Value::from(exc_list),
                Value::from(exc_var),
                Value::from(body),
            ],
            map,
        )
    }

    fn visit_numeric(&self, node: &P<'_>, value: Node) -> Node {
        let range = r(&node.location());
        let first = self.src[range.start];
        if first == b'+' || first == b'-' {
            let op = Range::new(range.start, range.start + 1);
            let e = op.join(expr(&value));
            let Node { ty, children, .. } = value;
            n(
                ty,
                children,
                Map::new(MapKind::Operator, Some(e), &[("operator", Some(op))]),
            )
        } else {
            value
        }
    }

    fn visit_array(&mut self, node: &P<'_>) -> Node {
        let x = node.as_array_node().unwrap();
        let opening = self.tok(x.opening_loc());
        let percent = opening.as_ref().is_some_and(|t| {
            t.text.starts_with(b"%w")
                || t.text.starts_with(b"%W")
                || t.text.starts_with(b"%i")
                || t.text.starts_with(b"%I")
        });
        let elements = if percent {
            let mut out = Vec::new();
            for element in &x.elements() {
                if let Some(s) = element.as_string_node() {
                    let content = r(&s.content_loc());
                    if self.slice(content).contains(&b'\n') {
                        out.extend(self.string_nodes_from_line_continuations(
                            s.unescaped(),
                            self.slice(content),
                            content.start,
                            &opening,
                        ));
                    } else {
                        out.push(self.b_string_internal(&self.tok_v(s.unescaped(), content)));
                    }
                } else if let Some(i) = element.as_interpolated_string_node() {
                    let parts = self.string_nodes_from_interpolation(&i.parts(), &opening);
                    out.push(self.b_string_compose(
                        &self.tok(i.opening_loc()),
                        parts,
                        &self.tok(i.closing_loc()),
                    ));
                } else {
                    out.extend(self.visit(&element));
                }
            }
            out
        } else {
            self.visit_all(&x.elements())
        };
        self.b_array(&opening, elements, &self.tok(x.closing_loc()))
    }

    fn visit_array_pattern(&mut self, node: &P<'_>) -> Node {
        let x = node.as_array_pattern_node().unwrap();
        let mut visited = self.visit_all(&x.requireds());
        let rest = x.rest();
        let implicit_rest = rest
            .as_ref()
            .is_some_and(|r| r.as_implicit_rest_node().is_some());
        if let Some(rest) = &rest {
            if !implicit_rest {
                visited.extend(self.visit(rest));
            }
        }
        visited.extend(self.visit_all(&x.posts()));
        // `match_with_trailing_comma` marks the last element; `array_pattern` then unwraps it.
        let mut trailing = false;
        if implicit_rest {
            if let Some(last) = visited.last() {
                let comma = r(&rest.as_ref().unwrap().location());
                let e = expr(last).join(comma);
                let last = visited.pop().unwrap();
                visited.push(n(
                    "match_with_trailing_comma",
                    vec![Value::from(last)],
                    expr_map(Some(e)),
                ));
                trailing = true;
            }
        }
        let opening = self.tok(x.opening_loc());
        let closing = self.tok(x.closing_loc());
        let build = |begin_t: &Tok, elements: Vec<Node>, end_t: &Tok| -> Node {
            let map = collection_map(begin_t, &exprs(&elements), end_t);
            let elements: Vec<Node> = elements
                .into_iter()
                .map(|e| {
                    if e.ty == "match_with_trailing_comma" {
                        e.children
                            .into_iter()
                            .next()
                            .unwrap()
                            .node()
                            .unwrap()
                            .clone()
                    } else {
                        e
                    }
                })
                .collect();
            n(
                if trailing {
                    "array_pattern_with_tail"
                } else {
                    "array_pattern"
                },
                vals(elements),
                map,
            )
        };
        match x.constant() {
            Some(c) => {
                let c = self.visit(&c).unwrap();
                let pat = if visited.is_empty() {
                    build(&opening, visited, &closing)
                } else {
                    build(&None, visited, &None)
                };
                self.b_const_pattern(c, &opening, pat, &closing)
            }
            None => build(&opening, visited, &closing),
        }
    }

    fn visit_assoc(&mut self, node: &P<'_>) -> Node {
        let x = node.as_assoc_node().unwrap();
        let key = x.key();
        let value = x.value();
        if let Some(implicit) = value.as_implicit_node() {
            if self.in_pattern {
                if let Some(sym) = key.as_symbol_node() {
                    if sym.opening_loc().is_none() {
                        let expr_l = r(&key.location());
                        let name_l = Range::new(expr_l.start, expr_l.end - 1);
                        return n(
                            "match_var",
                            vec![Value::Sym(bytes_str(sym.unescaped()))],
                            Map::new(MapKind::Variable, Some(expr_l), &[("name", Some(name_l))]),
                        );
                    }
                    let content = r(&sym.content_loc());
                    let s = self.b_string_internal(&self.tok_v(sym.unescaped(), content));
                    return self.b_match_hash_var_from_str(
                        &self.tok(sym.opening_loc()),
                        vec![s],
                        &self.tok(sym.closing_loc()),
                    );
                }
                let isym = key.as_interpolated_symbol_node().unwrap();
                let parts = self.visit_all(&isym.parts());
                return self.b_match_hash_var_from_str(
                    &self.tok(isym.opening_loc()),
                    parts,
                    &self.tok(isym.closing_loc()),
                );
            }
            let sym = key.as_symbol_node().unwrap();
            let content = r(&sym.content_loc());
            let inner = implicit.value();
            let implicit_value = if let Some(call) = inner.as_call_node() {
                let m = call.message_loc().unwrap();
                self.b_call_method(
                    None,
                    None,
                    Some((bytes_str(call.name().as_slice()), r(&m))),
                    &None,
                    Vec::new(),
                    &None,
                )
            } else if let Some(c) = inner.as_constant_read_node() {
                self.b_const(&bytes_str(c.name().as_slice()), content)
            } else {
                self.b_ident(&self.tok_v(sym.unescaped(), content))
                    .updated("lvar")
            };
            return self.b_pair_keyword(
                &self.tok_v(sym.unescaped(), r(&key.location())),
                implicit_value,
            );
        }
        if let Some(op) = x.operator_loc() {
            let k = self.visit(&key).unwrap();
            let v = self.visit(&value).unwrap();
            return self.b_pair(k, &self.tok(Some(op)), v);
        }
        if let Some(sym) = key.as_symbol_node() {
            if sym.opening_loc().is_none() {
                let v = self.visit(&value).unwrap();
                return self.b_pair_keyword(&self.tok_v(sym.unescaped(), r(&key.location())), v);
            }
            let content = r(&sym.content_loc());
            let opening = self.tok(sym.opening_loc());
            let parts = if content.start == content.end {
                Vec::new()
            } else if self.slice(content).contains(&b'\n') {
                self.string_nodes_from_line_continuations(
                    sym.unescaped(),
                    self.slice(content),
                    content.start,
                    &opening,
                )
            } else {
                vec![self.b_string_internal(&self.tok_v(sym.unescaped(), content))]
            };
            let v = self.visit(&value).unwrap();
            return self.b_pair_quoted(&opening, parts, &self.tok(sym.closing_loc()), v);
        }
        let isym = key.as_interpolated_symbol_node().unwrap();
        let parts = self.visit_all(&isym.parts());
        let v = self.visit(&value).unwrap();
        self.b_pair_quoted(
            &self.tok(isym.opening_loc()),
            parts,
            &self.tok(isym.closing_loc()),
            v,
        )
    }

    fn b_match_hash_var_from_str(&self, begin_t: &Tok, strings: Vec<Node>, end_t: &Tok) -> Node {
        let string = strings.into_iter().next().unwrap();
        match string.ty {
            "str" => {
                let name = match &string.children[0] {
                    Value::Str(b) => bytes_str(b),
                    _ => String::new(),
                };
                let mut name_l = expr(&string);
                if let Some(b) = string.loc.get("begin") {
                    name_l.start += b.end - b.start;
                }
                if let Some(e) = string.loc.get("end") {
                    name_l.end -= e.end - e.start;
                }
                let expr_l = lc(begin_t)
                    .unwrap()
                    .join(expr(&string))
                    .join(lc(end_t).unwrap());
                n(
                    "match_var",
                    vec![Value::Sym(name)],
                    Map::new(MapKind::Variable, Some(expr_l), &[("name", Some(name_l))]),
                )
            }
            _ => {
                let children: Vec<Node> = string
                    .children
                    .into_iter()
                    .filter_map(|c| c.node().cloned())
                    .collect();
                self.b_match_hash_var_from_str(begin_t, children, end_t)
            }
        }
    }

    fn visit_begin(&mut self, node: &P<'_>) -> Option<Node> {
        let x = node.as_begin_node().unwrap();
        let mut rescue_bodies = Vec::new();
        let mut clause = x.rescue_clause();
        while let Some(rc) = clause {
            let find_start = rc
                .reference()
                .map(|n| n.location().end())
                .or_else(|| rc.exceptions().last().map(|e| e.location().end()))
                .unwrap_or(rc.keyword_loc().end()) as usize;
            let find_end = rc
                .statements()
                .map(|s| s.location().start())
                .or_else(|| rc.subsequent().map(|s| s.location().start()))
                .or_else(|| x.else_clause().map(|e| e.location().start()))
                .or_else(|| x.ensure_clause().map(|e| e.location().start()))
                .or_else(|| x.end_keyword_loc().map(|e| e.start()))
                .map(|v| v as usize)
                .unwrap_or(find_start + 1);
            let exceptions = self.visit_all(&rc.exceptions());
            let exc_list = if exceptions.is_empty() {
                None
            } else {
                Some(self.b_array(&None, exceptions, &None))
            };
            let reference = self.visit_opt(rc.reference());
            let then_t = self.srange_semicolon(find_start, Some(find_end));
            let body = self.visit_stmts(rc.statements());
            rescue_bodies.push(self.b_rescue_body(
                &self.tok(Some(rc.keyword_loc())),
                exc_list,
                &self.tok(rc.operator_loc()),
                reference,
                &then_t,
                body,
            ));
            clause = rc.subsequent();
        }
        let statements = self.visit_stmts(x.statements());
        let else_t = self.tok(x.else_clause().map(|e| e.else_keyword_loc()));
        let else_body = x
            .else_clause()
            .and_then(|e| self.visit_stmts(e.statements()));
        let ensure_t = self.tok(x.ensure_clause().map(|e| e.ensure_keyword_loc()));
        let ensure_body = x
            .ensure_clause()
            .and_then(|e| self.visit_stmts(e.statements()));
        let body = self.b_begin_body(
            statements,
            rescue_bodies,
            &else_t,
            else_body,
            &ensure_t,
            ensure_body,
        );
        match x.begin_keyword_loc() {
            Some(b) => {
                Some(self.b_begin_keyword(&self.tok(Some(b)), body, &self.tok(x.end_keyword_loc())))
            }
            None => body,
        }
    }

    fn visit_call(&mut self, node: &P<'_>) -> Node {
        let x = node.as_call_node().unwrap();
        let name = bytes_str(x.name().as_slice());
        let mut args: Vec<P<'_>> = x
            .arguments()
            .map(|a| a.arguments().iter().collect())
            .unwrap_or_default();
        let mut block = x.block();
        if let Some(b) = &block {
            if b.as_block_argument_node().is_some() {
                args.push(block.take().unwrap());
            }
        }
        let block = block.and_then(|b| b.as_block_node());

        if x.call_operator_loc().is_none() {
            match name.as_str() {
                "!" => {
                    let not_t = self.tok(x.message_loc());
                    let begin_t = self.tok(x.opening_loc());
                    let end_t = self.tok(x.closing_loc());
                    let rcv = self.visit_opt(x.receiver());
                    let call = match rcv {
                        None => {
                            let nil_node = n0("begin", collection_map(&begin_t, &[], &end_t));
                            let map = send_unary_op_map(&not_t, Some(&nil_node));
                            n(
                                "send",
                                vec![Value::from(nil_node), Value::Sym("!".to_string())],
                                map,
                            )
                        }
                        Some(rcv) => {
                            let map = send_map(
                                None,
                                None,
                                &not_t,
                                &begin_t,
                                std::slice::from_ref(&rcv),
                                &end_t,
                            );
                            n(
                                "send",
                                vec![
                                    Value::from(check_condition(rcv)),
                                    Value::Sym("!".to_string()),
                                ],
                                map,
                            )
                        }
                    };
                    return self.visit_block_opt(call, block);
                }
                "=~" => {
                    if let Some(rcv) = x.receiver() {
                        if rcv.as_regular_expression_node().is_some() {
                            let rv = self.visit(&rcv).unwrap();
                            let arg = self
                                .visit(&x.arguments().unwrap().arguments().first().unwrap())
                                .unwrap();
                            return self.b_match_op(rv, &self.tok(x.message_loc()), arg);
                        }
                    }
                }
                "[]" => {
                    let rcv = self.visit_opt(x.receiver()).unwrap();
                    let args = args.iter().filter_map(|a| self.visit(a)).collect();
                    let call = self.b_index(
                        rcv,
                        &self.tok(x.opening_loc()),
                        args,
                        &self.tok(x.closing_loc()),
                        "[]",
                    );
                    return self.visit_block_opt(call, block);
                }
                "[]=" => {
                    let message = x.message_loc().map(|m| m.as_slice().to_vec());
                    if message.as_deref() != Some(b"[]=")
                        && x.arguments().is_some()
                        && block.is_none()
                        && !x.is_safe_navigation()
                    {
                        let all: Vec<P<'_>> = x.arguments().unwrap().arguments().iter().collect();
                        let mut index_args: Vec<P<'_>> =
                            all[..all.len() - 1].iter().map(dup).collect();
                        if let Some(b) = x.block() {
                            index_args.push(b);
                        }
                        let rcv = self.visit_opt(x.receiver()).unwrap();
                        let index_args = index_args.iter().filter_map(|a| self.visit(a)).collect();
                        let lhs = self.b_index(
                            rcv,
                            &self.tok(x.opening_loc()),
                            index_args,
                            &self.tok(x.closing_loc()),
                            "[]=",
                        );
                        let value = self.visit(&all[all.len() - 1]).unwrap();
                        return self.b_assign(lhs, &self.tok(x.equal_loc()), value);
                    }
                }
                _ => {}
            }
        }

        let message_loc = x.message_loc();
        let dot = self.call_dot(x.call_operator_loc());
        let call = if name.ends_with('=')
            && !message_loc
                .as_ref()
                .is_some_and(|m| m.as_slice().ends_with(b"="))
            && x.arguments().is_some()
            && block.is_none()
        {
            let rcv = self.visit_opt(x.receiver());
            let lhs = self.b_attr_asgn(rcv, dot, &self.tok(message_loc));
            let all: Vec<P<'_>> = x.arguments().unwrap().arguments().iter().collect();
            let value = self.visit(&all[all.len() - 1]).unwrap();
            self.b_assign(lhs, &self.tok(x.equal_loc()), value)
        } else {
            let rcv = self.visit_opt(x.receiver());
            let args = args.iter().filter_map(|a| self.visit(a)).collect();
            let selector = message_loc.map(|m| (name.clone(), r(&m)));
            self.b_call_method(
                rcv,
                dot,
                selector,
                &self.tok(x.opening_loc()),
                args,
                &self.tok(x.closing_loc()),
            )
        };
        self.visit_block_opt(call, block)
    }

    fn visit_block_opt(&mut self, call: Node, block: Option<ruby_prism::BlockNode<'_>>) -> Node {
        match block {
            Some(b) => self.visit_block(call, &b),
            None => call,
        }
    }

    fn procarg0(params: &ruby_prism::ParametersNode<'_>) -> bool {
        params.requireds().len() == 1
            && params.optionals().is_empty()
            && params.rest().is_none()
            && params.posts().is_empty()
            && params.keywords().is_empty()
            && params.keyword_rest().is_none()
            && params.block().is_none()
    }

    fn visit_block_args(&mut self, parameters: Option<P<'_>>) -> Value {
        match parameters {
            None => Value::from(self.b_args(&None, Vec::new(), &None)),
            Some(p)
                if p.as_numbered_parameters_node().is_some()
                    || p.as_it_parameters_node().is_some() =>
            {
                Value::from(self.visit(&p))
            }
            Some(p) => {
                let bp = p.as_block_parameters_node().unwrap();
                let mut args = Vec::new();
                match bp.parameters() {
                    Some(params) if Self::procarg0(&params) => {
                        let param = params.requireds().first().unwrap();
                        let visited = if param.as_required_parameter_node().is_some() {
                            self.visit(&param).unwrap()
                        } else {
                            self.with(None, Some(true), None, |t| t.visit(&param))
                                .unwrap()
                        };
                        args.push(visited.updated("procarg0"));
                    }
                    Some(params) => args.extend(self.visit_parameters(&params)),
                    None => {}
                }
                args.extend(self.visit_all(&bp.locals()));
                Value::from(self.b_args(
                    &self.tok(bp.opening_loc()),
                    args,
                    &self.tok(bp.closing_loc()),
                ))
            }
        }
    }

    fn visit_block(&mut self, call: Node, block: &ruby_prism::BlockNode<'_>) -> Node {
        let args = self.visit_block_args(block.parameters());
        let body = self.visit_opt(block.body());
        self.b_block(
            call,
            &self.tok(Some(block.opening_loc())),
            args,
            body,
            &self.tok(Some(block.closing_loc())),
        )
    }

    fn visit_lambda(&mut self, node: &P<'_>) -> Node {
        let x = node.as_lambda_node().unwrap();
        let lambda = n0("lambda", expr_map(Some(r(&x.operator_loc()))));
        let args = match x.parameters() {
            None => Value::from(self.b_args(&None, Vec::new(), &None)),
            Some(p)
                if p.as_numbered_parameters_node().is_some()
                    || p.as_it_parameters_node().is_some() =>
            {
                Value::from(self.visit(&p))
            }
            Some(p) => {
                let bp = p.as_block_parameters_node().unwrap();
                let mut args = match bp.parameters() {
                    Some(params) => self.visit_parameters(&params),
                    None => Vec::new(),
                };
                args.extend(self.visit_all(&bp.locals()));
                Value::from(self.b_args(
                    &self.tok(bp.opening_loc()),
                    args,
                    &self.tok(bp.closing_loc()),
                ))
            }
        };
        let body = self.visit_opt(x.body());
        self.b_block(
            lambda,
            &self.tok(Some(x.opening_loc())),
            args,
            body,
            &self.tok(Some(x.closing_loc())),
        )
    }

    fn visit_parameters(&mut self, params: &ruby_prism::ParametersNode<'_>) -> Vec<Node> {
        let mut out = Vec::new();
        for required in &params.requireds() {
            if required.as_required_parameter_node().is_some() {
                out.extend(self.visit(&required));
            } else {
                out.extend(self.with(None, Some(true), None, |t| t.visit(&required)));
            }
        }
        out.extend(self.visit_all(&params.optionals()));
        if let Some(rest) = params.rest() {
            if rest.as_implicit_rest_node().is_none() {
                out.extend(self.visit(&rest));
            }
        }
        for post in &params.posts() {
            if post.as_required_parameter_node().is_some() {
                out.extend(self.visit(&post));
            } else {
                out.extend(self.with(None, Some(true), None, |t| t.visit(&post)));
            }
        }
        out.extend(self.visit_all(&params.keywords()));
        if let Some(kr) = params.keyword_rest() {
            out.extend(self.visit(&kr));
        }
        if let Some(b) = params.block() {
            out.extend(self.visit(&b));
        }
        out
    }

    fn find_forwarding(params: Option<&ruby_prism::ParametersNode<'_>>) -> Vec<&'static str> {
        let Some(p) = params else { return Vec::new() };
        let mut fw = Vec::new();
        if p.rest()
            .and_then(|r| r.as_rest_parameter_node())
            .is_some_and(|r| r.name().is_none())
        {
            fw.push("*");
        }
        if p.keyword_rest()
            .and_then(|r| r.as_keyword_rest_parameter_node())
            .is_some_and(|r| r.name().is_none())
        {
            fw.push("**");
        }
        if p.block()
            .and_then(|b| b.as_block_parameter_node())
            .is_some_and(|b| b.name().is_none())
        {
            fw.push("&");
        }
        if p.keyword_rest()
            .is_some_and(|r| r.as_forwarding_parameter_node().is_some())
        {
            for f in ["&", "..."] {
                if !fw.contains(&f) {
                    fw.push(f);
                }
            }
        }
        fw
    }

    fn visit_def(&mut self, node: &P<'_>) -> Node {
        let x = node.as_def_node().unwrap();
        let params = x.parameters();
        let args_list = match &params {
            Some(p) => self.visit_parameters(p),
            None => Vec::new(),
        };
        let args = self.b_args(
            &self.tok(x.lparen_loc()),
            args_list,
            &self.tok(x.rparen_loc()),
        );
        let forwarding = Self::find_forwarding(params.as_ref());
        let body = self.with(Some(forwarding), None, None, |t| t.visit_opt(x.body()));
        let def_t = self.tok(Some(x.def_keyword_loc()));
        let name_t = self.tok(Some(x.name_loc()));
        let name = Value::Sym(bytes_str(&name_t.as_ref().unwrap().text));
        let receiver = x.receiver().map(|rcv| match rcv.as_parentheses_node() {
            Some(p) => self.visit_opt(p.body()).unwrap(),
            None => self.visit(&rcv).unwrap(),
        });
        let op_t = self.tok(x.operator_loc());
        match (x.equal_loc(), receiver) {
            (Some(eq), Some(rcv)) => {
                let body = body.unwrap();
                let map =
                    endless_definition_map(&def_t, &op_t, &name_t, &self.tok(Some(eq)), &body);
                n(
                    "defs",
                    vec![Value::from(rcv), name, Value::from(args), Value::from(body)],
                    map,
                )
            }
            (Some(eq), None) => {
                let body = body.unwrap();
                let map =
                    endless_definition_map(&def_t, &None, &name_t, &self.tok(Some(eq)), &body);
                n("def", vec![name, Value::from(args), Value::from(body)], map)
            }
            (None, Some(rcv)) => {
                let map = definition_map(&def_t, &op_t, &name_t, &self.tok(x.end_keyword_loc()));
                n(
                    "defs",
                    vec![Value::from(rcv), name, Value::from(args), Value::from(body)],
                    map,
                )
            }
            (None, None) => {
                let map = definition_map(&def_t, &None, &name_t, &self.tok(x.end_keyword_loc()));
                n("def", vec![name, Value::from(args), Value::from(body)], map)
            }
        }
    }

    fn visit_variable_op_write(&mut self, node: &P<'_>) -> Node {
        macro_rules! var_op {
            ($as:ident, $ty:expr, $op:ident) => {{
                let x = node.$as().unwrap();
                let lhs = self.b_assignable(self.b_var($ty, &self.tok(Some(x.name_loc()))));
                let (op, range) = self.op_token(&x.$op());
                let v = self.visit(&x.value()).unwrap();
                self.b_op_assign(lhs, &op, range, v)
            }};
        }
        macro_rules! lvar_op {
            ($as:ident, $op:ident) => {{
                let x = node.$as().unwrap();
                let lhs = self.b_assignable(self.b_ident(&self.tok(Some(x.name_loc()))));
                let (op, range) = self.op_token(&x.$op());
                let v = self.visit(&x.value()).unwrap();
                self.b_op_assign(lhs, &op, range, v)
            }};
        }
        macro_rules! const_op {
            ($as:ident, $op:ident) => {{
                let x = node.$as().unwrap();
                let lhs = self
                    .b_assignable(self.b_const(&bytes_str(x.name().as_slice()), r(&x.name_loc())));
                let (op, range) = self.op_token(&x.$op());
                let v = self.visit(&x.value()).unwrap();
                self.b_op_assign(lhs, &op, range, v)
            }};
        }
        macro_rules! cpath_op {
            ($as:ident, $op:ident) => {{
                let x = node.$as().unwrap();
                let target = self.visit(&x.target().as_node()).unwrap();
                let lhs = self.b_assignable(target);
                let (op, range) = self.op_token(&x.$op());
                let v = self.visit(&x.value()).unwrap();
                self.b_op_assign(lhs, &op, range, v)
            }};
        }
        match node {
            P::ClassVariableOperatorWriteNode { .. } => var_op!(
                as_class_variable_operator_write_node,
                "cvar",
                binary_operator_loc
            ),
            P::ClassVariableAndWriteNode { .. } => {
                var_op!(as_class_variable_and_write_node, "cvar", operator_loc)
            }
            P::ClassVariableOrWriteNode { .. } => {
                var_op!(as_class_variable_or_write_node, "cvar", operator_loc)
            }
            P::InstanceVariableOperatorWriteNode { .. } => var_op!(
                as_instance_variable_operator_write_node,
                "ivar",
                binary_operator_loc
            ),
            P::InstanceVariableAndWriteNode { .. } => {
                var_op!(as_instance_variable_and_write_node, "ivar", operator_loc)
            }
            P::InstanceVariableOrWriteNode { .. } => {
                var_op!(as_instance_variable_or_write_node, "ivar", operator_loc)
            }
            P::GlobalVariableOperatorWriteNode { .. } => var_op!(
                as_global_variable_operator_write_node,
                "gvar",
                binary_operator_loc
            ),
            P::GlobalVariableAndWriteNode { .. } => {
                var_op!(as_global_variable_and_write_node, "gvar", operator_loc)
            }
            P::GlobalVariableOrWriteNode { .. } => {
                var_op!(as_global_variable_or_write_node, "gvar", operator_loc)
            }
            P::LocalVariableOperatorWriteNode { .. } => {
                lvar_op!(as_local_variable_operator_write_node, binary_operator_loc)
            }
            P::LocalVariableAndWriteNode { .. } => {
                lvar_op!(as_local_variable_and_write_node, operator_loc)
            }
            P::LocalVariableOrWriteNode { .. } => {
                lvar_op!(as_local_variable_or_write_node, operator_loc)
            }
            P::ConstantOperatorWriteNode { .. } => {
                const_op!(as_constant_operator_write_node, binary_operator_loc)
            }
            P::ConstantAndWriteNode { .. } => const_op!(as_constant_and_write_node, operator_loc),
            P::ConstantOrWriteNode { .. } => const_op!(as_constant_or_write_node, operator_loc),
            P::ConstantPathOperatorWriteNode { .. } => {
                cpath_op!(as_constant_path_operator_write_node, binary_operator_loc)
            }
            P::ConstantPathAndWriteNode { .. } => {
                cpath_op!(as_constant_path_and_write_node, operator_loc)
            }
            P::ConstantPathOrWriteNode { .. } => {
                cpath_op!(as_constant_path_or_write_node, operator_loc)
            }
            _ => unreachable!(),
        }
    }

    fn visit_index_op_write(&mut self, node: &P<'_>) -> Node {
        macro_rules! index_op {
            ($as:ident, $op:ident) => {{
                let x = node.$as().unwrap();
                let mut args: Vec<Node> = x
                    .arguments()
                    .map(|a| self.visit_all(&a.arguments()))
                    .unwrap_or_default();
                if let Some(b) = x.block() {
                    args.extend(self.visit(&b.as_node()));
                }
                let rcv = self.visit_opt(x.receiver()).unwrap();
                let lhs = self.b_index(
                    rcv,
                    &self.tok(Some(x.opening_loc())),
                    args,
                    &self.tok(Some(x.closing_loc())),
                    "[]",
                );
                let (op, range) = self.op_token(&x.$op());
                let v = self.visit(&x.value()).unwrap();
                self.b_op_assign(lhs, &op, range, v)
            }};
        }
        match node {
            P::IndexOperatorWriteNode { .. } => {
                index_op!(as_index_operator_write_node, binary_operator_loc)
            }
            P::IndexAndWriteNode { .. } => index_op!(as_index_and_write_node, operator_loc),
            P::IndexOrWriteNode { .. } => index_op!(as_index_or_write_node, operator_loc),
            _ => unreachable!(),
        }
    }

    fn visit_if(&mut self, node: &P<'_>) -> Node {
        let x = node.as_if_node().unwrap();
        let Some(if_loc) = x.if_keyword_loc() else {
            // A ternary.
            let cond = self.visit(&x.predicate()).unwrap();
            let then = self.visit_stmts(x.statements());
            let sub = x.subsequent().unwrap();
            let else_node = sub.as_else_node().unwrap();
            let colon = self.tok(Some(else_node.else_keyword_loc()));
            let else_body = self.visit(&sub);
            let map = ternary_map(
                &cond,
                &self.tok(x.then_keyword_loc()),
                &colon,
                else_body.as_ref().unwrap(),
            );
            return n(
                "if",
                vec![
                    Value::from(check_condition(cond)),
                    Value::from(then),
                    Value::from(else_body),
                ],
                map,
            );
        };
        let if_t = self.tok(Some(if_loc));
        let if_range = lc(&if_t).unwrap();
        if if_range.start == node.location().start() as usize {
            let cond = self.visit(&x.predicate()).unwrap();
            let then_t = match x.then_keyword_loc() {
                Some(t) => self.tok(Some(t)),
                None => {
                    let next = x
                        .statements()
                        .map(|s| s.location().start())
                        .or_else(|| x.subsequent().map(|s| s.location().start()))
                        .or_else(|| x.end_keyword_loc().map(|e| e.start()));
                    self.srange_semicolon(
                        x.predicate().location().end() as usize,
                        next.map(|v| v as usize),
                    )
                }
            };
            let then = self.visit_stmts(x.statements());
            let else_t = match x.subsequent() {
                Some(s) if s.as_if_node().is_some() => {
                    self.tok(s.as_if_node().unwrap().if_keyword_loc())
                }
                Some(s) => self.tok(s.as_else_node().map(|e| e.else_keyword_loc())),
                None => None,
            };
            let else_body = self.visit_opt(x.subsequent());
            let end_t = if if_t.as_ref().unwrap().text != b"elsif" {
                self.tok(x.end_keyword_loc())
            } else {
                None
            };
            let map = condition_map(
                &if_t,
                Some(&cond),
                &then_t,
                then.as_ref(),
                &else_t,
                else_body.as_ref(),
                &end_t,
            );
            n(
                "if",
                vec![
                    Value::from(check_condition(cond)),
                    Value::from(then),
                    Value::from(else_body),
                ],
                map,
            )
        } else {
            let then = self.visit_stmts(x.statements());
            let else_body = self.visit_opt(x.subsequent());
            let cond = self.visit(&x.predicate()).unwrap();
            let pre = then.as_ref().or(else_body.as_ref()).unwrap();
            let map = keyword_mod_map(pre, &if_t, &cond);
            n(
                "if",
                vec![
                    Value::from(check_condition(cond)),
                    Value::from(then),
                    Value::from(else_body),
                ],
                map,
            )
        }
    }

    fn visit_unless(&mut self, node: &P<'_>) -> Node {
        let x = node.as_unless_node().unwrap();
        let kw = x.unless_keyword_loc();
        if kw.start() == node.location().start() {
            let cond = self.visit(&x.predicate()).unwrap();
            let then_t = match x.then_keyword_loc() {
                Some(t) => self.tok(Some(t)),
                None => {
                    let next = x
                        .statements()
                        .map(|s| s.location().start())
                        .or_else(|| x.else_clause().map(|s| s.location().start()))
                        .or_else(|| x.end_keyword_loc().map(|e| e.start()));
                    self.srange_semicolon(
                        x.predicate().location().end() as usize,
                        next.map(|v| v as usize),
                    )
                }
            };
            let else_body = x.else_clause().and_then(|e| self.visit(&e.as_node()));
            let else_t = self.tok(x.else_clause().map(|e| e.else_keyword_loc()));
            let then = self.visit_stmts(x.statements());
            let map = condition_map(
                &self.tok(Some(kw)),
                Some(&cond),
                &then_t,
                else_body.as_ref(),
                &else_t,
                then.as_ref(),
                &self.tok(x.end_keyword_loc()),
            );
            n(
                "if",
                vec![
                    Value::from(check_condition(cond)),
                    Value::from(else_body),
                    Value::from(then),
                ],
                map,
            )
        } else {
            let else_body = x.else_clause().and_then(|e| self.visit(&e.as_node()));
            let then = self.visit_stmts(x.statements());
            let cond = self.visit(&x.predicate()).unwrap();
            let pre = else_body.as_ref().or(then.as_ref()).unwrap();
            let map = keyword_mod_map(pre, &self.tok(Some(kw)), &cond);
            n(
                "if",
                vec![
                    Value::from(check_condition(cond)),
                    Value::from(else_body),
                    Value::from(then),
                ],
                map,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn visit_loop(
        &mut self,
        ty: &'static str,
        node: &P<'_>,
        keyword: Location<'_>,
        predicate: P<'_>,
        statements: Option<ruby_prism::StatementsNode<'_>>,
        do_loc: Option<Location<'_>>,
        end_loc: Option<Location<'_>>,
    ) -> Node {
        if node.location().start() == keyword.start() {
            let cond = self.visit(&predicate).unwrap();
            let do_t = match do_loc {
                Some(d) => self.tok(Some(d)),
                None => {
                    let next = statements
                        .as_ref()
                        .map(|s| s.location().start())
                        .or_else(|| end_loc.as_ref().map(|e| e.start()));
                    self.srange_semicolon(
                        predicate.location().end() as usize,
                        next.map(|v| v as usize),
                    )
                }
            };
            let body = self.visit_stmts(statements);
            let map = keyword_map(&self.tok(Some(keyword)), &do_t, &[], &self.tok(end_loc));
            n(
                ty,
                vec![Value::from(check_condition(cond)), Value::from(body)],
                map,
            )
        } else {
            let body = self.visit_stmts(statements).unwrap();
            let cond = self.visit(&predicate).unwrap();
            let map = keyword_mod_map(&body, &self.tok(Some(keyword)), &cond);
            let ty = if body.ty == "kwbegin" {
                if ty == "while" {
                    "while_post"
                } else {
                    "until_post"
                }
            } else {
                ty
            };
            n(
                ty,
                vec![Value::from(check_condition(cond)), Value::from(body)],
                map,
            )
        }
    }

    fn visit_in(&mut self, node: &P<'_>) -> Node {
        let x = node.as_in_node().unwrap();
        let pattern_node = x.pattern();
        let (pattern, guard) = if let Some(i) = pattern_node.as_if_node() {
            let p = self.with(None, None, Some(true), |t| t.visit_stmts(i.statements()));
            let pred = self.visit(&i.predicate()).unwrap();
            let k = self.tok(i.if_keyword_loc());
            let map = guard_map(&k, &pred);
            (p, Some(n("if_guard", vec![Value::from(pred)], map)))
        } else if let Some(u) = pattern_node.as_unless_node() {
            let p = self.with(None, None, Some(true), |t| t.visit_stmts(u.statements()));
            let pred = self.visit(&u.predicate()).unwrap();
            let k = self.tok(Some(u.unless_keyword_loc()));
            let map = guard_map(&k, &pred);
            (p, Some(n("unless_guard", vec![Value::from(pred)], map)))
        } else {
            (
                self.with(None, None, Some(true), |t| t.visit(&pattern_node)),
                None,
            )
        };
        let then_t = match x.then_keyword_loc() {
            Some(t) => self.tok(Some(t)),
            None => self.srange_semicolon(
                pattern_node.location().end() as usize,
                x.statements().map(|s| s.location().start() as usize),
            ),
        };
        let body = self.visit_stmts(x.statements());
        let children_exprs: Vec<Option<Range>> = [&pattern, &guard, &body]
            .iter()
            .filter(|c| c.is_some())
            .map(|c| expr_of(c))
            .collect();
        let map = keyword_map(
            &self.tok(Some(x.in_keyword_loc())),
            &then_t,
            &children_exprs,
            &None,
        );
        n(
            "in_pattern",
            vec![Value::from(pattern), Value::from(guard), Value::from(body)],
            map,
        )
    }

    fn multi_target_elements(
        &mut self,
        lefts: &ruby_prism::NodeList<'_>,
        rest: Option<P<'_>>,
        rights: &ruby_prism::NodeList<'_>,
    ) -> Vec<Node> {
        let mut out = self.visit_all(lefts);
        if let Some(rest) = rest {
            if rest.as_implicit_rest_node().is_none() {
                out.extend(self.visit(&rest));
            }
        }
        out.extend(self.visit_all(rights));
        out
    }

    fn visit_multi_write(&mut self, node: &P<'_>) -> Node {
        let x = node.as_multi_write_node().unwrap();
        // `(a, b) = 1` with only one parenthesized target unwraps it, as the parser gem does.
        let mut lefts: Vec<P<'_>> = x.lefts().iter().collect();
        let mut rest = x.rest().filter(|r| r.as_implicit_rest_node().is_none());
        let mut rights: Vec<P<'_>> = x.rights().iter().collect();
        while x.rest().is_none() && lefts.len() + rest.iter().count() + rights.len() == 1 {
            let only = lefts
                .first()
                .map(dup)
                .or(rest.as_ref().map(dup))
                .or(rights.first().map(dup))
                .unwrap();
            let Some(mt) = only.as_multi_target_node() else {
                break;
            };
            lefts = mt.lefts().iter().collect();
            rest = mt.rest().filter(|r| r.as_implicit_rest_node().is_none());
            rights = mt.rights().iter().collect();
        }
        let mut elements = Vec::new();
        for l in &lefts {
            elements.extend(self.visit(l));
        }
        if let Some(r) = &rest {
            elements.extend(self.visit(r));
        }
        for rr in &rights {
            elements.extend(self.visit(rr));
        }
        let map = collection_map(
            &self.tok(x.lparen_loc()),
            &exprs(&elements),
            &self.tok(x.rparen_loc()),
        );
        let lhs = n("mlhs", vals(elements), map);
        let value = self.visit(&x.value()).unwrap();
        let map = binary_op_map(&lhs, &self.tok(Some(x.operator_loc())), &value);
        n("masgn", vec![Value::from(lhs), Value::from(value)], map)
    }

    fn visit_string(&mut self, node: &P<'_>) -> Node {
        let x = node.as_string_node().unwrap();
        let opening = self.tok(x.opening_loc());
        let content = r(&x.content_loc());
        if is_heredoc(&opening) {
            let part = RawPart::Str {
                unescaped: x.unescaped().to_vec(),
                content,
                location: content,
            };
            return self.visit_heredoc(&opening, vec![part], x.closing_loc().unwrap(), false);
        }
        if opening.as_ref().is_some_and(|t| t.text == b"?") {
            let t = self.tok_v(x.unescaped(), r(&node.location()));
            return n(
                "str",
                vec![Value::Str(x.unescaped().to_vec())],
                prefix_string_map(&t),
            );
        }
        if opening.as_ref().is_some_and(|t| t.text.starts_with(b"%")) && x.unescaped().is_empty() {
            return self.b_string_compose(&opening, Vec::new(), &self.tok(x.closing_loc()));
        }
        let parts = if self.slice(content).contains(&b'\n') {
            self.string_nodes_from_line_continuations(
                x.unescaped(),
                self.slice(content),
                content.start,
                &opening,
            )
        } else {
            vec![self.b_string_internal(&self.tok_v(x.unescaped(), content))]
        };
        self.b_string_compose(&opening, parts, &self.tok(x.closing_loc()))
    }

    fn visit_symbol(&mut self, node: &P<'_>) -> Node {
        let x = node.as_symbol_node().unwrap();
        let name = Value::Sym(super::ast::symbol_name(x.unescaped()));
        if x.closing_loc().is_none() {
            let t = self.tok_v(x.unescaped(), r(&node.location()));
            if x.opening_loc().is_none() {
                return n("sym", vec![name], unquoted_map(&t));
            }
            return n("sym", vec![name], prefix_string_map(&t));
        }
        let content = r(&x.content_loc());
        let opening = self.tok(x.opening_loc());
        let parts = if content.start == content.end {
            Vec::new()
        } else if self.slice(content).contains(&b'\n') {
            self.string_nodes_from_line_continuations(
                x.unescaped(),
                self.slice(content),
                content.start,
                &opening,
            )
        } else {
            vec![self.b_string_internal(&self.tok_v(x.unescaped(), content))]
        };
        self.b_symbol_compose(&opening, parts, &self.tok(x.closing_loc()))
    }

    fn visit_regexp_literal(
        &mut self,
        opening_loc: Location<'_>,
        content_loc: Location<'_>,
        unescaped: &[u8],
        closing_loc: Location<'_>,
    ) -> Node {
        let opening = self.tok(Some(opening_loc));
        let content = r(&content_loc);
        let parts = if content.start == content.end {
            Vec::new()
        } else if self.slice(content).contains(&b'\n') {
            self.string_nodes_from_line_continuations(
                unescaped,
                self.slice(content),
                content.start,
                &opening,
            )
        } else {
            vec![self.b_string_internal(&self.tok_v(unescaped, content))]
        };
        self.regexp_with_closing(&opening, parts, closing_loc)
    }

    fn regexp_with_closing(
        &mut self,
        opening: &Tok,
        parts: Vec<Node>,
        closing_loc: Location<'_>,
    ) -> Node {
        let c = r(&closing_loc);
        let closing_text = closing_loc.as_slice();
        let end_t = self.tok_v(&closing_text[..1], Range::new(c.start, c.start + 1));
        let options =
            self.b_regexp_options(&self.tok_v(&closing_text[1..], Range::new(c.start + 1, c.end)));
        self.b_regexp_compose(opening, parts, &end_t, options)
    }

    fn visit_regexp_parts(
        &mut self,
        opening_loc: Location<'_>,
        parts: &ruby_prism::NodeList<'_>,
        closing_loc: Location<'_>,
    ) -> Node {
        let opening = self.tok(Some(opening_loc));
        let parts = self.string_nodes_from_interpolation(parts, &opening);
        self.regexp_with_closing(&opening, parts, closing_loc)
    }

    fn string_nodes_from_interpolation(
        &mut self,
        parts: &ruby_prism::NodeList<'_>,
        opening: &Tok,
    ) -> Vec<Node> {
        let mut out = Vec::new();
        for part in parts {
            if let Some(s) = part.as_string_node() {
                let content = r(&s.content_loc());
                if s.opening_loc().is_none() && self.slice(content).contains(&b'\n') {
                    out.extend(self.string_nodes_from_line_continuations(
                        s.unescaped(),
                        self.slice(content),
                        content.start,
                        opening,
                    ));
                    continue;
                }
            }
            out.extend(self.visit(&part));
        }
        out
    }

    fn interp_parts_raw(&mut self, parts: &ruby_prism::NodeList<'_>) -> Vec<RawPart> {
        let mut out = Vec::new();
        for part in parts {
            if let Some(s) = part.as_string_node() {
                out.push(RawPart::Str {
                    unescaped: s.unescaped().to_vec(),
                    content: r(&s.content_loc()),
                    location: r(&part.location()),
                });
            } else if let Some(v) = self.visit(&part) {
                out.push(RawPart::Other(v));
            } else {
                out.push(RawPart::Other(n0("begin", Map::none())));
            }
        }
        out
    }

    /// `visit_heredoc`: joins the lines of a heredoc's string parts as the parser gem's lexer
    /// would have, and puts the indentation of a `<<~` heredoc that starts with an interpolation
    /// back in front.
    fn visit_heredoc(
        &mut self,
        opening: &Tok,
        parts: Vec<RawPart>,
        closing_loc: Location<'_>,
        xstring: bool,
    ) -> Node {
        let mut children: Vec<Node> = Vec::new();
        let mut indented = false;
        let squiggly = opening.as_ref().unwrap().text.starts_with(b"<<~");
        if squiggly && !parts.is_empty() && !matches!(parts[0], RawPart::Str { .. }) {
            if let RawPart::Other(first) = &parts[0] {
                let loc = expr(first);
                let start = line_start(self.src, loc.start);
                let range = Range::new(start, loc.end);
                children.push(self.b_string_internal(&self.tok_r(range)));
                indented = true;
            }
        }
        for part in parts {
            let pushing: Vec<Node> = match part {
                RawPart::Str {
                    unescaped,
                    content,
                    location,
                } => {
                    if self.slice(content).contains(&b'\n') {
                        self.string_nodes_from_line_continuations(
                            &unescaped,
                            self.slice(content),
                            location.start,
                            opening,
                        )
                    } else {
                        let s = self.b_string_internal(&self.tok_v(&unescaped, content));
                        vec![s]
                    }
                }
                RawPart::Other(n) => vec![n],
            };
            for child in pushing {
                if child.ty == "str"
                    && matches!(child.children.last(), Some(Value::Str(s)) if s.is_empty())
                {
                    continue;
                }
                let append = child.ty == "str"
                    && children.last().is_some_and(|last| {
                        last.ty == "str" && matches!(last.children.first(), Some(Value::Str(s)) if !s.ends_with(b"\n"))
                    });
                if append {
                    let last = children.pop().unwrap();
                    let mut text = match &last.children[0] {
                        Value::Str(s) => s.clone(),
                        _ => Vec::new(),
                    };
                    if let Value::Str(s) = &child.children[0] {
                        text.extend_from_slice(s);
                    }
                    let e = expr(&last).join(expr(&child));
                    let loc = last.loc.with_expression(Some(e));
                    children.push(n("str", vec![Value::Str(text)], loc));
                } else {
                    children.push(child);
                }
            }
        }
        let closing = closing_loc.as_slice();
        let trailing_ws = closing
            .iter()
            .rev()
            .take_while(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\x0b'))
            .count();
        let mut chomped = closing.to_vec();
        if chomped.ends_with(b"\r\n") {
            chomped.truncate(chomped.len() - 2);
        } else if chomped.ends_with(b"\n") || chomped.ends_with(b"\r") {
            chomped.truncate(chomped.len() - 1);
        }
        let c = r(&closing_loc);
        let closing_t = self.tok_v(&chomped, Range::new(c.start, c.end - trailing_ws));
        let mut composed = if xstring {
            self.b_xstring_compose(opening, children.clone(), &closing_t)
        } else {
            self.b_string_compose(opening, children.clone(), &closing_t)
        };
        if indented {
            composed.children = vals(children[1..].to_vec());
        }
        composed
    }

    /// `string_nodes_from_line_continuations`: one `str` per source line of a literal, or per
    /// line the escapes produce, as the parser gem's lexer splits them.
    fn string_nodes_from_line_continuations(
        &self,
        unescaped: &[u8],
        escaped: &[u8],
        start_offset: usize,
        opening: &Tok,
    ) -> Vec<Node> {
        let unescaped_lines = lines(unescaped);
        let escaped_lines = lines(escaped);
        let open = opening.as_ref().map(|t| t.text.as_slice());
        let percent_array = open.is_some_and(|o| {
            o.starts_with(b"%w")
                || o.starts_with(b"%W")
                || o.starts_with(b"%i")
                || o.starts_with(b"%I")
        });
        let regex = open.is_some_and(|o| o == b"/" || o.starts_with(b"%r"));
        let mut start_offset = start_offset;
        let mut out = Vec::new();
        if open.is_some_and(|o| {
            o.ends_with(b"'")
                || o.starts_with(b"%q")
                || o.starts_with(b"%s")
                || o.starts_with(b"%w")
                || o.starts_with(b"%i")
        }) {
            let mut current_length = 0;
            let mut current_line: Vec<u8> = Vec::new();
            for (index, escaped_line) in escaped_lines.iter().enumerate() {
                let unescaped_line = unescaped_lines.get(index).copied().unwrap_or(b"");
                current_length += escaped_line.len();
                current_line.extend_from_slice(unescaped_line);
                if percent_array
                    && odd_backslashes_before_newline(escaped_line)
                    && index != escaped_lines.len() - 1
                {
                    continue;
                }
                let s = self.b_string_internal(&self.tok_v(
                    &current_line,
                    Range::new(start_offset, start_offset + current_length),
                ));
                start_offset += escaped_line.len();
                current_line.clear();
                current_length = 0;
                out.push(s);
            }
            return out;
        }
        let mut escaped_lengths: Vec<usize> = Vec::new();
        let mut normalized_lengths: Vec<usize> = Vec::new();
        let mut do_next_tokens: Vec<bool> = Vec::new();
        // `chunk_while`: a line joins the next one when it ends in an odd number of backslashes.
        let mut chunks: Vec<Vec<&[u8]>> = Vec::new();
        for line in &escaped_lines {
            match chunks.last_mut() {
                Some(chunk) if odd_backslashes_before_crlf(chunk.last().unwrap()) => {
                    chunk.push(line)
                }
                _ => chunks.push(vec![line]),
            }
        }
        for chunk in &chunks {
            escaped_lengths.push(chunk.iter().map(|l| l.len()).sum());
            let unescaped_count = if regex {
                0
            } else {
                chunk
                    .iter()
                    .map(|line| {
                        let mut count = count_escaped_n(line);
                        if ends_with_escaped_n(line) && count > 0 {
                            count -= 1;
                        }
                        count
                    })
                    .sum()
            };
            let extra = if percent_array { chunk.len() } else { 1 };
            let total = unescaped_count + extra;
            normalized_lengths.extend(std::iter::repeat_n(0, total));
            let last = normalized_lengths.len() - 1;
            normalized_lengths[last] = chunk.iter().map(|l| l.len()).sum();
            do_next_tokens.extend(std::iter::repeat_n(false, total));
            let last = do_next_tokens.len() - 1;
            do_next_tokens[last] = true;
        }
        let mut current_line: Vec<u8> = Vec::new();
        let mut current_normalized = 0;
        let mut emitted = 0;
        for (index, unescaped_line) in unescaped_lines.iter().enumerate() {
            current_line.extend_from_slice(unescaped_line);
            current_normalized += normalized_lengths.get(index).copied().unwrap_or(0);
            if do_next_tokens.get(index).copied().unwrap_or(false) {
                let s = self.b_string_internal(&self.tok_v(
                    &current_line,
                    Range::new(start_offset, start_offset + current_normalized),
                ));
                start_offset += escaped_lengths.get(emitted).copied().unwrap_or(0);
                current_line.clear();
                current_normalized = 0;
                emitted += 1;
                out.push(s);
            }
        }
        out
    }
}

/// `String#lines`: lines with their newline kept.
fn lines(s: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, &b) in s.iter().enumerate() {
        if b == b'\n' {
            out.push(&s[start..=i]);
            start = i + 1;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// `escaped_line[/(\\)*\n$/, 1]&.length&.odd?` as Ruby evaluates it: the capture holds only the
/// last repetition, so it is one backslash or none.
fn odd_backslashes_before_newline(line: &[u8]) -> bool {
    line.ends_with(b"\\\n")
}

/// `before[/(\\*)\r?\n$/, 1]&.length&.odd?`.
fn odd_backslashes_before_crlf(line: &[u8]) -> bool {
    let mut end = line.len();
    if end == 0 || line[end - 1] != b'\n' {
        return false;
    }
    end -= 1;
    if end > 0 && line[end - 1] == b'\r' {
        end -= 1;
    }
    let count = line[..end]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count();
    count % 2 == 1
}

/// `line.scan(/(\\*)n/).count { |(backslashes)| backslashes&.length&.odd? }`.
fn count_escaped_n(line: &[u8]) -> usize {
    let mut count = 0;
    let mut i = 0;
    while i < line.len() {
        if line[i] == b'\\' || line[i] == b'n' {
            let start = i;
            while i < line.len() && line[i] == b'\\' {
                i += 1;
            }
            if i < line.len() && line[i] == b'n' {
                if (i - start) % 2 == 1 {
                    count += 1;
                }
                i += 1;
                continue;
            }
            if i == start {
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    count
}

/// `line.match?(/(?:\A|[^\\])(?:\\\\)*\\n\z/)`.
fn ends_with_escaped_n(line: &[u8]) -> bool {
    if !line.ends_with(b"\\n") {
        return false;
    }
    let before = &line[..line.len() - 2];
    let backslashes = before.iter().rev().take_while(|&&b| b == b'\\').count();
    backslashes % 2 == 0
}

/// The parser-gem tree of a Ruby source, or the first syntax error prism reports.
pub fn parse(src: &[u8], path: &str) -> Result<Option<Node>, String> {
    parse_in(src, path, false)
}

/// `parse` of a source that is ASCII-8BIT when `binary`, else UTF-8.
pub fn parse_in(src: &[u8], path: &str, binary: bool) -> Result<Option<Node>, String> {
    parse_with_comments_in(src, path, binary).map(|(n, _)| n)
}

/// `parse_with_comments`: the tree and the byte range of every comment, `#` and `=begin` alike,
/// in source order, of a UTF-8 source.
pub fn parse_with_comments(src: &[u8], path: &str) -> Result<(Option<Node>, Vec<Range>), String> {
    parse_with_comments_in(src, path, false)
}

/// `parse_with_comments` of a source that is ASCII-8BIT when `binary`, else UTF-8.
pub fn parse_with_comments_in(
    src: &[u8],
    path: &str,
    binary: bool,
) -> Result<(Option<Node>, Vec<Range>), String> {
    // The options `Prism::Translation::Parser34` passes: Ruby 3.4 syntax, and a partial script,
    // so a `break` or `next` at the top level is not an error. The parser gem has re-encoded
    // any other source to UTF-8, so the encoding is locked there (`encoding: false`): a magic
    // comment that names the source's old encoding no longer applies.
    let options = ruby_prism::Options::default()
        .filepath(path)
        .version(ruby_prism::Version::CRuby3_4)
        .partial_script(true)
        .encoding_locked(!binary)
        .build();
    let result = ruby_prism::parse_with_options(src, &options);
    if let Some(e) = result.errors().next() {
        return Err(bytes_str(e.message()));
    }
    let comments = result.comments().map(|c| r(&c.location())).collect();
    let mut t = Translator::new(src, path);
    Ok((t.visit(&result.node()), comments))
}

/// The source as the parser gem's `Source::Buffer` holds it: every `\r\n` becomes `\n`. Steep's
/// ranges count over this text, so scarp parses it and reports over it too.
pub fn buffer_source(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        if src[i] == b'\r' && src.get(i + 1) == Some(&b'\n') {
            i += 1;
            continue;
        }
        out.push(src[i]);
        i += 1;
    }
    out
}
