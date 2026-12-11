//! A text form of the Ruby tree, the same as `test/support/ruby_dump.rb` prints from the parser
//! gem, so the two can be compared line by line. Offsets are characters.

use super::ast::{Node, Value};

/// Ruby's `String#inspect` of a binary string, with `#` unescaped unless it starts an
/// interpolation, as the Ruby dumper prints it.
pub fn inspect_bytes(bytes: &[u8]) -> String {
    let mut out = String::from("\"");
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\t' => out.push_str("\\t"),
            b'\r' => out.push_str("\\r"),
            0x0c => out.push_str("\\f"),
            0x0b => out.push_str("\\v"),
            0x08 => out.push_str("\\b"),
            0x07 => out.push_str("\\a"),
            0x1b => out.push_str("\\e"),
            b'#' if matches!(bytes.get(i + 1), Some(b'{') | Some(b'$') | Some(b'@')) => {
                out.push_str("\\#")
            }
            0x20..=0x7e => out.push(b as char),
            _ => out.push_str(&format!("\\x{b:02X}")),
        }
    }
    out.push('"');
    out
}

struct Chars {
    /// The character offset of each byte offset.
    table: Vec<usize>,
}

impl Chars {
    fn new(src: &[u8]) -> Chars {
        let mut table = Vec::with_capacity(src.len() + 1);
        let mut chars = 0;
        let text = String::from_utf8_lossy(src);
        if text.len() != src.len() {
            // Not UTF-8: Ruby would count bytes of a broken string; count bytes too.
            return Chars {
                table: (0..=src.len()).collect(),
            };
        }
        for (i, _) in src.iter().enumerate() {
            table.push(chars);
            if !text.is_char_boundary(i + 1) {
                continue;
            }
            chars += 1;
        }
        table.push(chars);
        // Bytes inside a character map to the character's start.
        let mut fixed = table.clone();
        let mut last = 0;
        for (i, v) in fixed.iter_mut().enumerate() {
            if text.is_char_boundary(i) {
                last = *v;
            } else {
                *v = last;
            }
        }
        Chars { table: fixed }
    }

    fn at(&self, byte: usize) -> usize {
        self.table[byte.min(self.table.len() - 1)]
    }
}

fn value(v: &Value, depth: usize, chars: &Chars, out: &mut String) {
    let pad = "  ".repeat(depth);
    match v {
        Value::Nil => out.push_str(&format!("{pad}nil\n")),
        Value::Node(n) => node(n, depth, chars, out),
        Value::Sym(s) => out.push_str(&format!(
            "{pad}:{}\n",
            inspect_bytes(&super::ast::symbol_bytes(s))
        )),
        Value::Str(s) => out.push_str(&format!("{pad}{}\n", inspect_bytes(s))),
        Value::Int(i) => out.push_str(&format!("{pad}int {i}\n")),
        Value::Float(f) => out.push_str(&format!("{pad}float {:016x}\n", f.to_bits())),
        Value::Rational(a, b) => out.push_str(&format!("{pad}rational {a}/{b}\n")),
        Value::Complex(re, im) => {
            out.push_str(&format!("{pad}complex\n"));
            value(re, depth + 1, chars, out);
            value(im, depth + 1, chars, out);
        }
        Value::TypeComment(c) => out.push_str(&format!(
            "{pad}{:?} {}-{}\n",
            c.kind,
            chars.at(c.location.start),
            chars.at(c.location.end)
        )),
    }
}

fn node(n: &Node, depth: usize, chars: &Chars, out: &mut String) {
    let mut line = format!("{}{}", "  ".repeat(depth), n.ty);
    if n.loc.kind == super::ast::MapKind::None {
        line.push_str(" nil");
    } else {
        let range = |r: Option<super::ast::Range>| match r {
            Some(r) => format!("{}-{}", chars.at(r.start), chars.at(r.end)),
            None => "nil".to_string(),
        };
        line.push_str(&format!(
            " {} @{}",
            n.loc.kind.class_name(),
            range(n.loc.expression)
        ));
        let mut fields: Vec<_> = n.loc.fields().to_vec();
        fields.sort_by_key(|(k, _)| *k);
        for (k, r) in fields {
            line.push_str(&format!(" {k}={}", range(Some(r))));
        }
    }
    out.push_str(&line);
    out.push('\n');
    for c in &n.children {
        value(c, depth + 1, chars, out);
    }
}

/// The dump of a parse: the tree, `nil` for an empty program, or `syntax error`.
/// `binary` is an ASCII-8BIT source, whose positions count bytes.
pub fn dump(src: &[u8], binary: bool, tree: &Result<Option<Node>, String>) -> String {
    let chars = if binary {
        Chars {
            table: (0..=src.len()).collect(),
        }
    } else {
        Chars::new(src)
    };
    let mut out = String::new();
    match tree {
        Err(_) => out.push_str("syntax error\n"),
        Ok(None) => out.push_str("nil\n"),
        Ok(Some(n)) => node(n, 0, &chars, &mut out),
    }
    out
}
