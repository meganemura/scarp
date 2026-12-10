//! The YAML `steep check --save-expectations` writes: every file with diagnostics, sorted by
//! path, each file's diagnostics in Steep's sort order, emitted the way Psych emits them.
//!
//! Psych is not available here, so the emitter covers the scalars a diagnostic holds: integers,
//! the severity names, and messages, which Psych writes plain, quoted, or as a `|-` block.

use crate::diagnostic::Diagnostic;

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
    let mut files: Vec<&(String, Vec<Diagnostic>)> =
        files.iter().filter(|(_, ds)| !ds.is_empty()).collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    if files.is_empty() {
        return "--- []\n".to_string();
    }
    let mut out = String::from("---\n");
    for (path, ds) in files {
        let mut ds = ds.clone();
        sort(&mut ds);
        out.push_str(&format!("- file: {}\n  diagnostics:\n", scalar(path, 2)));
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
    if s.contains('\n') {
        let trailing_space = s.lines().any(|l| l.ends_with(' ') || l.ends_with('\t'));
        if !trailing_space && !s.starts_with(' ') && !s.ends_with('\n') {
            // Psych indents a block's lines two spaces past the key that holds it.
            let pad = " ".repeat(indent + 2);
            let mut out = String::from("|-");
            for line in s.split('\n') {
                out.push('\n');
                if !line.is_empty() {
                    out.push_str(&pad);
                    out.push_str(line);
                }
            }
            return out;
        }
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
