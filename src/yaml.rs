//! The block YAML that Psych writes for the files scarp reads beside a project: an rbs
//! collection lockfile, a gem's `.rbs_meta.yaml`, and a library's `manifest.yaml`.
//!
//! Psych is not available here, and a YAML dependency is not wanted for files of one regular
//! shape, so this reads block mappings and sequences of scalars, and the expectations file
//! `--save-expectations` merges into, whose messages Psych writes as literal block scalars or
//! as quoted or plain scalars folded over lines. A scalar stays a string, as every field
//! these files hold is read as one. Anything else (anchors, flow collections with items,
//! folded block scalars) is an error, so a file is never read differently from Psych without
//! a word.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Yaml {
    Null,
    Str(String),
    Seq(Vec<Yaml>),
    /// In the file's order; `get` finds a key.
    Map(Vec<(String, Yaml)>),
}

impl Yaml {
    pub fn get(&self, key: &str) -> Option<&Yaml> {
        match self {
            Yaml::Map(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Yaml::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_seq(&self) -> &[Yaml] {
        match self {
            Yaml::Seq(items) => items,
            _ => &[],
        }
    }

    /// Ruby's `Hash#==`: mappings compare without regard to key order.
    pub fn same(&self, other: &Yaml) -> bool {
        match (self, other) {
            (Yaml::Map(a), Yaml::Map(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, v)| other.get(k).is_some_and(|w| v.same(w)))
                    && b.iter().all(|(k, _)| self.get(k).is_some())
            }
            (Yaml::Seq(a), Yaml::Seq(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same(y))
            }
            _ => self == other,
        }
    }
}

#[derive(Debug)]
pub struct YamlError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for YamlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

struct Line<'a> {
    /// The line's index in `Doc::raw`.
    number: usize,
    indent: usize,
    text: &'a str,
}

/// The document's lines: `lines` are the ones that hold structure, without blank and comment
/// lines; `raw` is every line, which a scalar spanning lines reads.
struct Doc<'a> {
    lines: Vec<Line<'a>>,
    raw: Vec<&'a str>,
}

impl Doc<'_> {
    fn error(&self, number: usize, message: &str) -> YamlError {
        YamlError {
            line: number + 1,
            message: message.into(),
        }
    }

    /// Moves `at` past the structure lines a scalar ending at raw line `last` took.
    fn skip_through(&self, at: &mut usize, last: usize) {
        while *at < self.lines.len() && self.lines[*at].number <= last {
            *at += 1;
        }
    }
}

/// Reads one document.
pub fn parse(src: &str) -> Result<Yaml, YamlError> {
    let raw: Vec<&str> = src.lines().collect();
    let mut lines = Vec::new();
    for (i, raw_line) in raw.iter().enumerate() {
        let body = raw_line.trim_end();
        let trimmed = body.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if lines.is_empty() {
            if trimmed == "---" {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("--- ") {
                let doc = Doc { lines, raw };
                return Ok(doc.scalar(rest, i, 0)?.0);
            }
        }
        lines.push(Line {
            number: i,
            indent: body.len() - trimmed.len(),
            text: trimmed,
        });
    }
    let doc = Doc { lines, raw };
    if doc.lines.is_empty() {
        return Ok(Yaml::Null);
    }
    let mut at = 0;
    let indent = doc.lines[0].indent;
    let value = doc.block(&mut at, indent)?;
    if at < doc.lines.len() {
        return Err(doc.error(doc.lines[at].number, "unexpected indentation"));
    }
    Ok(value)
}

impl Doc<'_> {
    /// A block at `indent`: a sequence when its first line starts with `- `, else a mapping.
    fn block(&self, at: &mut usize, indent: usize) -> Result<Yaml, YamlError> {
        let lines = &self.lines;
        if lines[*at].text == "-" || lines[*at].text.starts_with("- ") {
            let mut items = Vec::new();
            while *at < lines.len() && lines[*at].indent == indent {
                let line = &lines[*at];
                let rest = if line.text == "-" {
                    ""
                } else if let Some(rest) = line.text.strip_prefix("- ") {
                    rest.trim_start()
                } else {
                    break;
                };
                if rest.is_empty() {
                    *at += 1;
                    items.push(self.nested_or_null(at, indent)?);
                } else if key_of(rest).is_some() {
                    // `- key: value` opens a mapping whose keys sit two columns in.
                    let inner = indent + (line.text.len() - rest.len());
                    let mut pairs = Vec::new();
                    self.pair(at, rest, line.number, inner, &mut pairs)?;
                    self.mapping_rest(at, inner, &mut pairs)?;
                    items.push(Yaml::Map(pairs));
                } else {
                    let (value, last) = self.scalar(rest, line.number, indent)?;
                    items.push(value);
                    self.skip_through(at, last);
                }
            }
            Ok(Yaml::Seq(items))
        } else {
            let mut pairs = Vec::new();
            self.mapping_rest(at, indent, &mut pairs)?;
            Ok(Yaml::Map(pairs))
        }
    }

    fn mapping_rest(
        &self,
        at: &mut usize,
        indent: usize,
        pairs: &mut Vec<(String, Yaml)>,
    ) -> Result<(), YamlError> {
        while *at < self.lines.len() && self.lines[*at].indent == indent {
            let line = &self.lines[*at];
            if line.text.starts_with("- ") || line.text == "-" {
                break;
            }
            self.pair(at, line.text, line.number, indent, pairs)?;
        }
        Ok(())
    }

    /// One `key: value` at `text`, whose block (if the value is on the next lines) is deeper
    /// than `indent`.
    fn pair(
        &self,
        at: &mut usize,
        text: &str,
        number: usize,
        indent: usize,
        pairs: &mut Vec<(String, Yaml)>,
    ) -> Result<(), YamlError> {
        let Some((key, rest)) = key_of(text) else {
            return Err(self.error(number, "expected `key: value`"));
        };
        *at += 1;
        let value = if rest.is_empty() {
            self.nested_or_null(at, indent)?
        } else {
            let (value, last) = self.scalar(rest, number, indent)?;
            self.skip_through(at, last);
            value
        };
        pairs.push((key, value));
        Ok(())
    }

    /// The block under a key with no value: deeper lines, or a sequence at the same
    /// indentation (Psych writes a mapping's sequence value at the key's own column).
    fn nested_or_null(&self, at: &mut usize, indent: usize) -> Result<Yaml, YamlError> {
        match self.lines.get(*at) {
            Some(next) if next.indent > indent => {
                let inner = next.indent;
                self.block(at, inner)
            }
            Some(next)
                if next.indent == indent && (next.text.starts_with("- ") || next.text == "-") =>
            {
                self.block(at, indent)
            }
            _ => Ok(Yaml::Null),
        }
    }

    /// The scalar that starts with `text` on raw line `number`, in a collection at `indent`,
    /// and the raw line it ends on: a block scalar, or a quoted or plain one, which may go on
    /// over more deeply indented lines (Psych folds a long one so).
    fn scalar(&self, text: &str, number: usize, indent: usize) -> Result<(Yaml, usize), YamlError> {
        if let Some(header) = text.strip_prefix('|') {
            return self.literal(header, number, indent);
        }
        if let Some(q) = text.chars().next().filter(|c| *c == '\'' || *c == '"') {
            // The quoted text, over as many lines as it takes to close it.
            let mut body = text[1..].to_string();
            let mut last = number;
            loop {
                if let Some(value) = quoted(&body, q).map_err(|m| self.error(number, m))? {
                    return Ok((Yaml::Str(value), last));
                }
                last += 1;
                let Some(next) = self.raw.get(last) else {
                    return Err(self.error(number, "unterminated quoted scalar"));
                };
                body.push('\n');
                body.push_str(next);
            }
        }
        let mut last = number;
        let mut parts = vec![text.trim_end()];
        while let Some(next) = self.raw.get(last + 1) {
            let body = next.trim_end();
            let trimmed = body.trim_start();
            let deeper = body.len() - trimmed.len() > indent;
            if !(trimmed.is_empty() || deeper) || trimmed.starts_with('#') {
                break;
            }
            parts.push(trimmed);
            last += 1;
        }
        // Blank lines at the end belong to no scalar.
        while parts.len() > 1 && parts.last() == Some(&"") {
            parts.pop();
            last -= 1;
        }
        let joined = fold(&parts);
        Ok((plain(&joined).map_err(|m| self.error(number, m))?, last))
    }

    /// A literal block scalar (`|`, `|-`, `|+`, with an optional indentation indicator) under
    /// a collection at `indent`. Psych writes a message with newlines so.
    fn literal(
        &self,
        header: &str,
        number: usize,
        indent: usize,
    ) -> Result<(Yaml, usize), YamlError> {
        let mut chomp = ' ';
        let mut explicit = None;
        for c in header.trim().chars() {
            match c {
                '-' | '+' => chomp = c,
                '1'..='9' => explicit = c.to_digit(10).map(|d| indent + d as usize),
                _ => return Err(self.error(number, "scarp does not read this YAML syntax")),
            }
        }
        let mut content: Vec<&str> = Vec::new();
        let mut last = number;
        let mut width = explicit;
        while let Some(line) = self.raw.get(last + 1) {
            let trimmed = line.trim_start_matches(' ');
            let spaces = line.len() - trimmed.len();
            if trimmed.is_empty() {
                content.push("");
                last += 1;
                continue;
            }
            let w = *width.get_or_insert(spaces);
            if spaces < w || w <= indent {
                break;
            }
            content.push(&line[w..]);
            last += 1;
        }
        let mut trailing = 0;
        while content.last() == Some(&"") {
            content.pop();
            trailing += 1;
        }
        last -= if chomp == '+' { 0 } else { trailing };
        let mut value = content.join("\n");
        match chomp {
            '-' => {}
            '+' => value.push_str(&"\n".repeat(trailing + usize::from(!content.is_empty()))),
            _ if !content.is_empty() => value.push('\n'),
            _ => {}
        }
        Ok((Yaml::Str(value), last))
    }
}

/// YAML's line folding of a flow scalar's lines, each trimmed: one line break becomes a
/// space, and each blank line after it a newline.
fn fold(parts: &[&str]) -> String {
    let mut out = String::from(parts[0]);
    let mut blanks = 0;
    for p in &parts[1..] {
        if p.is_empty() {
            blanks += 1;
            continue;
        }
        if blanks == 0 {
            out.push(' ');
        } else {
            out.push_str(&"\n".repeat(blanks));
        }
        blanks = 0;
        out.push_str(p);
    }
    out
}

/// The value of a quoted scalar whose text after the opening quote `q` is `body` (lines
/// joined with `\n`), or `None` when `body` does not close it yet.
fn quoted(body: &str, q: char) -> Result<Option<String>, &'static str> {
    // Each raw line's text, to be folded once the scalar is known to close.
    let mut lines: Vec<String> = vec![String::new()];
    // Whether the previous line ended in an escaped line break, which joins without a space.
    let mut joins: Vec<bool> = vec![];
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        let cur = lines.last_mut().expect("one line at least");
        match c {
            '\n' => {
                joins.push(false);
                lines.push(String::new());
            }
            c if c == q => {
                if q == '\'' && chars.peek() == Some(&'\'') {
                    chars.next();
                    cur.push('\'');
                    continue;
                }
                let mut out = String::new();
                let mut blanks = 0;
                for (i, line) in lines.iter().enumerate() {
                    let first = i == 0;
                    let last = i + 1 == lines.len();
                    let mut text = line.as_str();
                    if !first {
                        text = text.trim_start_matches([' ', '\t']);
                    }
                    if !last {
                        text = text.trim_end_matches([' ', '\t']);
                    }
                    if first {
                        out.push_str(text);
                        continue;
                    }
                    if text.is_empty() && !last {
                        blanks += 1;
                        continue;
                    }
                    if joins[i - 1 - blanks] {
                        // An escaped line break joins the lines as they are.
                    } else if blanks == 0 {
                        out.push(' ');
                    } else {
                        out.push_str(&"\n".repeat(blanks));
                    }
                    blanks = 0;
                    out.push_str(text);
                }
                return Ok(Some(out));
            }
            '\\' if q == '"' => {
                let escaped = match chars.next() {
                    Some('\n') => {
                        joins.push(true);
                        lines.push(String::new());
                        continue;
                    }
                    Some('n') => '\n',
                    Some('t') | Some('\t') => '\t',
                    Some('r') => '\r',
                    Some('e') => '\u{1b}',
                    Some('0') => '\0',
                    Some('a') => '\u{7}',
                    Some('b') => '\u{8}',
                    Some('v') => '\u{b}',
                    Some('f') => '\u{c}',
                    Some(' ') => ' ',
                    Some('"') => '"',
                    Some('/') => '/',
                    Some('\\') => '\\',
                    Some('N') => '\u{85}',
                    Some('_') => '\u{a0}',
                    Some('L') => '\u{2028}',
                    Some('P') => '\u{2029}',
                    Some(k @ ('x' | 'u' | 'U')) => {
                        let n = match k {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        let hex: String = (0..n).filter_map(|_| chars.next()).collect();
                        u32::from_str_radix(&hex, 16)
                            .ok()
                            .and_then(char::from_u32)
                            .ok_or("bad escape in a quoted scalar")?
                    }
                    _ => return Err("unsupported escape in a quoted scalar"),
                };
                cur.push(escaped);
            }
            c => cur.push(c),
        }
    }
    Ok(None)
}

/// `key: rest` with a plain or quoted key; `rest` is empty when the value is a block.
fn key_of(text: &str) -> Option<(String, &str)> {
    if let Some(q) = text.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let end = text[1..].find(q)? + 1;
        let key = text[1..end].to_string();
        let rest = text[end + 1..].strip_prefix(':')?;
        if !(rest.is_empty() || rest.starts_with(' ')) {
            return None;
        }
        return Some((key, rest.trim()));
    }
    let colon = text
        .find(": ")
        .or_else(|| text.ends_with(':').then(|| text.len() - 1))?;
    let key = &text[..colon];
    if key.contains('#') {
        return None;
    }
    Some((key.to_string(), text[colon + 1..].trim()))
}

fn plain(text: &str) -> Result<Yaml, &'static str> {
    let plain = match text.find(" #") {
        Some(i) => text[..i].trim_end(),
        None => text,
    };
    match plain {
        "~" | "null" | "" => Ok(Yaml::Null),
        "[]" => Ok(Yaml::Seq(vec![])),
        "{}" => Ok(Yaml::Map(vec![])),
        _ if plain.starts_with(['[', '{', '&', '*', '|', '>', '!']) => {
            Err("scarp does not read this YAML syntax")
        }
        _ => Ok(Yaml::Str(plain.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_collection_lockfile() {
        let src = "---\npath: \".gem_rbs_collection\"\ngems:\n- name: csv\n  version: '0'\n  source:\n    type: stdlib\n- name: prism\n  version: 1.9.0\n  source:\n    type: rubygems\ngemfile_lock_path: Gemfile.lock\n";
        let y = parse(src).unwrap();
        assert_eq!(
            y.get("path").and_then(Yaml::as_str),
            Some(".gem_rbs_collection")
        );
        let gems = y.get("gems").unwrap().as_seq();
        assert_eq!(gems.len(), 2);
        assert_eq!(gems[1].get("version").and_then(Yaml::as_str), Some("1.9.0"));
        assert_eq!(
            gems[0]
                .get("source")
                .and_then(|s| s.get("type"))
                .and_then(Yaml::as_str),
            Some("stdlib")
        );
        assert_eq!(
            y.get("gemfile_lock_path").and_then(Yaml::as_str),
            Some("Gemfile.lock")
        );
    }

    #[test]
    fn reads_a_manifest_with_an_indented_sequence() {
        let y = parse("dependencies:\n  - name: json\n  - name: 'tsort'\n").unwrap();
        let deps: Vec<&str> = y
            .get("dependencies")
            .unwrap()
            .as_seq()
            .iter()
            .filter_map(|d| d.get("name").and_then(Yaml::as_str))
            .collect();
        assert_eq!(deps, vec!["json", "tsort"]);
    }

    #[test]
    fn compares_mappings_without_key_order() {
        let a = parse("a: 1\nb: 2\n").unwrap();
        let b = parse("b: 2\na: 1\n").unwrap();
        assert!(a.same(&b));
        assert!(!a.same(&parse("a: 1\n").unwrap()));
    }
}
