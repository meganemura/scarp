//! `Steep::AnnotationParser`: one comment's text to an annotation. The patterns are Steep's,
//! tried in Steep's order, each searched anywhere in the text as Ruby's `case`/`when` does.
//!
//! The boundary: text and its range in, an annotation or the error Steep raises out. The types
//! come from the factory as written; resolving their names is `Collection`'s.

use super::pattern::{Re, cap, class, lit, opt, plus, search, seq, space, star};
use super::rbs_text::{self, ParsingError};
use super::{Annotation, AnnotationKind, DynamicKind, DynamicName, ImplementsModule};
use crate::rbs::ast::TypeName;
use crate::ruby::ast::Range;
use crate::types::{Factory, Ty};

/// `AnnotationParser::SyntaxError`: the message and the range it is reported on.
#[derive(Clone, Debug, PartialEq)]
pub struct SyntaxError {
    pub message: String,
    pub location: Range,
}

/// What `parse` raises. A `@type method` annotation with no method type hits Steep's bare
/// `raise`, a `RuntimeError`, which the type check service turns into a file with no result.
#[derive(Clone, Debug, PartialEq)]
pub enum ParseFailure {
    Syntax(SyntaxError),
    Runtime,
}

pub struct AnnotationParser<'h> {
    factory: Factory<'h>,
}

fn ws() -> Re {
    class(space)
}

fn any() -> Re {
    class(|c| c != '\n')
}

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn var_name() -> Re {
    seq(vec![class(|c| c.is_ascii_lowercase()), star(class(word))])
}

fn method_name() -> Re {
    plus(class(|c| c != '.' && c != ':' && !space(c)))
}

fn const_name() -> Re {
    seq(vec![
        opt(lit("::")),
        star(seq(vec![
            class(|c| c.is_ascii_uppercase()),
            star(class(word)),
            lit("::"),
        ])),
        class(|c| c.is_ascii_uppercase()),
        star(class(word)),
    ])
}

fn ivar_name() -> Re {
    seq(vec![lit("@"), plus(class(|c| c != ':' && !space(c)))])
}

fn dynamic_name() -> Re {
    seq(vec![
        opt(seq(vec![lit("self"), opt(lit("?")), lit(".")])),
        method_name(),
    ])
}

fn param() -> Re {
    seq(vec![class(|c| c.is_ascii_uppercase()), star(class(word))])
}

/// `/@type\s+#{keyword}\s+(?<name>#{name})\s*:\s*(?<type>.*)/`: name is 1, type is 2.
fn keyword_subject_type(keyword: &'static str, name: Re) -> Re {
    seq(vec![
        lit("@type"),
        plus(ws()),
        lit(keyword),
        plus(ws()),
        cap(1, name),
        star(ws()),
        lit(":"),
        star(ws()),
        cap(2, star(any())),
    ])
}

/// `/@type\s+#{keyword}\s*:\s*(?<type>.*)/`: type is 2.
fn keyword_and_type(keyword: &'static str) -> Re {
    seq(vec![
        lit("@type"),
        plus(ws()),
        lit(keyword),
        star(ws()),
        lit(":"),
        star(ws()),
        cap(2, star(any())),
    ])
}

/// `String#strip`: whitespace and NUL at both ends.
fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| space(c) || c == '\0')
}

/// `String#split(/\s*,\s*/)`: trailing empty fields are dropped.
fn split_commas(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut cur = String::new();
    let mut i = 0;
    while i < chars.len() {
        // A separator is the comma and the spaces around it.
        let mut j = i;
        while j < chars.len() && space(chars[j]) {
            j += 1;
        }
        if j < chars.len() && chars[j] == ',' {
            out.push(std::mem::take(&mut cur));
            j += 1;
            while j < chars.len() && space(chars[j]) {
                j += 1;
            }
            i = j;
        } else {
            cur.push(chars[i]);
            i += 1;
        }
    }
    out.push(cur);
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

impl<'h> AnnotationParser<'h> {
    pub fn new(factory: &Factory<'h>) -> Self {
        AnnotationParser {
            factory: factory.for_unresolved_type_names(),
        }
    }

    /// `parse(src, location:)`: `src` is the text of `location` in the file, whose first line
    /// is `line`.
    pub fn parse(
        &self,
        src: &str,
        location: Range,
        line: usize,
    ) -> Result<Option<Annotation>, ParseFailure> {
        let chars: Vec<char> = src.chars().collect();
        // Char offsets of the match to byte offsets in the file.
        let byte_at = |c: usize| -> usize {
            location.start + src.char_indices().nth(c).map_or(src.len(), |(b, _)| b)
        };
        let text = |(a, b): (usize, usize)| -> String { chars[a..b].iter().collect() };
        let ty = |caps: &super::pattern::Caps| -> Result<Ty, ParseFailure> {
            let (a, b) = caps[2].expect("type is captured");
            let string = text((a, b));
            let loc = Range::new(byte_at(a), byte_at(b));
            let fail = |message: String| {
                ParseFailure::Syntax(SyntaxError {
                    message,
                    location: loc,
                })
            };
            match rbs_text::parse_type(&string, false) {
                Err(e) => Err(fail(e.message())),
                Ok(None) => Err(fail("Failed to parse a type in annotation".to_string())),
                Ok(Some(p)) => {
                    if &string[p.range.0..p.range.1] != strip(&string) {
                        return Err(fail("Failed to parse a type in annotation".to_string()));
                    }
                    Ok(self.factory.ty(&p.value))
                }
            }
        };
        let make = |kind: AnnotationKind| Annotation {
            kind,
            location,
            line,
        };
        let name_of = |caps: &super::pattern::Caps| text(caps[1].expect("name is captured"));

        if let Some(c) = search(&keyword_subject_type("var", var_name()), &chars, 2) {
            return Ok(Some(make(AnnotationKind::VarType {
                name: name_of(&c),
                ty: ty(&c)?,
            })));
        }
        if let Some(c) = search(&keyword_subject_type("method", method_name()), &chars, 2) {
            let source = text(c[2].unwrap());
            let mt = match rbs_text::parse_method_type(&source) {
                Ok(Some(m)) => self.factory.method_type(&m.value),
                Ok(None) => return Err(ParseFailure::Runtime),
                Err(e) => return Err(syntax(&e, location)),
            };
            return Ok(Some(make(AnnotationKind::MethodType {
                name: name_of(&c),
                ty: Box::new(mt),
            })));
        }
        if let Some(c) = search(&keyword_subject_type("const", const_name()), &chars, 2) {
            let ty = ty(&c)?;
            return Ok(Some(make(AnnotationKind::ConstType {
                name: TypeName::parse(&name_of(&c)),
                ty,
            })));
        }
        if let Some(c) = search(&keyword_subject_type("ivar", ivar_name()), &chars, 2) {
            let ty = ty(&c)?;
            return Ok(Some(make(AnnotationKind::IvarType {
                name: name_of(&c),
                ty,
            })));
        }
        type Ctor = fn(Ty) -> AnnotationKind;
        let keywords: [(&'static str, Ctor); 6] = [
            ("return", AnnotationKind::ReturnType),
            ("block", AnnotationKind::BlockType),
            ("self", AnnotationKind::SelfType),
            ("instance", AnnotationKind::InstanceType),
            ("module", AnnotationKind::ModuleType),
            ("break", AnnotationKind::BreakType),
        ];
        for (kw, ctor) in keywords {
            if let Some(c) = search(&keyword_and_type(kw), &chars, 2) {
                return Ok(Some(make(ctor(ty(&c)?))));
            }
        }
        let dynamic = seq(vec![
            lit("@dynamic"),
            plus(ws()),
            cap(
                1,
                seq(vec![
                    star(seq(vec![dynamic_name(), star(ws()), lit(","), star(ws())])),
                    dynamic_name(),
                ]),
            ),
        ]);
        if let Some(c) = search(&dynamic, &chars, 1) {
            let names = split_commas(&name_of(&c))
                .into_iter()
                .map(|n| {
                    if let Some(n) = n.strip_prefix("self.") {
                        DynamicName {
                            name: n.to_string(),
                            kind: DynamicKind::Module,
                        }
                    } else if let Some(n) = n.strip_prefix("self?.") {
                        DynamicName {
                            name: n.to_string(),
                            kind: DynamicKind::ModuleInstance,
                        }
                    } else {
                        DynamicName {
                            name: n,
                            kind: DynamicKind::Instance,
                        }
                    }
                })
                .collect();
            return Ok(Some(make(AnnotationKind::Dynamic(names))));
        }
        let implements = seq(vec![
            lit("@implements"),
            plus(ws()),
            cap(1, const_name()),
            opt(seq(vec![
                lit("["),
                cap(
                    2,
                    seq(vec![
                        param(),
                        star(seq(vec![lit(","), star(ws()), param()])),
                    ]),
                ),
                lit("]"),
            ])),
            Re::Eol,
        ]);
        if let Some(c) = search(&implements, &chars, 2) {
            let args = c[2]
                .map(|r| text(r).split(',').map(|p| strip(p).to_string()).collect())
                .unwrap_or_default();
            return Ok(Some(make(AnnotationKind::Implements(ImplementsModule {
                name: TypeName::parse(&name_of(&c)),
                args,
            }))));
        }
        Ok(None)
    }
}

fn syntax(e: &ParsingError, location: Range) -> ParseFailure {
    ParseFailure::Syntax(SyntaxError {
        message: e.message(),
        location,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::declared::Declared;

    fn parse(src: &str) -> Result<Option<Annotation>, ParseFailure> {
        let d = Declared::new(&[]);
        let f = Factory::new(&d);
        AnnotationParser::new(&f).parse(src, Range::new(10, 10 + src.len()), 1)
    }

    fn show(src: &str) -> String {
        match parse(src) {
            Ok(None) => "none".to_string(),
            Err(ParseFailure::Runtime) => "runtime".to_string(),
            Err(ParseFailure::Syntax(e)) => format!(
                "error {} {}-{}",
                e.message, e.location.start, e.location.end
            ),
            Ok(Some(a)) => match a.kind {
                AnnotationKind::VarType { name, ty } => format!("var {name}: {ty}"),
                AnnotationKind::MethodType { name, ty } => format!("method {name}: {ty}"),
                AnnotationKind::ConstType { name, ty } => format!("const {name}: {ty}"),
                AnnotationKind::IvarType { name, ty } => format!("ivar {name}: {ty}"),
                AnnotationKind::Dynamic(ns) => format!(
                    "dynamic {}",
                    ns.iter()
                        .map(|n| format!("{}:{:?}", n.name, n.kind))
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
                AnnotationKind::Implements(m) => format!("implements {} {:?}", m.name, m.args),
                k => k.class_name().to_string(),
            },
        }
    }

    #[test]
    fn named_annotations() {
        assert_eq!(show("@type var x: Integer"), "var x: Integer");
        assert_eq!(
            show("foo @type var x_1 :Array[String]"),
            "var x_1: Array[String]"
        );
        assert_eq!(
            show("@type method foo: (Integer) -> void"),
            "method foo: (Integer) -> void"
        );
        assert_eq!(
            show("@type const ::Foo::Bar: String"),
            "const ::Foo::Bar: String"
        );
        assert_eq!(show("@type ivar @x: String?"), "ivar @x: (String | nil)");
        assert_eq!(show("@type self: instance"), "SelfType");
        assert_eq!(show("@type break: nil"), "BreakType");
        assert_eq!(show("@type foo"), "none");
    }

    #[test]
    fn errors_carry_the_range_of_the_type() {
        assert_eq!(
            show("@type var x: Array["),
            "error Syntax error caused by token `pEOF` 23-29"
        );
        assert_eq!(
            show("@type var x: Integer foo"),
            "error Failed to parse a type in annotation 23-34"
        );
        assert_eq!(
            show("@type var x:"),
            "error Failed to parse a type in annotation 22-22"
        );
        assert_eq!(show("@type method foo:"), "runtime");
        assert!(
            show("@type method foo: (Integer")
                .starts_with("error Syntax error caused by token `pEOF` 10-")
        );
        // `Foo::` then a space gives the name back to `Foo`, and `: : T` is not a type.
        assert!(
            show("@type const Foo:: : T")
                .starts_with("error Syntax error caused by token `pCOLON`")
        );
    }

    #[test]
    fn dynamic_and_implements() {
        assert_eq!(
            show("@dynamic foo, self.bar, self?.baz"),
            "dynamic foo:Instance bar:Module baz:ModuleInstance"
        );
        assert_eq!(show("@dynamic a,b"), "dynamic a:Instance b:Instance");
        assert_eq!(
            show("@implements Foo::Bar[A, B]"),
            "implements Foo::Bar [\"A\", \"B\"]"
        );
        assert_eq!(show("@implements Foo"), "implements Foo []");
        assert_eq!(show("@implements Foo x"), "none");
    }
}
