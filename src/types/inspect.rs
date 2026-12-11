//! Ruby's `String#inspect` and `Symbol#inspect` for the values a literal
//! type holds. Steep prints a literal type with `value.inspect`, so these
//! decide the text of every message that names one.
//!
//! The boundary is the printable test: Ruby asks Onigmo's Unicode tables,
//! and scarp carries no Unicode tables (no dependency for them). Control
//! characters, U+2028, U+2029, and noncharacters are escaped as Ruby escapes
//! them; an unassigned code point, which Ruby also escapes, prints as itself.

/// `String#inspect` of a UTF-8 string.
pub fn string(s: &str) -> String {
    let mut out = String::from("\"");
    out.push_str(&string_body(s));
    out.push('"');
    out
}

fn string_body(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0c}' => out.push_str("\\f"),
            '\u{0b}' => out.push_str("\\v"),
            '\u{08}' => out.push_str("\\b"),
            '\u{07}' => out.push_str("\\a"),
            '\u{1b}' => out.push_str("\\e"),
            // `#{`, `#$` and `#@` would interpolate if the text were read back.
            '#' if matches!(chars.get(i + 1), Some('{' | '$' | '@')) => out.push_str("\\#"),
            // A byte of a symbol's name that is no part of UTF-8, as Ruby escapes it.
            c if crate::ruby::ast::raw_byte(c).is_some() => {
                out.push_str(&format!(
                    "\\x{:02X}",
                    crate::ruby::ast::raw_byte(c).unwrap_or(0)
                ));
            }
            c if !printable(c) => {
                let n = c as u32;
                if n > 0xFFFF {
                    out.push_str(&format!("\\u{{{:X}}}", n));
                } else {
                    out.push_str(&format!("\\u{:04X}", n));
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn printable(c: char) -> bool {
    let n = c as u32;
    let noncharacter = (0xFDD0..=0xFDEF).contains(&n) || (n & 0xFFFE) == 0xFFFE;
    !(n < 0x20 || (0x7F..=0x9F).contains(&n) || n == 0x2028 || n == 0x2029 || noncharacter)
}

/// `Symbol#inspect`: bare when Ruby could read the name back as a symbol
/// literal, quoted otherwise.
pub fn symbol(s: &str) -> String {
    if simple_symbol(s) {
        format!(":{s}")
    } else {
        format!(":\"{}\"", string_body(s))
    }
}

const OPERATORS: &[&str] = &[
    "[]", "[]=", "+", "-", "*", "**", "!", "!=", "!~", "=~", "==", "===", "<=>", "<", "<=", ">",
    ">=", "<<", ">>", "%", "/", "&", "|", "^", "~", "+@", "-@", "`",
];

fn ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii()
}

fn identifier(s: &str) -> bool {
    let mut cs = s.chars();
    match cs.next() {
        Some(c) if ident_start(c) => cs.all(ident_char),
        _ => false,
    }
}

fn simple_symbol(s: &str) -> bool {
    if s.chars()
        .any(|c| !printable(c) || crate::ruby::ast::raw_byte(c).is_some())
    {
        return false;
    }
    if OPERATORS.contains(&s) {
        return true;
    }
    if let Some(rest) = s.strip_prefix('$') {
        if identifier(rest) {
            return true;
        }
        if rest.len() == 1 && r#"~*$?!@/\;,.=:<>"&`'+0"#.contains(rest) {
            return true;
        }
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
        if let Some(r) = rest.strip_prefix('-') {
            let mut cs = r.chars();
            return matches!((cs.next(), cs.next()), (Some(c), None) if ident_char(c));
        }
        return false;
    }
    if let Some(rest) = s.strip_prefix("@@") {
        return identifier(rest);
    }
    if let Some(rest) = s.strip_prefix('@') {
        return identifier(rest);
    }
    let base = s
        .strip_suffix('?')
        .or_else(|| s.strip_suffix('!'))
        .or_else(|| s.strip_suffix('='))
        .unwrap_or(s);
    identifier(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_ruby_prints_bare() {
        for s in [
            "a", "a?", "Foo=", "[]=", "$-w", "$1", "@@a", "<=>", "é", "A?",
        ] {
            assert_eq!(symbol(s), format!(":{s}"));
        }
        for s in [
            "a b", "", "$-", "$-ww", "@", "@1", "a=?", "1a", "foo!=", "!@",
        ] {
            assert_eq!(symbol(s), format!(":\"{s}\""));
        }
    }

    #[test]
    fn strings_escape_as_ruby_does() {
        assert_eq!(string("a\"\\\n#{x}#a"), "\"a\\\"\\\\\\n\\#{x}#a\"");
        assert_eq!(
            string("\u{1}\u{7f}\u{10ffff}"),
            "\"\\u0001\\u007F\\u{10FFFF}\""
        );
    }
}
