//! The block YAML that Psych writes for the files scarp reads beside a project: an rbs
//! collection lockfile, a gem's `.rbs_meta.yaml`, and a library's `manifest.yaml`.
//!
//! Psych is not available here, and a YAML dependency is not wanted for files of one regular
//! shape, so this reads block mappings and sequences of scalars. A scalar stays a string, as
//! every field these files hold is read as one. Anything else (anchors, flow collections
//! with items, block scalars) is an error, so a file is never read differently from Psych
//! without a word.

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
    number: usize,
    indent: usize,
    text: &'a str,
}

/// Reads one document.
pub fn parse(src: &str) -> Result<Yaml, YamlError> {
    let mut lines = Vec::new();
    for (i, raw) in src.lines().enumerate() {
        let body = raw.trim_end();
        let trimmed = body.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if i == 0 || lines.is_empty() {
            if trimmed == "---" {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("--- ") {
                return scalar(rest, i + 1);
            }
        }
        lines.push(Line {
            number: i + 1,
            indent: body.len() - trimmed.len(),
            text: trimmed,
        });
    }
    if lines.is_empty() {
        return Ok(Yaml::Null);
    }
    let mut at = 0;
    let indent = lines[0].indent;
    let value = block(&lines, &mut at, indent)?;
    if at < lines.len() {
        return Err(YamlError {
            line: lines[at].number,
            message: "unexpected indentation".into(),
        });
    }
    Ok(value)
}

/// A block at `indent`: a sequence when its first line starts with `- `, else a mapping.
fn block(lines: &[Line<'_>], at: &mut usize, indent: usize) -> Result<Yaml, YamlError> {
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
                items.push(nested(lines, at, indent)?);
            } else if key_of(rest).is_some() {
                // `- key: value` opens a mapping whose keys sit two columns in.
                let inner = indent + (line.text.len() - rest.len());
                let mut pairs = Vec::new();
                pair(lines, at, rest, line.number, inner, &mut pairs)?;
                mapping_rest(lines, at, inner, &mut pairs)?;
                items.push(Yaml::Map(pairs));
            } else {
                items.push(scalar(rest, line.number)?);
                *at += 1;
            }
        }
        Ok(Yaml::Seq(items))
    } else {
        let mut pairs = Vec::new();
        mapping_rest(lines, at, indent, &mut pairs)?;
        Ok(Yaml::Map(pairs))
    }
}

fn mapping_rest(
    lines: &[Line<'_>],
    at: &mut usize,
    indent: usize,
    pairs: &mut Vec<(String, Yaml)>,
) -> Result<(), YamlError> {
    while *at < lines.len() && lines[*at].indent == indent {
        let line = &lines[*at];
        if line.text.starts_with("- ") || line.text == "-" {
            break;
        }
        pair(lines, at, line.text, line.number, indent, pairs)?;
    }
    Ok(())
}

/// One `key: value` at `text`, whose block (if the value is on the next lines) is deeper than
/// `indent`.
fn pair(
    lines: &[Line<'_>],
    at: &mut usize,
    text: &str,
    number: usize,
    indent: usize,
    pairs: &mut Vec<(String, Yaml)>,
) -> Result<(), YamlError> {
    let Some((key, rest)) = key_of(text) else {
        return Err(YamlError {
            line: number,
            message: "expected `key: value`".into(),
        });
    };
    *at += 1;
    let value = if rest.is_empty() {
        nested_or_null(lines, at, indent)?
    } else {
        scalar(rest, number)?
    };
    pairs.push((key, value));
    Ok(())
}

fn nested(lines: &[Line<'_>], at: &mut usize, indent: usize) -> Result<Yaml, YamlError> {
    nested_or_null(lines, at, indent)
}

/// The block under a key with no value: deeper lines, or a sequence at the same indentation
/// (Psych writes a mapping's sequence value at the key's own column).
fn nested_or_null(lines: &[Line<'_>], at: &mut usize, indent: usize) -> Result<Yaml, YamlError> {
    match lines.get(*at) {
        Some(next) if next.indent > indent => {
            let inner = next.indent;
            block(lines, at, inner)
        }
        Some(next)
            if next.indent == indent && (next.text.starts_with("- ") || next.text == "-") =>
        {
            block(lines, at, indent)
        }
        _ => Ok(Yaml::Null),
    }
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

fn scalar(text: &str, line: usize) -> Result<Yaml, YamlError> {
    let err = |message: &str| YamlError {
        line,
        message: message.into(),
    };
    if let Some(body) = text.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = body.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    out.push('\'');
                } else {
                    return Ok(Yaml::Str(out));
                }
            } else {
                out.push(c);
            }
        }
        return Err(err("unterminated quoted scalar"));
    }
    if let Some(body) = text.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = body.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Ok(Yaml::Str(out)),
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    _ => return Err(err("unsupported escape in a quoted scalar")),
                },
                c => out.push(c),
            }
        }
        return Err(err("unterminated quoted scalar"));
    }
    let plain = match text.find(" #") {
        Some(i) => text[..i].trim_end(),
        None => text,
    };
    match plain {
        "~" | "null" | "" => Ok(Yaml::Null),
        "[]" => Ok(Yaml::Seq(vec![])),
        "{}" => Ok(Yaml::Map(vec![])),
        _ if plain.starts_with(['[', '{', '&', '*', '|', '>', '!']) => {
            Err(err("scarp does not read this YAML syntax"))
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
