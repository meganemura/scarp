//! The YAML `steep check --save-expectations` writes: every file with diagnostics, sorted by
//! path, each file's diagnostics in Steep's sort order, emitted the way Psych emits them.
//!
//! Psych is not available here, so the emitter covers the scalars a diagnostic holds: integers,
//! the severity names, and messages, which Psych writes plain, quoted, or as a `|-` block.
//!
//! `merge` is `Drivers::Check#save_expectations` over a file that exists: the files the run
//! checked replace their entries, and the entries of every other file stay.

use std::cmp::Ordering;

use crate::diagnostic::{Diagnostic, Level, Position};
use crate::yaml::Yaml;

/// Steep's `Expectations::Diagnostic#sort_key`: start, end, code, severity, message.
pub fn sort(diagnostics: &mut [Diagnostic]) {
    diagnostics.sort_by(|a, b| {
        (
            a.start,
            a.end,
            &a.code,
            a.severity.expectation_name().to_lowercase(),
            &a.message,
        )
            .cmp(&(
                b.start,
                b.end,
                &b.code,
                b.severity.expectation_name().to_lowercase(),
                &b.message,
            ))
    });
}

/// The YAML document for `files`, each a path and its diagnostics; files without diagnostics
/// are left out, as Steep leaves them out.
pub fn to_yaml(files: &[(String, Vec<Diagnostic>)]) -> String {
    let files: Vec<(String, Vec<Diagnostic>)> = files
        .iter()
        .filter(|(_, ds)| !ds.is_empty())
        .cloned()
        .collect();
    entries_to_yaml(files)
}

/// `Expectations#to_yaml`: every entry, sorted by path as `Pathname`s sort, an empty one
/// included (an entry kept from an existing file may have no diagnostics).
fn entries_to_yaml(mut files: Vec<(String, Vec<Diagnostic>)>) -> String {
    files.sort_by(|a, b| pathname_cmp(&a.0, &b.0));
    if files.is_empty() {
        return "--- []\n".to_string();
    }
    let mut out = String::from("---\n");
    for (path, mut ds) in files {
        sort(&mut ds);
        if ds.is_empty() {
            out.push_str(&format!(
                "- file: {}\n  diagnostics: []\n",
                scalar(&path, 2)
            ));
            continue;
        }
        out.push_str(&format!("- file: {}\n  diagnostics:\n", scalar(&path, 2)));
        for d in ds {
            out.push_str("  - range:\n      start:\n");
            out.push_str(&format!(
                "        line: {}\n        character: {}\n",
                d.start.line + 1,
                d.start.character
            ));
            out.push_str("      end:\n");
            out.push_str(&format!(
                "        line: {}\n        character: {}\n",
                d.end.line + 1,
                d.end.character
            ));
            out.push_str(&format!(
                "    severity: {}\n",
                d.severity.expectation_name()
            ));
            out.push_str(&format!("    message: {}\n", scalar(&d.message, 4)));
            out.push_str(&format!("    code: {}\n", scalar(&d.code, 4)));
        }
    }
    out
}

/// `save_expectations` over the YAML of an existing file, `existing`: each checked file with
/// diagnostics replaces its entry, each checked file without loses its entry, and the
/// entries of the files not checked stay as they were read.
pub fn merge(existing: &str, checked: &[(String, Vec<Diagnostic>)]) -> Result<String, String> {
    let mut entries = read(existing)?;
    let mut checked: Vec<&(String, Vec<Diagnostic>)> = checked.iter().collect();
    checked.sort_by(|a, b| pathname_cmp(&a.0, &b.0));
    for (path, ds) in checked {
        let at = entries.iter().position(|(p, _)| p == path);
        match (at, ds.is_empty()) {
            (Some(i), true) => {
                entries.remove(i);
            }
            (Some(i), false) => entries[i].1 = ds.clone(),
            (None, true) => {}
            (None, false) => entries.push((path.clone(), ds.clone())),
        }
    }
    Ok(entries_to_yaml(entries))
}

/// `Expectations.load`: the entries of an expectations file, each diagnostic as
/// `Expectations::Diagnostic.from_hash` reads it (no severity is an error).
pub fn read(text: &str) -> Result<Vec<(String, Vec<Diagnostic>)>, String> {
    let yaml = crate::yaml::parse(text).map_err(|e| e.to_string())?;
    let Yaml::Seq(entries) = yaml else {
        return Err("an expectations file is a sequence of files".to_string());
    };
    let string = |y: Option<&Yaml>| y.and_then(Yaml::as_str).unwrap_or("").to_string();
    let number = |y: Option<&Yaml>, what: &str| {
        y.and_then(Yaml::as_str)
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or_else(|| format!("an expectation has no {what}"))
    };
    let position = |range: Option<&Yaml>, end: &str| -> Result<Position, String> {
        let at = range.and_then(|r| r.get(end));
        Ok(Position {
            line: number(at.and_then(|p| p.get("line")), "line")?.saturating_sub(1),
            character: number(at.and_then(|p| p.get("character")), "character")?,
        })
    };
    let mut out: Vec<(String, Vec<Diagnostic>)> = Vec::new();
    for entry in entries {
        let file = string(entry.get("file"));
        let mut ds = Vec::new();
        for d in entry.get("diagnostics").map(Yaml::as_seq).unwrap_or(&[]) {
            let range = d.get("range");
            let severity = match d.get("severity").and_then(Yaml::as_str).unwrap_or("ERROR") {
                "WARNING" => Level::Warning,
                "INFORMATION" => Level::Information,
                "HINT" => Level::Hint,
                _ => Level::Error,
            };
            ds.push(Diagnostic {
                start: position(range, "start")?,
                end: position(range, "end")?,
                severity,
                message: string(d.get("message")),
                code: string(d.get("code")),
                facts: None,
            });
        }
        // A later entry of the same file replaces an earlier one, as in Steep's hash.
        match out.iter().position(|(p, _)| *p == file) {
            Some(i) => out[i].1 = ds,
            None => out.push((file, ds)),
        }
    }
    Ok(out)
}

/// How a diagnostic stands against the expectations of its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Expected,
    Missing,
    Unexpected,
}

/// `TestResult#each_diagnostics`: the diagnostics of either list, once each, in sort order.
pub fn compare(expected: &[Diagnostic], actual: &[Diagnostic]) -> Vec<(Standing, Diagnostic)> {
    // An expectation has no `facts`, which only the JSON document reads.
    let plain = |ds: &[Diagnostic]| -> Vec<Diagnostic> {
        ds.iter()
            .map(|d| Diagnostic {
                facts: None,
                ..d.clone()
            })
            .collect()
    };
    let (expected, actual) = (plain(expected), plain(actual));
    let mut all = expected.clone();
    all.extend(actual.iter().cloned());
    sort(&mut all);
    all.dedup();
    all.into_iter()
        .map(|d| {
            let standing = match (expected.contains(&d), actual.contains(&d)) {
                (true, true) => Standing::Expected,
                (true, false) => Standing::Missing,
                _ => Standing::Unexpected,
            };
            (standing, d)
        })
        .collect()
}

/// `Pathname#<=>`: the paths' bytes compared with `/` below every other byte.
pub fn pathname_cmp(a: &str, b: &str) -> Ordering {
    let key = |s: &str| -> Vec<u8> { s.bytes().map(|c| if c == b'/' { 0 } else { c }).collect() };
    key(a).cmp(&key(b))
}

fn looks_like_other_type(s: &str) -> bool {
    const WORDS: [&str; 22] = [
        "y", "Y", "yes", "Yes", "YES", "n", "N", "no", "No", "NO", "true", "True", "TRUE", "false",
        "False", "FALSE", "on", "On", "ON", "off", "Off", "OFF",
    ];
    WORDS.contains(&s)
        || matches!(s, "null" | "Null" | "NULL" | "~")
        || s.parse::<f64>().is_ok()
        || s.chars()
            .all(|c| c.is_ascii_digit() || c == '_' || c == ':' || c == '.' || c == '-' || c == '+')
}

/// One scalar at `indent` spaces, as Psych writes it.
fn scalar(s: &str, indent: usize) -> String {
    let printable = s.chars().all(|c| c == '\n' || c == '\t' || !c.is_control());
    if !printable {
        return double_quoted(s);
    }
    // Psych asks for a literal block when a newline is followed by more text (`/\n(?!\Z)/`);
    // libyaml writes one unless a space or tab ends a line or the text, and falls back to
    // double quotes then.
    let body = s.strip_suffix('\n').unwrap_or(s);
    if body.contains('\n') {
        let space_break = s
            .split('\n')
            .rev()
            .skip(1)
            .any(|l| l.ends_with(' ') || l.ends_with('\t'));
        if space_break || s.ends_with(' ') || s.ends_with('\t') {
            return double_quoted(s);
        }
        // The header: an indentation indicator when the text starts with a space or a
        // newline, then the chomping of its final newlines.
        let mut out = String::from("|");
        if s.starts_with([' ', '\n']) {
            out.push('2');
        }
        let content = s.trim_end_matches('\n');
        let breaks = s.len() - content.len();
        match breaks {
            0 => out.push('-'),
            1 => {}
            _ => out.push('+'),
        }
        // Psych indents a block's lines two spaces past the key that holds it.
        let pad = " ".repeat(indent + 2);
        for line in content.split('\n') {
            out.push('\n');
            if !line.is_empty() {
                out.push_str(&pad);
                out.push_str(line);
            }
        }
        out.push_str(&"\n".repeat(breaks.saturating_sub(1)));
        return out;
    }
    if s.contains('\n') {
        return double_quoted(s);
    }
    let first = s.chars().next();
    let needs_quote = s.is_empty()
        || first.is_some_and(|c| "-?:,[]{}#&*!|>'\"%@` ".contains(c))
        || s.ends_with(' ')
        || s.contains(": ")
        || s.contains(" #")
        || s.ends_with(':')
        || looks_like_other_type(s);
    if needs_quote {
        format!("'{}'", s.replace('\'', "''"))
    } else {
        s.to_string()
    }
}

fn double_quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{1b}' => out.push_str("\\e"),
            c if c.is_control() => out.push_str(&format!("\\x{:02X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostic(message: &str) -> Diagnostic {
        Diagnostic {
            start: Position {
                line: 0,
                character: 1,
            },
            end: Position {
                line: 2,
                character: 0,
            },
            severity: Level::Hint,
            message: message.to_string(),
            code: "Ruby::UnexpectedError".to_string(),
            facts: None,
        }
    }

    /// Every message the emitter writes reads back as itself, so merging keeps the entries
    /// of files a run did not check as they were.
    #[test]
    fn messages_read_back_as_written() {
        let messages = [
            "plain",
            "a: b",
            "'quoted' \"twice\"",
            "two\nlines",
            "ends with a newline\nafter two lines\n",
            "kept\nnewlines\n\n\n",
            " leading space\nand more",
            "\nleading newline",
            "trailing space \nbefore a newline",
            "a\ttab and a \u{1b} escape",
            "blank\n\nline inside",
            "",
            "- dash",
            "123",
        ];
        let files: Vec<(String, Vec<Diagnostic>)> = messages
            .iter()
            .enumerate()
            .map(|(i, m)| (format!("lib/f{i:02}.rb"), vec![diagnostic(m)]))
            .collect();
        let read_back = read(&to_yaml(&files)).unwrap();
        assert_eq!(read_back.len(), messages.len());
        for ((path, ds), m) in read_back.iter().zip(messages) {
            assert_eq!(ds.len(), 1, "{path}");
            assert_eq!(ds[0].message, m, "{path}");
            assert_eq!(ds[0].severity, Level::Hint);
            assert_eq!(
                (ds[0].start, ds[0].end),
                (diagnostic(m).start, diagnostic(m).end)
            );
        }
    }

    #[test]
    fn paths_sort_as_pathnames() {
        let mut paths = vec!["lib-x/b.rb", "lib/a.rb", "lib.rb", "lib/a/b.rb"];
        paths.sort_by(|a, b| pathname_cmp(a, b));
        assert_eq!(paths, ["lib/a/b.rb", "lib/a.rb", "lib-x/b.rb", "lib.rb"]);
    }
}
