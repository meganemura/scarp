//! The `Parser::SyntaxError` Steep's `Source.parse` raises on a file prism does not accept:
//! the first error prism reports, with the message and range `Prism::Translation::Parser` gives
//! it (`error_diagnostic`). Most errors keep prism's own message; about thirty are renamed to
//! the parser gem's reason, and then the parser gem's message text is what Steep prints.
//!
//! The boundary: one parse, one error. Byte offsets in, byte offsets out; turning them into
//! lines and characters is the caller's.
//!
//! `ruby_prism::Diagnostic` does not expose the error's type, which decides the message, so
//! this parses again through `ruby_prism_sys`, which does. It runs only for a file that already
//! failed to parse, so the second parse costs nothing on a file that parses.

use std::ffi::{CStr, CString};

use ruby_prism_sys as sys;

/// A syntax error as Steep reports it, over the bytes of the source given to `first_error`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub start: usize,
    pub end: usize,
}

struct Raw {
    ty: String,
    message: String,
    start: usize,
    length: usize,
}

/// The first error prism reports on `src`, parsed with the options
/// `Prism::Translation::Parser34` passes: Ruby 3.4, a partial script, and the encoding locked
/// (`encoding: false`), because the parser gem's buffer has already decoded the source.
fn first_raw_error(src: &[u8], path: &str, binary: bool) -> Option<Raw> {
    let path = CString::new(path.replace('\0', "")).ok()?;
    // SAFETY: every pointer is created here and freed before return, parser before arena and
    // options, as `ruby_prism::ParseResult` frees them; `src` and `path` outlive the parser.
    unsafe {
        let options = sys::pm_options_new();
        sys::pm_options_filepath_set(options, path.as_ptr());
        sys::pm_options_version_set(options, c"3.4".as_ptr(), 3);
        sys::pm_options_partial_script_set(options, true);
        // An ASCII-8BIT source is parsed as its magic comment says; the parser gem has made
        // any other one UTF-8.
        sys::pm_options_encoding_locked_set(options, !binary);
        let arena = sys::pm_arena_new();
        let parser = sys::pm_parser_new(arena, src.as_ptr(), src.len(), options);
        sys::pm_parse(parser);
        let error = sys::pm_parser_errors_first(parser);
        let raw = (!error.is_null()).then(|| {
            let location = sys::pm_diagnostic_location(error);
            Raw {
                ty: CStr::from_ptr(sys::pm_diagnostic_type(error))
                    .to_string_lossy()
                    .into_owned(),
                message: String::from_utf8_lossy(
                    CStr::from_ptr(sys::pm_diagnostic_message(error)).to_bytes(),
                )
                .into_owned(),
                start: location.start as usize,
                length: location.length as usize,
            }
        });
        sys::pm_parser_free(parser);
        sys::pm_arena_free(arena);
        sys::pm_options_free(options);
        raw
    }
}

/// `Parser::MESSAGES` of the reasons `error_diagnostic` renames prism's errors to, by prism's
/// error type. `%{name}`-style arguments are filled in by `first_error`.
fn parser_message(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "argument_block_multi" => "both block argument and literal block are passed",
        "argument_formal_constant" => "formal argument cannot be a constant",
        "argument_formal_class" => "formal argument cannot be a class variable",
        "argument_formal_global" => "formal argument cannot be a global variable",
        "argument_formal_ivar" => "formal argument cannot be an instance variable",
        "argument_no_forwarding_amp" => "no anonymous block parameter",
        "argument_no_forwarding_star" => "no anonymous rest parameter",
        "argument_no_forwarding_star_star" => "no anonymous keyword rest parameter",
        "begin_lonely_else" => "else without rescue is useless",
        "class_name" | "module_name" => "class or module name must be a constant literal",
        "class_in_method" => "class definition in method body",
        "def_endless_setter" => "setter method cannot be defined in an endless method definition",
        "embdoc_term" => {
            "embedded document meets end of file (and they embark on a romantic journey)"
        }
        "incomplete_variable_class" | "incomplete_variable_class_3_3" => {
            "`%{name}' is not allowed as a class variable name"
        }
        "incomplete_variable_instance" | "incomplete_variable_instance_3_3" => {
            "`%{name}' is not allowed as an instance variable name"
        }
        "invalid_variable_global" | "invalid_variable_global_3_3" => {
            "`%{name}' is not allowed as a global variable name"
        }
        "module_in_method" => "module definition in method body",
        "numbered_parameter_ordinary" => "ordinary parameter is defined",
        "numbered_parameter_outer_scope" => "numbered parameter is already used in an outer scope",
        "parameter_circular" => "circular argument reference %{var_name}",
        "parameter_name_repeat" => "duplicate argument name",
        "parameter_numbered_reserved" => "%{name} is reserved for numbered parameter",
        "regexp_unknown_options" => "unknown regexp options: %{options}",
        "singleton_for_literals" => "cannot define a singleton method for a literal",
        "string_literal_eof" => "unterminated string meets end of file",
        "unexpected_token_ignore" => "unexpected token %{token}",
        "write_target_in_method" => "dynamic constant assignment",
        _ => return None,
    })
}

/// `Prism::Location#slice` of a byte range, which may run one byte past a character or the
/// source when `error_diagnostic` widens it.
fn slice(src: &[u8], start: usize, end: usize) -> String {
    let end = end.min(src.len());
    String::from_utf8_lossy(&src[start.min(end)..end]).into_owned()
}

/// The error `Parser::SyntaxError` carries for `src`, or `None` when prism accepts it.
pub fn first_error(src: &[u8], path: &str) -> Option<ParseError> {
    first_error_in(src, path, false)
}

/// `first_error` of a source that is ASCII-8BIT when `binary`, else UTF-8.
pub fn first_error_in(src: &[u8], path: &str, binary: bool) -> Option<ParseError> {
    let raw = first_raw_error(src, path, binary)?;
    let mut end = raw.start + raw.length;
    let message = match parser_message(&raw.ty) {
        None => raw.message,
        Some(template) => {
            match raw.ty.as_str() {
                // `location.copy(length: 4)`: the `else` keyword alone.
                "begin_lonely_else" => end = raw.start + 4,
                // `location.copy(length: location.length + 1)`: prism leaves out the character
                // after the sigil that makes the name invalid.
                t if t.starts_with("incomplete_variable_") => end += 1,
                _ => {}
            }
            let text = slice(src, raw.start, end);
            let argument = match raw.ty.as_str() {
                "regexp_unknown_options" => text.chars().skip(1).collect(),
                _ => text,
            };
            template
                .replace("%{name}", &argument)
                .replace("%{var_name}", &argument)
                .replace("%{options}", &argument)
                .replace("%{token}", &argument)
        }
    };
    Some(ParseError {
        message,
        start: raw.start,
        end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_prisms_message_unless_the_parser_gem_names_the_error() {
        let e = first_error(b"begin; 1; else; 2; end", "a.rb").unwrap();
        assert_eq!(e.message, "else without rescue is useless");
        assert_eq!(e.end - e.start, 4);
        assert!(first_error(b"x = 1\n", "a.rb").is_none());
    }
}
