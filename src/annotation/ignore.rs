//! `AST::Ignore` and `Source::IgnoreRanges`: the `steep:ignore` comments, and which diagnostics
//! they hide.
//!
//! The boundary: one comment's text to an ignore, and line arithmetic over them. Which
//! diagnostics exist is the caller's.

use crate::ruby::ast::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum IgnoreKind {
    /// `# steep:ignore:start`.
    Start,
    /// `# steep:ignore:end`.
    End,
    /// `# steep:ignore Code, Code`: the range of each name and of the comma after it.
    Line {
        diagnostics: Vec<(Range, Option<Range>)>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ignore {
    pub kind: IgnoreKind,
    /// The keyword, through the last diagnostic name or comma for a line ignore.
    pub location: Range,
    /// `location.start_line`, 1-based.
    pub line: usize,
    /// The source text of the file, sliced at need by `ignored_diagnostics`.
    names: Vec<String>,
    raw_sources: Vec<String>,
}

/// What a line ignore hides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ignored {
    All,
    Codes(Vec<String>),
}

impl Ignore {
    /// `IgnoreLine#ignored_diagnostics`.
    pub fn ignored_diagnostics(&self) -> Ignored {
        if self.names.is_empty() {
            return Ignored::All;
        }
        if self.raw_sources.len() == 1 && self.raw_sources[0] == "all" {
            return Ignored::All;
        }
        Ignored::Codes(
            self.names
                .iter()
                .map(|n| n.strip_prefix("Ruby::").unwrap_or(n).to_string())
                .collect(),
        )
    }
}

fn space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `AST::Ignore.parse(comment, buffer)`. `range` is the whole comment, `#` included, and
/// `line_of` gives the 1-based line of a byte offset in `src`.
pub fn parse(src: &[u8], range: Range, line_of: &dyn Fn(usize) -> usize) -> Option<Ignore> {
    let text = &src[range.start..range.end];
    let mut pos = 0;
    let skip_space = |pos: &mut usize| {
        while *pos < text.len() && space(text[*pos]) {
            *pos += 1;
        }
    };
    // `keyword\b`: the keyword, then no word character.
    let scan_keyword = |pos: &mut usize, kw: &[u8]| -> Option<Range> {
        if text[*pos..].starts_with(kw) && !text.get(*pos + kw.len()).is_some_and(|&b| word(b)) {
            let r = Range::new(range.start + *pos, range.start + *pos + kw.len());
            *pos += kw.len();
            Some(r)
        } else {
            None
        }
    };
    if text.first() != Some(&b'#') {
        return None;
    }
    pos += 1;
    skip_space(&mut pos);
    let make =
        |kind: IgnoreKind, location: Range, names: Vec<String>, raw_sources: Vec<String>| Ignore {
            kind,
            location,
            line: line_of(location.start),
            names,
            raw_sources,
        };
    if let Some(loc) = scan_keyword(&mut pos, b"steep:ignore:start") {
        skip_space(&mut pos);
        return (pos == text.len()).then(|| make(IgnoreKind::Start, loc, vec![], vec![]));
    }
    if let Some(loc) = scan_keyword(&mut pos, b"steep:ignore:end") {
        skip_space(&mut pos);
        return (pos == text.len()).then(|| make(IgnoreKind::End, loc, vec![], vec![]));
    }
    let keyword = scan_keyword(&mut pos, b"steep:ignore")?;
    let mut diagnostics = Vec::new();
    let (mut names, mut raws) = (Vec::new(), Vec::new());
    skip_space(&mut pos);
    loop {
        if !(pos < text.len() && text[pos].is_ascii_uppercase()) {
            break;
        }
        let start = pos;
        pos += 1;
        while pos < text.len() && word(text[pos]) {
            pos += 1;
        }
        let name = Range::new(range.start + start, range.start + pos);
        skip_space(&mut pos);
        let comma = (text.get(pos) == Some(&b',')).then(|| {
            pos += 1;
            Range::new(range.start + pos - 1, range.start + pos)
        });
        skip_space(&mut pos);
        names.push(String::from_utf8_lossy(&src[name.start..name.end]).into_owned());
        let end = comma.map_or(name.end, |c| c.end);
        raws.push(String::from_utf8_lossy(&src[name.start..end]).into_owned());
        diagnostics.push((name, comma));
        if comma.is_none() {
            break;
        }
    }
    if pos != text.len() {
        return None;
    }
    let end = diagnostics
        .last()
        .map_or(keyword.end, |(n, c): &(Range, Option<Range>)| {
            c.map_or(n.end, |c| c.end)
        });
    Some(make(
        IgnoreKind::Line { diagnostics },
        Range::new(keyword.start, end),
        names,
        raws,
    ))
}

/// `Source::IgnoreRanges`.
pub struct IgnoreRanges {
    /// Ignores that pair with nothing, which Steep reports.
    pub error_ignores: Vec<Ignore>,
    pub ignored_ranges: Vec<(Ignore, Ignore)>,
    /// By line; a later line ignore on the same line replaces the earlier.
    pub ignored_lines: Vec<(usize, Ignore)>,
}

impl IgnoreRanges {
    pub fn new(ignores: &[Ignore]) -> IgnoreRanges {
        let mut all: Vec<Ignore> = ignores.to_vec();
        // `sort_by` is not stable in Ruby, but ignores of one line are rare enough that Steep's
        // order and a stable sort agree on every input that has one per line.
        all.sort_by_key(|i| i.line);
        let mut out = IgnoreRanges {
            error_ignores: vec![],
            ignored_ranges: vec![],
            ignored_lines: vec![],
        };
        let mut last_start: Option<Ignore> = None;
        for ignore in all {
            match ignore.kind {
                IgnoreKind::Start => {
                    if let Some(s) = last_start.take() {
                        out.error_ignores.push(s);
                    }
                    last_start = Some(ignore);
                }
                IgnoreKind::End => match last_start.take() {
                    Some(s) => out.ignored_ranges.push((s, ignore)),
                    None => out.error_ignores.push(ignore),
                },
                IgnoreKind::Line { .. } => {
                    if last_start.is_some() {
                        out.error_ignores.push(ignore);
                    } else if let Some(slot) = out
                        .ignored_lines
                        .iter_mut()
                        .find(|(l, _)| *l == ignore.line)
                    {
                        slot.1 = ignore;
                    } else {
                        out.ignored_lines.push((ignore.line, ignore));
                    }
                }
            }
        }
        if let Some(s) = last_start {
            out.error_ignores.push(s);
        }
        out
    }

    fn line(&self, line: usize) -> Option<&Ignore> {
        self.ignored_lines
            .iter()
            .find(|(l, _)| *l == line)
            .map(|(_, i)| i)
    }

    fn ignore_code(ignore: &Ignore, code: &str) -> bool {
        match ignore.ignored_diagnostics() {
            Ignored::All => true,
            Ignored::Codes(ds) => ds.iter().any(|d| code == format!("Ruby::{d}")),
        }
    }

    /// `ignore?(start_line, end_line, code)`: the ignore that hides a diagnostic on those lines.
    /// A range answers with its start comment.
    pub fn ignore(&self, start_line: usize, end_line: usize, code: &str) -> Option<&Ignore> {
        if let Some(i) = self.line(start_line)
            && Self::ignore_code(i, code)
        {
            return Some(i);
        }
        if start_line != end_line
            && let Some(i) = self.line(end_line)
            && Self::ignore_code(i, code)
        {
            return Some(i);
        }
        self.ignored_ranges
            .iter()
            .find(|(s, e)| {
                (s.line..=e.line).contains(&start_line) && (s.line..=e.line).contains(&end_line)
            })
            .map(|(s, _)| s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(s: &str) -> Option<Ignore> {
        parse(s.as_bytes(), Range::new(0, s.len()), &|_| 1)
    }

    #[test]
    fn parses_ignores() {
        assert_eq!(one("# steep:ignore:start").unwrap().kind, IgnoreKind::Start);
        assert_eq!(one("#steep:ignore:end  ").unwrap().kind, IgnoreKind::End);
        assert!(one("# steep:ignore:start x").is_none());
        let i = one("# steep:ignore NoMethod, ArgumentTypeMismatch").unwrap();
        assert_eq!(i.location, Range::new(2, 45));
        assert_eq!(
            i.ignored_diagnostics(),
            Ignored::Codes(vec!["NoMethod".into(), "ArgumentTypeMismatch".into()])
        );
        assert_eq!(
            one("# steep:ignore").unwrap().ignored_diagnostics(),
            Ignored::All
        );
        assert!(one("# steep:ignore Ruby::NoMethod").is_none());
        assert!(one("# steep:ignore:startx").is_none());
        assert!(one("# steep:ignored").is_none());
    }
}
