//! The syntax of the rbs gem 4.3 that the parser in the `ruby-rbs` crate, an older one, refuses
//! or reads in another way: the self type `singleton(C)` of a module, a name with a character
//! outside ASCII, an uppercase `\x4F`, an empty type parameter list, and the escapes of a string.
//!
//! The parser is not forked. A text it refuses is rewritten, with every byte offset kept, to one
//! it reads, and the parts that were rewritten are read back from the text as written. An error
//! of the older parser becomes the error the gem raises there.
//!
//! The boundary: text in, text or an error out. `convert` runs the parser.

use super::ast::Loc;
use super::convert::ParseError;

/// A module's self type `singleton(C)`, by its place in the text.
#[derive(Clone, Copy, Debug)]
pub struct SingletonSelf {
    pub start: usize,
    pub end: usize,
    pub name_start: usize,
}

/// What a rewrite did to a text.
pub enum Rewrite {
    /// The text the parser reads next, with the self type it no longer shows.
    Text(String, Option<SingletonSelf>),
    /// The error of the gem at the place.
    Error(ParseError),
}

/// `error`, which the parser gave for `text`, rewritten: another text to parse, or the gem's
/// error. `masked` says that the names outside ASCII are already replaced.
pub fn rewrite(text: &str, error: &ParseError, masked: bool) -> Rewrite {
    let start = error.token.start;
    if error.token_type == "kSINGLETON"
        && error.message.starts_with("expected one of")
        && matches!(previous_character(text, start), Some(':' | ','))
    {
        return singleton_self(text, error);
    }
    if let Some(t) = lowercase_hex_escapes(text, start) {
        return Rewrite::Text(t, None);
    }
    if !masked && let Some(t) = mask_names(text) {
        return Rewrite::Text(t, None);
    }
    Rewrite::Error(
        empty_type_params(text, error)
            .or_else(|| forwarding_param(text, error))
            .unwrap_or_else(|| error.clone()),
    )
}

/// The last character in front of `at` that is no space and in no comment.
fn previous_character(text: &str, at: usize) -> Option<char> {
    let mut end = at;
    loop {
        let line = text[..end].rfind('\n').map_or(0, |i| i + 1);
        let code = text[line..end].split('#').next().unwrap_or_default();
        if let Some(c) = code.trim_end().chars().next_back() {
            return Some(c);
        }
        end = line.checked_sub(1)?;
    }
}

/// The offset of the next token from `at`, past spaces and comments.
fn skip_trivia(text: &str, mut at: usize) -> usize {
    let bytes = text.as_bytes();
    while at < bytes.len() {
        match bytes[at] {
            b' ' | b'\t' | b'\n' | b'\r' => at += 1,
            b'#' => at += text[at..].find('\n').unwrap_or(text.len() - at),
            _ => break,
        }
    }
    at
}

/// `singleton(C)` where a module's self type stands, as `parse_module_self_types` reads it. The
/// parser then sees `C` alone.
fn singleton_self(text: &str, error: &ParseError) -> Rewrite {
    let start = error.token.start;
    let open = skip_trivia(text, error.token.end);
    if !text[open..].starts_with('(') {
        return Rewrite::Error(expected(text, open, "expected a token `pLPAREN`"));
    }
    let name_start = skip_trivia(text, open + 1);
    let name = &text[name_start..];
    let name = &name[..name
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .unwrap_or(name.len())];
    let last = name.rsplit("::").next().unwrap_or_default();
    if !last.starts_with(|c: char| c.is_ascii_uppercase()) {
        let at = name_start + name.len() - last.len();
        let message = "expected one of class/module/constant name";
        return Rewrite::Error(expected(text, at, message));
    }
    let close = skip_trivia(text, name_start + name.len());
    if !text[close..].starts_with(')') {
        return Rewrite::Error(expected(text, close, "expected a token `pRPAREN`"));
    }
    let after = skip_trivia(text, close + 1);
    if text[after..].starts_with('[') {
        let message = "type arguments are not allowed for singleton self types";
        return Rewrite::Error(expected(text, after, message));
    }
    let blank = |s: &str| -> String {
        s.chars()
            .flat_map(|c| {
                let (c, n) = if c == '\n' {
                    ('\n', 1)
                } else {
                    (' ', c.len_utf8())
                };
                std::iter::repeat_n(c, n)
            })
            .collect()
    };
    let end = close + 1;
    let rewritten = [
        &text[..start],
        &blank(&text[start..name_start]),
        name,
        &blank(&text[name_start + name.len()..end]),
        &text[end..],
    ]
    .concat();
    let place = SingletonSelf {
        start,
        end,
        name_start,
    };
    Rewrite::Text(rewritten, Some(place))
}

/// The error `message` at the token that starts at `at`. The place is inside a module's header,
/// where these tokens can stand.
fn expected(text: &str, at: usize, message: &str) -> ParseError {
    let rest = &text[at..];
    let word = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    let (len, token_type) = match rest.chars().next() {
        None => (0, "pEOF"),
        Some('(') => (1, "pLPAREN"),
        Some(')') => (1, "pRPAREN"),
        Some(',') => (1, "pCOMMA"),
        Some(':') if rest.starts_with("::") => (2, "pCOLON2"),
        Some(':') => (1, "pCOLON"),
        Some('[') if rest.starts_with("[]") => (2, "pAREF_OPR"),
        Some('[') => (1, "pLBRACKET"),
        Some(']') => (1, "pRBRACKET"),
        Some('<') => (1, "pLT"),
        Some('_') if rest[1..].starts_with(|c: char| c.is_ascii_uppercase()) => (word, "tULIDENT"),
        Some('_') => (word, "tULLIDENT"),
        Some(c) if c.is_ascii_uppercase() => (word, "tUIDENT"),
        Some(c) if c.is_ascii_lowercase() => {
            let kind = match &rest[..word] {
                "end" => "kEND",
                "def" => "kDEF",
                "include" => "kINCLUDE",
                "extend" => "kEXTEND",
                "prepend" => "kPREPEND",
                "class" => "kCLASS",
                "module" => "kMODULE",
                "interface" => "kINTERFACE",
                "type" => "kTYPE",
                "singleton" => "kSINGLETON",
                "self" => "kSELF",
                "instance" => "kINSTANCE",
                "attr_reader" => "kATTRREADER",
                "attr_writer" => "kATTRWRITER",
                "attr_accessor" => "kATTRACCESSOR",
                "alias" => "kALIAS",
                "public" => "kPUBLIC",
                "private" => "kPRIVATE",
                "untyped" => "kUNTYPED",
                "void" => "kVOID",
                "bool" => "kBOOL",
                "nil" => "kNIL",
                "top" => "kTOP",
                "bot" => "kBOT",
                "true" => "kTRUE",
                "false" => "kFALSE",
                _ => "tLIDENT",
            };
            (word, kind)
        }
        Some(c) => (c.len_utf8(), "ErrorToken"),
    };
    ParseError {
        message: message.to_string(),
        token: Loc {
            start: at,
            end: at + len,
            ..Loc::default()
        },
        token_type: token_type.to_string(),
    }
}

/// The text with the digits of each `\x4F` of the string at `at` in lowercase, which is the
/// same string. The older lexer reads lowercase digits alone.
fn lowercase_hex_escapes(text: &str, at: usize) -> Option<String> {
    let open = at + text.get(at..)?.starts_with(':') as usize;
    if !text[open..].starts_with('"') {
        return None;
    }
    let mut bytes = text.as_bytes().to_vec();
    let mut changed = false;
    let mut i = open + 1;
    while i < bytes.len() && bytes[i] != b'"' {
        if bytes[i] != b'\\' {
            i += 1;
            continue;
        }
        if bytes.get(i + 1) == Some(&b'x') {
            for b in bytes.iter_mut().skip(i + 2).take(2) {
                if !b.is_ascii_hexdigit() {
                    break;
                }
                changed |= b.is_ascii_uppercase();
                b.make_ascii_lowercase();
            }
        }
        i += 2;
    }
    changed.then(|| String::from_utf8(bytes).expect("only ASCII bytes changed"))
}

/// The text with every character outside ASCII that a name can hold replaced by ASCII letters,
/// the same ones for the same character, or `None` where it has none. Comments, strings,
/// annotations, and global names keep theirs, which the parser reads.
fn mask_names(text: &str) -> Option<String> {
    let mut letters: Vec<(char, String)> = Vec::new();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let copy_until = |rest: &mut &str, out: &mut String, len: usize| {
        out.push_str(&rest[..len]);
        *rest = &rest[len..];
    };
    while let Some(c) = rest.chars().next() {
        let skipped = match c {
            '#' => rest.find('\n').unwrap_or(rest.len()),
            '"' | '\'' => string_length(rest, c),
            '%' if rest.starts_with("%a") => annotation_length(rest),
            '$' => rest
                .find(|c: char| c.is_whitespace() || ":)(".contains(c))
                .unwrap_or(rest.len()),
            _ => 0,
        };
        if skipped > 0 {
            copy_until(&mut rest, &mut out, skipped);
        } else if c.is_ascii() || c == '\u{FFFD}' {
            copy_until(&mut rest, &mut out, c.len_utf8());
        } else {
            let known = letters.iter().find(|(k, _)| *k == c);
            let mask = match known {
                Some((_, mask)) => mask.clone(),
                None => {
                    let nth = letters
                        .iter()
                        .filter(|(k, _)| k.len_utf8() == c.len_utf8())
                        .count();
                    let mask = letters_of(nth, c.len_utf8());
                    letters.push((c, mask.clone()));
                    mask
                }
            };
            out.push_str(&mask);
            rest = &rest[c.len_utf8()..];
        }
    }
    (!letters.is_empty()).then_some(out)
}

/// `nth` written with `len` letters, from `zz` down, so that a name in the text rarely meets it.
fn letters_of(mut nth: usize, len: usize) -> String {
    let mut out = vec![b'z'; len];
    for b in out.iter_mut().rev() {
        *b = b'z' - (nth % 26) as u8;
        nth /= 26;
    }
    String::from_utf8(out).expect("ASCII letters")
}

fn string_length(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == quote {
            return i + 1;
        }
    }
    text.len()
}

fn annotation_length(text: &str) -> usize {
    let close = match text.as_bytes().get(2) {
        Some(b'{') => '}',
        Some(b'(') => ')',
        Some(b'[') => ']',
        Some(b'|') => '|',
        Some(b'<') => '>',
        _ => return 0,
    };
    text[3..].find(close).map_or(text.len(), |i| 3 + i + 1)
}

/// "type parameter list cannot be empty", which the gem says at the list, where the older
/// parser goes on and stops at what follows.
fn empty_type_params(text: &str, error: &ParseError) -> Option<ParseError> {
    let at = error.token.start;
    let open = match error.token_type.as_str() {
        "pAREF_OPR" if after_declared_name(text, at) => at,
        "pRBRACKET" if error.message == "expected a token `tUIDENT`" => {
            let open = text[..at].trim_end().len().checked_sub(1)?;
            text[open..].starts_with('[').then_some(open)?
        }
        _ => return None,
    };
    let mut e = expected(text, open, "type parameter list cannot be empty");
    e.token.file = error.token.file;
    Some(e)
}

/// `...` in a parameter list, which the gem reads in the methods of inline RBS alone and names
/// in its error elsewhere.
fn forwarding_param(text: &str, error: &ParseError) -> Option<ParseError> {
    if error.token_type != "pDOT3" || error.message != "unexpected token for simple type" {
        return None;
    }
    let mut depth = 0;
    let open = text[..error.token.start]
        .char_indices()
        .rev()
        .find(|(_, c)| {
            match c {
                ')' | ']' | '}' => depth += 1,
                '(' | '[' | '{' if depth > 0 => depth -= 1,
                '(' | '[' | '{' => return true,
                _ => {}
            }
            false
        });
    let (open, _) = open.filter(|(_, c)| *c == '(')?;
    let message = match previous_character(text, open)? {
        '{' | '^' => "forwarding parameter is not allowed in this context",
        ':' | ']' | '|' => "forwarding parameter syntax is not enabled",
        _ => return None,
    };
    let message = message.to_string();
    Some(ParseError {
        message,
        ..error.clone()
    })
}

/// Whether the text in front of `at` ends with a declaration's keyword and its name.
fn after_declared_name(text: &str, at: usize) -> bool {
    let head = text[..at].trim_end();
    let name = |c: char| c.is_alphanumeric() || c == '_' || c == ':';
    let keyword = head.trim_end_matches(name);
    if keyword.len() == head.len() {
        return false;
    }
    let keyword = keyword.trim_end();
    let word = keyword
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
        .next();
    matches!(word, Some("class" | "module" | "interface" | "type"))
}

/// The value of the string literal `quoted`, as `rbs_unquote_string` reads it. The older one
/// takes 8 and 9 for octal digits and writes a NUL for an escape Ruby does not know.
pub fn unquote(quoted: &str) -> String {
    let (double, inner) = match quoted.chars().next() {
        Some(q @ ('"' | '\'' | '`')) if quoted.len() >= 2 => {
            (q == '"', &quoted[1..quoted.len() - 1])
        }
        _ => (false, quoted),
    };
    let b = inner.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    let octal = |c: Option<&u8>| c.is_some_and(|c| (b'0'..=b'7').contains(c));
    let number = |digits: &[u8], radix: u32| {
        let digits = std::str::from_utf8(digits).unwrap_or_default();
        u32::from_str_radix(digits, radix).unwrap_or_default()
    };
    while i < b.len() {
        let Some(&next) = b.get(i + 1).filter(|_| b[i] == b'\\') else {
            out.push(b[i]);
            i += 1;
            continue;
        };
        if !double {
            if matches!(next, b'\'' | b'\\') {
                out.push(next);
                i += 2;
            } else {
                out.push(b'\\');
                i += 1;
            }
            continue;
        }
        if octal(Some(&next)) {
            let mut len = 1;
            while len < 3 && octal(b.get(i + 1 + len)) {
                len += 1;
            }
            out.push(number(&b[i + 1..i + 1 + len], 8) as u8);
            i += 1 + len;
        } else if next == b'x' && i + 2 < b.len() {
            let len = 1 + b.get(i + 3).is_some_and(u8::is_ascii_hexdigit) as usize;
            out.push(number(&b[i + 2..i + 2 + len], 16) as u8);
            i += 2 + len;
        } else if next == b'u' && i + 5 < b.len() {
            // Half of a surrogate pair is no character, and Rust's strings hold characters.
            let c = char::from_u32(number(&b[i + 2..i + 6], 16)).unwrap_or('\u{FFFD}');
            out.extend(c.encode_utf8(&mut [0; 4]).bytes());
            i += 6;
        } else {
            let value = match next {
                b'a' => Some(7),
                b'b' => Some(8),
                b'e' => Some(27),
                b'f' => Some(12),
                b'n' => Some(b'\n'),
                b'r' => Some(b'\r'),
                b's' => Some(b' '),
                b't' => Some(b'\t'),
                b'v' => Some(11),
                b'"' | b'\'' | b'\\' => Some(next),
                _ => None,
            };
            out.extend(value);
            i += 1 + value.is_some() as usize;
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_outside_ascii_keeps_its_offsets() {
        let text = "# あ\nclass A\n  def い: (Integer う) -> 'え'\nend\n";
        let masked = mask_names(text).unwrap();
        assert_eq!(masked.len(), text.len());
        assert_eq!(
            masked,
            "# あ\nclass A\n  def zzz: (Integer zzy) -> 'え'\nend\n"
        );
        assert_eq!(mask_names("# あ\nclass A\nend\n"), None);
    }

    #[test]
    fn a_comment_does_not_hide_the_separator() {
        let text = "module A : B, # c, d\n  # e\n  singleton(C)";
        let at = text.find("singleton").unwrap();
        assert_eq!(previous_character(text, at), Some(','));
        assert_eq!(previous_character("  include singleton", 10), Some('e'));
    }
}
