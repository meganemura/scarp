//! `Steep::Services::TypeCheckService` for one Ruby file, and the parts of the type check
//! worker and `steep check` that turn its diagnostics into what is printed:
//!
//! - `type_check_file`: parse the file (`Source.parse`), and either a syntax error
//!   (`Ruby::SyntaxError`, `Ruby::AnnotationSyntaxError`), no data, or the errors of a typing;
//! - `SourceFile::diagnostics`: the typing's errors less those a `steep:ignore` comment hides,
//!   then `Ruby::RedundantIgnoreComment` for each ignore that hid nothing and
//!   `Ruby::InvalidIgnoreComment` for each that pairs with nothing;
//! - `format`: `Diagnostic::LSPFormatter#format`, the severity a target's
//!   `configure_code_diagnostics` gives each code, `nil` hiding it, and the LSP range;
//! - `keep_diagnostic`: the `--severity-level` filter of `steep check`, which applies to the
//!   console and to `--save-expectations` alike.
//!
//! The boundary: the type checker itself is a `RubyChecker` the caller provides; this module
//! decides only what happens around it. It reads no file and knows no target list.
//!
//! Positions: Steep's ranges count characters (code points), not UTF-16 units nor bytes. A
//! diagnostic located by a `Parser::Source::Range` counts over the parser gem's buffer, where
//! every `\r\n` is `\n`; one located by an `RBS::Location` made from those offsets (an
//! annotation) counts them over an `RBS::Buffer` of the text as read, `\r\n` and all. The two
//! agree on a file without `\r\n`. An ignore comment keeps its line and column.

use crate::annotation::ignore::IgnoreRanges;
use crate::diagnostic::ruby::{Kind, RubyDiagnostic};
use crate::diagnostic::{Diagnostic, Level, Position, RubyConfig};
use crate::interface::EnvHierarchy;
use crate::ruby::ast::Range;
use crate::ruby::encoding::{Buffer, Unreadable};
use crate::ruby::source::{Source, SourceError};
use crate::types::Factory;
use crate::types::subtyping::cache::Cache;

/// `TypeCheckService.type_check(...).errors` for one parsed file: the typing's errors in the
/// order the type checker added them, or `None` where Steep's `type_check_file` rescues a
/// `RuntimeError` and keeps no data for the file. The cache is the subtyping cache of the
/// worker and target the file is checked in, which the caller keeps between files.
pub type TypeCheck<'a> = Box<dyn FnMut(&Source, &mut Cache) -> Option<Vec<RubyDiagnostic>> + 'a>;

/// The type checker `scarp check` runs on each Ruby file: Steep's
/// `TypeCheckService.type_check(source:, subtyping:, constant_resolver:, cursor: nil)`.
pub trait RubyChecker: Sync {
    /// Called once per target whose signatures loaded, as Steep builds one subtyping and one
    /// constant resolver per target; the result checks each Ruby file of that target.
    fn for_target<'a, 'e: 'a>(&'a self, hierarchy: &'a EnvHierarchy<'e>) -> TypeCheck<'a>;
}

/// The checker until `TypeConstruction` is connected: every file gets no typing, as a file
/// whose check raised would. A typing with no errors would be wrong in another way: each
/// `steep:ignore` comment would then be reported as redundant.
pub struct Unchecked;

impl RubyChecker for Unchecked {
    fn for_target<'a, 'e: 'a>(&'a self, _hierarchy: &'a EnvHierarchy<'e>) -> TypeCheck<'a> {
        Box::new(|_, _| None)
    }
}

/// `TypeCheckService::SourceFile`, less the content and the tree, which nothing here reads.
pub enum SourceFile {
    /// `with_syntax_error`.
    SyntaxError(Box<RubyDiagnostic>),
    /// `with_typing`: the typing's errors, the ignores, and the comment of each ignore that
    /// pairs with nothing, which `InvalidIgnoreComment` is reported on.
    Typing {
        errors: Vec<RubyDiagnostic>,
        ignores: IgnoreRanges,
        invalid_comments: Vec<Range>,
    },
    /// `no_data`.
    NoData,
}

/// The diagnostics Steep locates by an `RBS::Location` made from parser offsets, which count
/// over the text as read. An ignore comment's `RBS::Location` is not one: `AST::Ignore.parse`
/// carries the comment's line and column over (`loc_to_pos`), so it reads as a parser range.
/// The type checker's own errors are taken as parser-located; the ones it locates by an
/// annotation's `RBS::Location` differ only on a file with `\r\n`.
fn rbs_located(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::AnnotationSyntaxError { .. } | Kind::LibraryRbsError { .. }
    )
}

/// `TypeCheckService#type_check_file`: `code` is the file as read, `check` the target's type
/// checker.
pub fn type_check_file(
    code: &[u8],
    path: &str,
    factory: &Factory,
    check: &mut dyn FnMut(&Source) -> Option<Vec<RubyDiagnostic>>,
) -> SourceFile {
    // `Parser::Source::Buffer#source=` re-encodes the text to UTF-8 by its magic comment, and
    // raises `EncodingError` where it cannot; Steep keeps no data then.
    match reencode(code, path) {
        Some(buffer) => type_check_buffer(&buffer, path, factory, check),
        None => SourceFile::NoData,
    }
}

/// `Buffer.reencode_string` of a file, `None` where Steep keeps no data for it. scarp says so
/// where Steep would not: a name Ruby does not know stops Steep's worker, and an encoding
/// scarp has no table for is a gap of the port.
fn reencode(code: &[u8], path: &str) -> Option<Buffer> {
    match crate::ruby::encoding::reencode(code) {
        Ok(buffer) => Some(buffer),
        Err(Unreadable::Encoding) => None,
        Err(Unreadable::UnknownEncoding(name)) => {
            eprintln!("{path}: unknown encoding name - {name}; the file is not checked");
            None
        }
        Err(Unreadable::Unsupported(name)) => {
            eprintln!("{path}: scarp does not read {name} yet; the file is not checked");
            None
        }
    }
}

/// `type_check_file` of a file's source as the parser gem holds it.
fn type_check_buffer(
    buffer: &Buffer,
    path: &str,
    factory: &Factory,
    check: &mut dyn FnMut(&Source) -> Option<Vec<RubyDiagnostic>>,
) -> SourceFile {
    let code = buffer.text.as_slice();
    match Source::parse_in(code, buffer.binary, path, factory) {
        Ok(source) => match check(&source) {
            Some(errors) => {
                let ignores = IgnoreRanges::new(&source.ignores);
                let invalid_comments = ignores
                    .error_ignores
                    .iter()
                    .filter_map(|i| {
                        source
                            .comments
                            .iter()
                            .find(|c| c.start <= i.location.start && i.location.end <= c.end)
                            .copied()
                    })
                    .collect();
                SourceFile::Typing {
                    errors,
                    ignores,
                    invalid_comments,
                }
            }
            None => SourceFile::NoData,
        },
        Err(SourceError::Annotation(e)) => SourceFile::SyntaxError(Box::new(RubyDiagnostic::at(
            None,
            Some(e.location),
            Kind::AnnotationSyntaxError { message: e.message },
        ))),
        Err(SourceError::Ruby(_)) => {
            let text = crate::ruby::translate::buffer_source(code);
            match crate::ruby::parse_error::first_error_in(&text, path, buffer.binary) {
                Some(e) => SourceFile::SyntaxError(Box::new(RubyDiagnostic::at(
                    None,
                    Some(Range::new(e.start, e.end)),
                    Kind::SyntaxError { message: e.message },
                ))),
                None => SourceFile::NoData,
            }
        }
        Err(SourceError::Runtime) => SourceFile::NoData,
    }
}

impl SourceFile {
    /// `SourceFile#diagnostics`. `text` is the file's text, for the line numbers the ignore
    /// comments are matched by.
    pub fn diagnostics(&self, text: &SourceText) -> Vec<RubyDiagnostic> {
        match self {
            SourceFile::SyntaxError(d) => vec![(**d).clone()],
            SourceFile::NoData => Vec::new(),
            SourceFile::Typing {
                errors,
                ignores,
                invalid_comments,
            } => {
                let mut out = Vec::new();
                // Ignores are told apart by identity, as Steep's `compare_by_identity` set does.
                let mut used: Vec<*const crate::annotation::ignore::Ignore> = Vec::new();
                for d in errors {
                    if let Some(location) = d.location {
                        let (start, end) = text.lsp_range(location, rbs_located(&d.kind));
                        if let Some(i) =
                            ignores.ignore(start.line + 1, end.line + 1, &d.diagnostic_code())
                        {
                            used.push(i as *const _);
                            continue;
                        }
                    }
                    out.push(d.clone());
                }
                let unused = |i: &crate::annotation::ignore::Ignore| {
                    !used.iter().any(|u| std::ptr::eq(*u, i))
                };
                for (start, end) in &ignores.ignored_ranges {
                    if unused(start) {
                        out.push(RubyDiagnostic::at(
                            None,
                            Some(Range::new(start.location.start, end.location.end)),
                            Kind::RedundantIgnoreComment,
                        ));
                    }
                }
                for (_, ignore) in &ignores.ignored_lines {
                    if unused(ignore) {
                        out.push(RubyDiagnostic::at(
                            None,
                            Some(ignore.location),
                            Kind::RedundantIgnoreComment,
                        ));
                    }
                }
                for comment in invalid_comments {
                    out.push(RubyDiagnostic::at(
                        None,
                        Some(*comment),
                        Kind::InvalidIgnoreComment,
                    ));
                }
                out
            }
        }
    }
}

/// A Ruby file's text in the two forms Steep counts positions over.
pub struct SourceText {
    /// The parser gem's buffer: `\r\n` read as `\n`. Diagnostic ranges are bytes of this.
    parser: Vec<u8>,
    /// Character offset of each byte of `parser`, plus one past the end: Prism's
    /// `offset_cache`, where a byte inside a character maps to that character.
    chars: Vec<usize>,
    /// The start character of each line of `parser`.
    parser_lines: Vec<usize>,
    /// `RBS::Buffer#ranges` of the text as read: each line's characters, its newline left out.
    rbs_lines: Vec<(usize, usize)>,
}

impl SourceText {
    /// `buffer` is the file's source as the parser gem holds it.
    pub fn new(buffer: &Buffer) -> SourceText {
        let parser = crate::ruby::translate::buffer_source(&buffer.text);
        let mut chars = Vec::with_capacity(parser.len() + 1);
        let mut parser_lines = vec![0];
        let mut n = 0;
        for &b in &parser {
            // A UTF-8 continuation byte belongs to the character before it; in an ASCII-8BIT
            // source every byte is a character.
            if !buffer.binary && b & 0xC0 == 0x80 {
                chars.push(n - 1);
                continue;
            }
            chars.push(n);
            n += 1;
            if b == b'\n' {
                parser_lines.push(n);
            }
        }
        chars.push(n);
        SourceText {
            chars,
            parser_lines,
            // `reencode_string` retags the string Steep read in place, so the `RBS::Buffer` of
            // annotations counts the characters of the file's own encoding, which are those of
            // the UTF-8 it became, or bytes in ASCII-8BIT.
            rbs_lines: if buffer.binary {
                rbs_ranges(
                    &buffer
                        .text
                        .iter()
                        .map(|&b| char::from(b))
                        .collect::<String>(),
                )
            } else {
                rbs_ranges(&String::from_utf8_lossy(&buffer.text))
            },
            parser,
        }
    }

    /// The parser buffer's text, which diagnostic ranges index.
    pub fn parser_text(&self) -> &[u8] {
        &self.parser
    }

    fn char_at(&self, byte: usize) -> usize {
        self.chars[byte.min(self.chars.len() - 1)]
    }

    /// `Parser::Source::Buffer#line_for_position` and `column_for_position`, zero-based line.
    fn parser_position(&self, pos: usize) -> Position {
        let line = match self.parser_lines.binary_search(&pos) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        Position {
            line,
            character: pos - self.parser_lines[line],
        }
    }

    /// `RBS::Buffer#pos_to_loc`, zero-based line.
    fn rbs_position(&self, pos: usize) -> Position {
        match self.rbs_lines.iter().position(|&(_, end)| pos <= end) {
            Some(i) => Position {
                line: i,
                character: pos - self.rbs_lines[i].0,
            },
            None => Position {
                line: self.rbs_lines.len(),
                character: 0,
            },
        }
    }

    /// `as_lsp_range` of a byte range of the parser text, located as a parser range or, with
    /// `rbs`, as an `RBS::Location`.
    pub fn lsp_range(&self, range: Range, rbs: bool) -> (Position, Position) {
        let (start, end) = (self.char_at(range.start), self.char_at(range.end));
        if rbs {
            (self.rbs_position(start), self.rbs_position(end))
        } else {
            (self.parser_position(start), self.parser_position(end))
        }
    }
}

/// The file as read, as a Ruby string tagged UTF-8 counts its characters: a valid sequence is
/// one, and each byte of a broken one is one.
pub fn ruby_chars(code: &[u8]) -> String {
    let mut out = String::with_capacity(code.len());
    for chunk in code.utf8_chunks() {
        out.push_str(chunk.valid());
        for _ in chunk.invalid() {
            out.push(char::REPLACEMENT_CHARACTER);
        }
    }
    out
}

/// `RBS::Buffer#ranges`: `content.lines`, plus an empty line after a final newline, each
/// `chomp`ed, in characters.
fn rbs_ranges(content: &str) -> Vec<(usize, usize)> {
    if content.is_empty() {
        return vec![(0, 0)];
    }
    let mut out = Vec::new();
    let mut offset = 0;
    let mut lines: Vec<&str> = content.split_inclusive('\n').collect();
    if content.ends_with('\n') {
        lines.push("");
    }
    for line in lines {
        let size = line.chars().count();
        // `String#chomp` takes `\r\n`, `\n`, or a lone `\r`.
        let chomped = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
            .or_else(|| line.strip_suffix('\r'))
            .unwrap_or(line);
        out.push((offset, offset + chomped.chars().count()));
        offset += size;
    }
    out
}

/// `LSPFormatter#severity_for`: the target's level for the diagnostic's class, `None` when
/// the configuration hides it.
pub fn severity_for(config: &RubyConfig, d: &RubyDiagnostic) -> Option<Level> {
    config.severity(d.error_name())
}

/// `LSPFormatter#format`. `None` when the configuration hides the diagnostic, and where
/// Steep's formatter raises, on a diagnostic with no location.
pub fn format(d: &RubyDiagnostic, config: &RubyConfig, text: &SourceText) -> Option<Diagnostic> {
    let severity = severity_for(config, d)?;
    let (start, end) = text.lsp_range(d.location?, rbs_located(&d.kind));
    Some(Diagnostic {
        start,
        end,
        severity,
        message: d.full_message(),
        code: d.diagnostic_code(),
        facts: d.facts.clone().map(|mut f| {
            if let Some(e) = &mut f.enclosing_call {
                e.range = text.lsp_range(e.bytes, false);
            }
            if let Some(c) = &mut f.call {
                c.range = text.lsp_range(c.bytes, false);
            }
            f
        }),
    })
}

/// `TypeCheckService#typecheck_source` of a target whose signatures did not load for errors
/// in library files: one `Ruby::LibraryRBSError` for each, on the whole file as read. Steep
/// reads the file only as text here, so a file that does not parse gets them too.
pub fn library_rbs_errors(code: &[u8], errors: &[Kind], config: &RubyConfig) -> Vec<Diagnostic> {
    // The text as Steep read it, UTF-8 in name: the parser never sees it here.
    let buffer = Buffer {
        text: ruby_chars(code).into_bytes(),
        binary: false,
    };
    let text = SourceText::new(&buffer);
    // `RBS::Location.new(buffer:, start_pos: 0, end_pos: text.size)`, characters of the text
    // as read.
    let size = ruby_chars(code).chars().count();
    let (start, end) = (text.rbs_position(0), text.rbs_position(size));
    errors
        .iter()
        .filter_map(|kind| {
            let d = RubyDiagnostic {
                kind: kind.clone(),
                node_type: None,
                location: None,
                node_id: None,
                facts: None,
            };
            Some(Diagnostic {
                start,
                end,
                severity: severity_for(config, &d)?,
                message: d.full_message(),
                code: d.diagnostic_code(),
                facts: None,
            })
        })
        .collect()
}

/// `DriverHelper#keep_diagnostic?`: whether `steep check --severity-level` keeps a diagnostic;
/// `None` is the `hint` level, which keeps everything.
pub fn keep_diagnostic(d: &Diagnostic, severity_level: Option<Level>) -> bool {
    severity_level.is_none_or(|level| d.severity <= level)
}

/// Every step of one Ruby file, from its text to the diagnostics `steep check` prints for a
/// target whose code diagnostics are `config`.
pub fn check_file(
    code: &[u8],
    path: &str,
    factory: &Factory,
    check: &mut dyn FnMut(&Source) -> Option<Vec<RubyDiagnostic>>,
    config: &RubyConfig,
) -> Vec<Diagnostic> {
    let Some(buffer) = reencode(code, path) else {
        if crate::json_facts::recording() {
            let text = SourceText::new(&Buffer {
                text: code.to_vec(),
                binary: true,
            });
            crate::json_facts::finish_file(&SourceFile::NoData, code, &text, rbs_located);
        }
        return Vec::new();
    };
    let text = SourceText::new(&buffer);
    let file = type_check_buffer(&buffer, path, factory, check);
    if crate::json_facts::recording() {
        crate::json_facts::finish_file(&file, &buffer.text, &text, rbs_located);
    }
    file.diagnostics(&text)
        .iter()
        .filter_map(|d| format(d, config, &text))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rbs_ranges_chomp_each_line() {
        assert_eq!(rbs_ranges(""), vec![(0, 0)]);
        assert_eq!(rbs_ranges("ab\r\nc\n"), vec![(0, 2), (4, 5), (6, 6)]);
    }
}
