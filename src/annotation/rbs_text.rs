//! `RBS::Parser.parse_type(string)` and `parse_method_type(string)` as Steep calls them on
//! comment text: one type read from the start of a string, which may leave text after it, or
//! `None` for a string with no token.
//!
//! The crate parses whole signature files only, and its tree conversion is private to
//! `src/rbs/convert.rs`. So this module asks the vendored C parser where the type ends, or at
//! which token it failed, through the two parser entry points the sys crate does not bind; then
//! it converts the type's own text as a method's return type in a wrapper signature. A type's
//! text reads the same in both places, so the tree is the one the gem builds.
//!
//! The boundary: text in, an RBS tree or a parse error out. Locations inside the returned tree
//! belong to the wrapper and must not be reported as they are: `TYPE_TEXT_OFFSET` maps a type's
//! location back to the parsed text.

use crate::rbs::ast::{Decl, Member, MethodType as RbsMethodType, Type as RbsType};
use crate::rbs::parse_signature;
use ruby_rbs_sys::bindings as sys;

/// `RBS::ParsingError`: the token the parser stopped at.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsingError {
    pub token_type: String,
    /// Byte range of the token in the parsed string.
    pub token: (usize, usize),
    /// The token's text, `exception.location.source`.
    pub source: String,
}

impl ParsingError {
    /// `Diagnostic::Signature::SyntaxError.parser_syntax_error_message`.
    pub fn message(&self) -> String {
        let s = if self.source.is_empty() {
            String::new()
        } else {
            format!(" ({})", self.source)
        };
        format!("Syntax error caused by token `{}`{s}", self.token_type)
    }
}

unsafe extern "C" {
    // Declared in the vendored `include/rbs/parser.h`; compiled into the sys crate's library.
    fn rbs_parse_type(
        parser: *mut sys::rbs_parser_t,
        ty: *mut *mut sys::rbs_node_t,
        void_allowed: bool,
        self_allowed: bool,
        classish_allowed: bool,
    ) -> bool;
    fn rbs_parse_method_type(
        parser: *mut sys::rbs_parser_t,
        method_type: *mut *mut sys::rbs_method_type,
        require_eof: bool,
        classish_allowed: bool,
    ) -> bool;
    fn rbs_parser_advance(parser: *mut sys::rbs_parser_t);
}

enum Kind {
    Type { require_eof: bool },
    MethodType,
}

/// The byte extent of what the parser read, `None` for no token, or the error.
fn extent(src: &str, kind: Kind) -> Result<Option<(usize, usize)>, ParsingError> {
    unsafe {
        let start = src.as_ptr().cast::<std::os::raw::c_char>();
        let s = sys::rbs_string_new(start, start.add(src.len()));
        let enc = &sys::rbs_encodings[sys::rbs_encoding_type_t::RBS_ENCODING_UTF_8 as usize]
            as *const sys::rbs_encoding_t;
        let parser = sys::rbs_parser_new(s, enc, 0, src.len() as i32);
        assert!(!parser.is_null(), "rbs_parser_new failed");
        let result = (|| {
            if (*parser).next_token.type_ == sys::RBSTokenType_pEOF {
                return Ok(None);
            }
            let range = match kind {
                Kind::Type { require_eof } => {
                    let mut node: *mut sys::rbs_node_t = std::ptr::null_mut();
                    rbs_parse_type(parser, &mut node, true, true, true);
                    if let Some(e) = error(parser, src) {
                        return Err(e);
                    }
                    if require_eof {
                        rbs_parser_advance(parser);
                        if (*parser).current_token.type_ != sys::RBSTokenType_pEOF {
                            let t = (*parser).current_token;
                            return Err(token_error(src, t));
                        }
                    }
                    (*node).location
                }
                Kind::MethodType => {
                    let mut node: *mut sys::rbs_method_type = std::ptr::null_mut();
                    rbs_parse_method_type(parser, &mut node, false, true);
                    if let Some(e) = error(parser, src) {
                        return Err(e);
                    }
                    (*node).base.location
                }
            };
            Ok(Some((range.start_byte as usize, range.end_byte as usize)))
        })();
        sys::rbs_parser_free(parser);
        result
    }
}

unsafe fn token_error(src: &str, t: sys::rbs_token_t) -> ParsingError {
    let (a, b) = (
        t.range.start.byte_pos as usize,
        t.range.end.byte_pos as usize,
    );
    ParsingError {
        token_type: TOKEN_NAMES.get(t.type_ as usize).unwrap_or(&"").to_string(),
        token: (a, b),
        source: src.get(a..b.min(src.len())).unwrap_or("").to_string(),
    }
}

unsafe fn error(parser: *mut sys::rbs_parser_t, src: &str) -> Option<ParsingError> {
    unsafe {
        let e = (*parser).error;
        if e.is_null() {
            None
        } else {
            Some(token_error(src, (*e).token))
        }
    }
}

/// The text before a method type in the wrapper signature.
const WRAP_HEAD: &str = "class ScarpWrap\n  def m: ";
/// The text before a type in the method type that wraps it.
const TYPE_HEAD: &str = "() -> (";

/// Where the text `parse_type` read starts in the wrapper: a location in
/// the returned tree minus this is an offset in that text, so a caller
/// that knows where the text came from can report a type's location.
pub const TYPE_TEXT_OFFSET: usize = WRAP_HEAD.len() + TYPE_HEAD.len();

fn wrapped_method_type(text: &str) -> Option<RbsMethodType> {
    let file = format!("{WRAP_HEAD}{text}\nend\n");
    let sig = parse_signature(&file).ok()?;
    match sig.decls.first()? {
        Decl::Class { members, .. } => match members.first()? {
            Member::MethodDefinition { overloads, .. } if overloads.len() == 1 => {
                Some(RbsMethodType::clone(&overloads[0].method_type))
            }
            _ => None,
        },
        _ => None,
    }
}

/// A parsed type and the byte range of its text in the string.
pub struct Parsed<T> {
    pub value: T,
    pub range: (usize, usize),
}

/// `RBS::Parser.parse_type(src, require_eof:)` with no type variables.
///
/// # Panics
/// When the type the C parser read does not convert back, which would be a bug here.
pub fn parse_type(src: &str, require_eof: bool) -> Result<Option<Parsed<RbsType>>, ParsingError> {
    let Some((a, b)) = extent(src, Kind::Type { require_eof })? else {
        return Ok(None);
    };
    let text = &src[a..b];
    // Parentheses keep a union from reading as two overloads.
    let m = wrapped_method_type(&format!("{TYPE_HEAD}{text})"))
        .unwrap_or_else(|| panic!("type `{text}` does not convert"));
    Ok(Some(Parsed {
        value: m.func.return_type().clone(),
        range: (a, b),
    }))
}

/// `RBS::Parser.parse_method_type(src)` with no type variables.
///
/// # Panics
/// When the method type the C parser read does not convert back.
pub fn parse_method_type(src: &str) -> Result<Option<Parsed<RbsMethodType>>, ParsingError> {
    let Some((a, b)) = extent(src, Kind::MethodType)? else {
        return Ok(None);
    };
    let text = &src[a..b];
    let m = wrapped_method_type(text)
        .unwrap_or_else(|| panic!("method type `{text}` does not convert"));
    Ok(Some(Parsed {
        value: m,
        range: (a, b),
    }))
}

/// Token type names in the order of `enum RBSTokenType` in the C source the sys crate vendors,
/// which does not bind `rbs_token_type_str`. `src/rbs/convert.rs` keeps the same table for
/// signature files; that module is the RBS layer's own and keeps it private.
const TOKEN_NAMES: &[&str] = &[
    "NullType",
    "pEOF",
    "ErrorToken",
    "pLPAREN",
    "pRPAREN",
    "pCOLON",
    "pCOLON2",
    "pLBRACKET",
    "pRBRACKET",
    "pLBRACE",
    "pRBRACE",
    "pHAT",
    "pARROW",
    "pFATARROW",
    "pCOMMA",
    "pBAR",
    "pAMP",
    "pSTAR",
    "pSTAR2",
    "pDOT",
    "pDOT3",
    "pBANG",
    "pQUESTION",
    "pLT",
    "pGT",
    "pEQ",
    "kALIAS",
    "kATTRACCESSOR",
    "kATTRREADER",
    "kATTRWRITER",
    "kBOOL",
    "kBOT",
    "kCLASS",
    "kCLASSALIAS",
    "kDEF",
    "kEND",
    "kEXTEND",
    "kFALSE",
    "kIN",
    "kINCLUDE",
    "kINSTANCE",
    "kINTERFACE",
    "kMODULE",
    "kMODULEALIAS",
    "kNIL",
    "kOUT",
    "kPREPEND",
    "kPRIVATE",
    "kPUBLIC",
    "kSELF",
    "kSINGLETON",
    "kTOP",
    "kTRUE",
    "kTYPE",
    "kUNCHECKED",
    "kUNTYPED",
    "kVOID",
    "kUSE",
    "kAS",
    "k__TODO__",
    "kATRBS",
    "kSKIP",
    "kRETURN",
    "tLIDENT",
    "tUIDENT",
    "tULIDENT",
    "tULLIDENT",
    "tGIDENT",
    "tAIDENT",
    "tA2IDENT",
    "tBANGIDENT",
    "tEQIDENT",
    "tQIDENT",
    "pAREF_OPR",
    "tOPERATOR",
    "tCOMMENT",
    "tLINECOMMENT",
    "tINLINECOMMENT",
    "tTRIVIA",
    "tDQSTRING",
    "tSQSTRING",
    "tINTEGER",
    "tSYMBOL",
    "tDQSYMBOL",
    "tSQSYMBOL",
    "tANNOTATION",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rbs::types::type_to_s;

    fn ty(s: &str) -> String {
        type_to_s(&parse_type(s, false).unwrap().unwrap().value, 0)
    }

    #[test]
    fn reads_one_type_from_the_start() {
        assert_eq!(ty("Integer | String"), "Integer | String");
        assert_eq!(ty("void"), "void");
        assert_eq!(ty("self?"), "self?");
        assert_eq!(ty("Array[instance] foo"), "Array[instance]");
        assert_eq!(
            parse_type("Array[instance] foo", false)
                .unwrap()
                .unwrap()
                .range,
            (0, 15)
        );
        assert!(parse_type("", false).unwrap().is_none());
        assert!(parse_type("   ", false).unwrap().is_none());
    }

    #[test]
    fn reports_the_failing_token() {
        let e = parse_type("Array[", false).err().unwrap();
        assert_eq!(e.message(), "Syntax error caused by token `pEOF`");
        let e = parse_type("Integer foo", true).err().unwrap();
        assert_eq!(e.message(), "Syntax error caused by token `tLIDENT` (foo)");
        let e = parse_method_type("(Integer -> String").err().unwrap();
        assert_eq!(e.token_type, "pARROW");
    }

    #[test]
    fn reads_method_types() {
        let m = parse_method_type("[A] (A) { (A) -> void } -> A")
            .unwrap()
            .unwrap();
        assert_eq!(
            crate::rbs::types::method_type_to_s(&m.value),
            "[A] (A) { (A) -> void } -> A"
        );
    }
}
