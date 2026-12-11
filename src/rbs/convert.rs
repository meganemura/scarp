//! Reads RBS through the official parser (the `ruby-rbs` crate) and copies
//! its tree into scarp's own `ast`, which owns its strings and outlives the
//! parser. The crate stops short in two places, and this module fills them:
//! a parse error comes with the token it stopped at, and an attribute's
//! instance variable name is read back from the source.

use super::ast::subst_var;
use super::ast::*;
use ruby_rbs::node::{self as n, Node};
use ruby_rbs_sys::bindings as sys;

#[derive(Clone, Debug, PartialEq)]
pub struct ParseError {
    pub message: String,
    /// The token the parser stopped at, as byte offsets, and its type name.
    pub token: Loc,
    pub token_type: String,
}

thread_local! {
    /// The file every range of the current parse belongs to. The crate's
    /// ranges carry no buffer, and threading the id through every
    /// conversion would touch each of them for one constant.
    static FILE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn loc(r: n::RBSLocationRange) -> Loc {
    Loc {
        start: r.start() as usize,
        end: r.end() as usize,
        file: FILE.with(|f| f.get()),
    }
}

struct Conv<'s> {
    src: &'s str,
}

fn sym(s: n::SymbolNode) -> String {
    s.as_str().to_string()
}

fn type_name(t: n::TypeNameNode) -> TypeName {
    let ns = t.namespace();
    let path = ns
        .path()
        .iter()
        .map(|p| match p {
            Node::Symbol(s) => sym(s),
            _ => unreachable!("a namespace path holds symbols"),
        })
        .collect();
    crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
        absolute: ns.absolute(),
        path,
        name: sym(t.name()),
    })
}

impl<'s> Conv<'s> {
    fn annotations(&self, l: n::NodeList) -> Vec<Annotation> {
        l.iter()
            .map(|a| match a {
                Node::Annotation(a) => Annotation {
                    string: a.string().as_str().to_string(),
                    loc: loc(a.location()),
                },
                _ => unreachable!(),
            })
            .collect()
    }

    fn comment(&self, c: Option<n::CommentNode>) -> Option<Box<Comment>> {
        c.map(|c| Box::new(Comment {
            string: c.string().as_str().into(),
            loc: loc(c.location()),
        }))
    }

    fn types(&self, l: n::NodeList) -> Vec<Type> {
        l.iter().map(|t| self.ty(t)).collect()
    }

    fn literal(&self, node: Node) -> Literal {
        match node {
            Node::Integer(i) => Literal::Integer(i.string_representation().as_str().to_string()),
            Node::String(s) => Literal::String(s.string().as_str().to_string()),
            Node::Symbol(s) => Literal::Symbol(sym(s)),
            Node::Bool(b) => Literal::Bool(b.value()),
            _ => unreachable!("not a literal"),
        }
    }

    fn param(&self, node: Node) -> Param {
        match node {
            Node::FunctionParam(p) => Param {
                ty: self.ty(p.type_()),
                name: p.name().map(sym),
                loc: loc(p.location()),
            },
            _ => unreachable!(),
        }
    }

    fn keywords(&self, h: n::RBSHash) -> Vec<(String, Param)> {
        h.iter()
            .map(|(k, v)| {
                let key = match k {
                    Node::Symbol(s) => sym(s),
                    _ => unreachable!(),
                };
                (key, self.param(v))
            })
            .collect()
    }

    fn function(&self, node: Node) -> Function {
        match node {
            Node::FunctionType(f) => Function::Typed {
                params: Box::new(Params {
                    required: f
                        .required_positionals()
                        .iter()
                        .map(|p| self.param(p))
                        .collect(),
                    optional: f
                        .optional_positionals()
                        .iter()
                        .map(|p| self.param(p))
                        .collect(),
                    rest: f.rest_positionals().map(|p| Box::new(self.param(p))),
                    trailing: f
                        .trailing_positionals()
                        .iter()
                        .map(|p| self.param(p))
                        .collect(),
                    required_keywords: self.keywords(f.required_keywords()),
                    optional_keywords: self.keywords(f.optional_keywords()),
                    rest_keywords: f.rest_keywords().map(|p| Box::new(self.param(p))),
                    forwarding: false,
                }),
                ret: Box::new(self.ty(f.return_type())),
                loc: loc(f.location()),
            },
            Node::UntypedFunctionType(f) => Function::Untyped {
                ret: Box::new(self.ty(f.return_type())),
                loc: loc(f.location()),
            },
            _ => unreachable!("not a function"),
        }
    }

    fn block(&self, b: n::BlockTypeNode) -> Block {
        Block {
            func: self.function(b.type_()),
            required: b.required(),
            self_type: b.self_type().map(|t| self.ty(t)),
            loc: loc(b.location()),
        }
    }

    fn ty(&self, node: Node) -> Type {
        let (kind, l) = match node {
            Node::BoolType(t) => (TypeKind::Bool, t.location()),
            Node::BottomType(t) => (TypeKind::Bot, t.location()),
            Node::ClassType(t) => (TypeKind::Class, t.location()),
            Node::InstanceType(t) => (TypeKind::Instance, t.location()),
            Node::NilType(t) => (TypeKind::Nil, t.location()),
            Node::SelfType(t) => (TypeKind::SelfType, t.location()),
            Node::TopType(t) => (TypeKind::Top, t.location()),
            Node::VoidType(t) => (TypeKind::Void, t.location()),
            Node::AnyType(t) => (TypeKind::Any { todo: t.todo() }, t.location()),
            Node::LiteralType(t) => (TypeKind::Literal(self.literal(t.literal())), t.location()),
            Node::VariableType(t) => (TypeKind::Variable(sym(t.name())), t.location()),
            Node::ClassInstanceType(t) => (
                TypeKind::ClassInstance {
                    name: type_name(t.name()),
                    args: self.types(t.args()),
                },
                t.location(),
            ),
            Node::InterfaceType(t) => (
                TypeKind::Interface {
                    name: type_name(t.name()),
                    args: self.types(t.args()),
                },
                t.location(),
            ),
            Node::AliasType(t) => (
                TypeKind::Alias {
                    name: type_name(t.name()),
                    args: self.types(t.args()),
                },
                t.location(),
            ),
            Node::ClassSingletonType(t) => (
                TypeKind::ClassSingleton {
                    name: type_name(t.name()),
                    args: self.types(t.args()),
                },
                t.location(),
            ),
            Node::TupleType(t) => (TypeKind::Tuple(self.types(t.types())), t.location()),
            Node::UnionType(t) => (TypeKind::Union(self.types(t.types())), t.location()),
            Node::IntersectionType(t) => {
                (TypeKind::Intersection(self.types(t.types())), t.location())
            }
            Node::OptionalType(t) => (
                TypeKind::Optional(Box::new(self.ty(t.type_()))),
                t.location(),
            ),
            Node::RecordType(t) => {
                let fields = t
                    .all_fields()
                    .iter()
                    .map(|(k, v)| {
                        let f = match v {
                            Node::RecordFieldType(f) => RecordField {
                                ty: self.ty(f.type_()),
                                required: f.required(),
                            },
                            _ => unreachable!(),
                        };
                        (self.literal(k), f)
                    })
                    .collect();
                (TypeKind::Record(fields), t.location())
            }
            Node::ProcType(t) => (
                TypeKind::Proc {
                    func: Box::new(self.function(t.type_())),
                    block: t.block().map(|b| Box::new(self.block(b))),
                    self_type: t.self_type().map(|s| Box::new(self.ty(s))),
                },
                t.location(),
            ),
            _ => unreachable!("not a type"),
        };
        Type { kind, loc: loc(l) }
    }

    /// The gem's Ruby layer runs `TypeParam.resolve_variables` on the type
    /// parameters of a class, module, interface, type alias, and method
    /// type, so a bound that names a later parameter is a variable. The C
    /// parser alone leaves it a class name, and so does the crate.
    fn type_params(&self, l: n::NodeList) -> Vec<TypeParam> {
        let mut params = self.type_params0(l);
        let vars: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        for p in params.iter_mut() {
            for t in [&mut p.upper_bound, &mut p.lower_bound, &mut p.default_type]
                .into_iter()
                .flatten()
            {
                subst_var(&vars, t);
            }
        }
        params
    }

    fn type_params0(&self, l: n::NodeList) -> Vec<TypeParam> {
        l.iter()
            .map(|p| match p {
                Node::TypeParam(p) => TypeParam {
                    name: sym(p.name()),
                    variance: match p.variance() {
                        n::TypeParamVariance::Invariant => Variance::Invariant,
                        n::TypeParamVariance::Covariant => Variance::Covariant,
                        n::TypeParamVariance::Contravariant => Variance::Contravariant,
                    },
                    unchecked: p.unchecked(),
                    upper_bound: p.upper_bound().map(|t| self.ty(t)),
                    lower_bound: p.lower_bound().map(|t| self.ty(t)),
                    default_type: p.default_type().map(|t| self.ty(t)),
                    loc: loc(p.location()),
                },
                _ => unreachable!(),
            })
            .collect()
    }

    fn method_type(&self, node: Node) -> MethodType {
        match node {
            Node::MethodType(m) => MethodType {
                type_params: self.type_params(m.type_params()),
                func: self.function(m.type_()),
                block: m.block().map(|b| Box::new(self.block(b))),
                loc: loc(m.location()),
            },
            _ => unreachable!(),
        }
    }

    fn attr_visibility(v: n::AttributeVisibility) -> Visibility {
        match v {
            n::AttributeVisibility::Unspecified => Visibility::Unspecified,
            n::AttributeVisibility::Public => Visibility::Public,
            n::AttributeVisibility::Private => Visibility::Private,
        }
    }

    fn attr_kind(k: n::AttributeKind) -> MethodKind {
        match k {
            n::AttributeKind::Instance => MethodKind::Instance,
            n::AttributeKind::Singleton => MethodKind::Singleton,
        }
    }

    fn ivar_name(&self, i: n::AttrIvarName, l: Option<n::RBSLocationRange>) -> IvarName {
        match i {
            n::AttrIvarName::Unspecified => IvarName::Unspecified,
            n::AttrIvarName::Empty => IvarName::Empty,
            // The crate hands out a constant id with no way to read it, so
            // the name comes from the source at its location.
            n::AttrIvarName::Name(_) => {
                let l = loc(l.expect("a named ivar has a location"));
                IvarName::Name(self.src[l.start..l.end].to_string())
            }
        }
    }

    fn mixin(
        &self,
        kind: MixinKind,
        name: n::TypeNameNode,
        args: n::NodeList,
        anns: n::NodeList,
        c: Option<n::CommentNode>,
        l: Loc,
        name_loc: Loc,
    ) -> Member {
        Member::Mixin {
            kind,
            name: type_name(name),
            args: self.types(args),
            annotations: self.annotations(anns),
            comment: self.comment(c),
            loc: l,
            name_loc,
        }
    }

    fn member(&self, node: Node) -> Member {
        match node {
            Node::MethodDefinition(m) => Member::MethodDefinition {
                name: sym(m.name()),
                kind: match m.kind() {
                    n::MethodDefinitionKind::Instance => MethodKind::Instance,
                    n::MethodDefinitionKind::Singleton => MethodKind::Singleton,
                    n::MethodDefinitionKind::SingletonInstance => MethodKind::SingletonInstance,
                },
                overloads: m
                    .overloads()
                    .iter()
                    .map(|o| match o {
                        Node::MethodDefinitionOverload(o) => Overload {
                            annotations: self.annotations(o.annotations()),
                            method_type: std::sync::Arc::new(self.method_type(o.method_type())),
                        },
                        _ => unreachable!(),
                    })
                    .collect(),
                annotations: self.annotations(m.annotations()),
                comment: self.comment(m.comment()),
                overloading: m.overloading(),
                visibility: match m.visibility() {
                    n::MethodDefinitionVisibility::Unspecified => Visibility::Unspecified,
                    n::MethodDefinitionVisibility::Public => Visibility::Public,
                    n::MethodDefinitionVisibility::Private => Visibility::Private,
                },
                loc: loc(m.location()),
                name_loc: loc(m.name_location()),
            },
            Node::InstanceVariable(v) => Member::InstanceVariable {
                name: sym(v.name()),
                ty: self.ty(v.type_()),
                comment: self.comment(v.comment()),
                loc: loc(v.location()),
            },
            Node::ClassInstanceVariable(v) => Member::ClassInstanceVariable {
                name: sym(v.name()),
                ty: self.ty(v.type_()),
                comment: self.comment(v.comment()),
                loc: loc(v.location()),
            },
            Node::ClassVariable(v) => Member::ClassVariable {
                name: sym(v.name()),
                ty: self.ty(v.type_()),
                comment: self.comment(v.comment()),
                loc: loc(v.location()),
            },
            Node::Include(m) => self.mixin(
                MixinKind::Include,
                m.name(),
                m.args(),
                m.annotations(),
                m.comment(),
                loc(m.location()),
                loc(m.name_location()),
            ),
            Node::Extend(m) => self.mixin(
                MixinKind::Extend,
                m.name(),
                m.args(),
                m.annotations(),
                m.comment(),
                loc(m.location()),
                loc(m.name_location()),
            ),
            Node::Prepend(m) => self.mixin(
                MixinKind::Prepend,
                m.name(),
                m.args(),
                m.annotations(),
                m.comment(),
                loc(m.location()),
                loc(m.name_location()),
            ),
            Node::AttrReader(a) => Member::Attribute {
                attr: AttrKind::Reader,
                name: sym(a.name()),
                ty: Box::new(self.ty(a.type_())),
                ivar_name: self.ivar_name(a.ivar_name(), a.ivar_name_location()),
                kind: Self::attr_kind(a.kind()),
                annotations: self.annotations(a.annotations()),
                comment: self.comment(a.comment()),
                visibility: Self::attr_visibility(a.visibility()),
                loc: loc(a.location()),
            },
            Node::AttrWriter(a) => Member::Attribute {
                attr: AttrKind::Writer,
                name: sym(a.name()),
                ty: Box::new(self.ty(a.type_())),
                ivar_name: self.ivar_name(a.ivar_name(), a.ivar_name_location()),
                kind: Self::attr_kind(a.kind()),
                annotations: self.annotations(a.annotations()),
                comment: self.comment(a.comment()),
                visibility: Self::attr_visibility(a.visibility()),
                loc: loc(a.location()),
            },
            Node::AttrAccessor(a) => Member::Attribute {
                attr: AttrKind::Accessor,
                name: sym(a.name()),
                ty: Box::new(self.ty(a.type_())),
                ivar_name: self.ivar_name(a.ivar_name(), a.ivar_name_location()),
                kind: Self::attr_kind(a.kind()),
                annotations: self.annotations(a.annotations()),
                comment: self.comment(a.comment()),
                visibility: Self::attr_visibility(a.visibility()),
                loc: loc(a.location()),
            },
            Node::Public(p) => Member::Public(loc(p.location())),
            Node::Private(p) => Member::Private(loc(p.location())),
            Node::Alias(a) => Member::Alias {
                new_name: sym(a.new_name()),
                old_name: sym(a.old_name()),
                kind: match a.kind() {
                    n::AliasKind::Instance => MethodKind::Instance,
                    n::AliasKind::Singleton => MethodKind::Singleton,
                },
                annotations: self.annotations(a.annotations()),
                comment: self.comment(a.comment()),
                loc: loc(a.location()),
            },
            other => Member::Decl(std::sync::Arc::new(self.decl(other))),
        }
    }

    fn members(&self, l: n::NodeList) -> Vec<Member> {
        l.iter().map(|m| self.member(m)).collect()
    }

    fn decl(&self, node: Node) -> Decl {
        match node {
            Node::Class(c) => Decl::Class {
                name: type_name(c.name()),
                type_params: self.type_params(c.type_params()),
                super_class: c.super_class().map(|s| Super {
                    name: type_name(s.name()),
                    args: self.types(s.args()),
                    loc: loc(s.location()),
                }),
                members: self.members(c.members()),
                annotations: self.annotations(c.annotations()),
                comment: self.comment(c.comment()),
                loc: loc(c.location()),
                name_loc: loc(c.name_location()),
            },
            Node::Module(m) => Decl::Module {
                name: type_name(m.name()),
                type_params: self.type_params(m.type_params()),
                self_types: m
                    .self_types()
                    .iter()
                    .map(|s| match s {
                        Node::ModuleSelf(s) => ModuleSelf {
                            name: type_name(s.name()),
                            args: self.types(s.args()),
                            loc: loc(s.location()),
                        },
                        _ => unreachable!(),
                    })
                    .collect(),
                members: self.members(m.members()),
                annotations: self.annotations(m.annotations()),
                comment: self.comment(m.comment()),
                loc: loc(m.location()),
                name_loc: loc(m.name_location()),
            },
            Node::Interface(i) => Decl::Interface {
                name: type_name(i.name()),
                type_params: self.type_params(i.type_params()),
                members: self.members(i.members()),
                annotations: self.annotations(i.annotations()),
                comment: self.comment(i.comment()),
                loc: loc(i.location()),
                name_loc: loc(i.name_location()),
            },
            Node::TypeAlias(t) => Decl::TypeAlias {
                name: type_name(t.name()),
                type_params: self.type_params(t.type_params()),
                ty: self.ty(t.type_()),
                annotations: self.annotations(t.annotations()),
                comment: self.comment(t.comment()),
                loc: loc(t.location()),
                name_loc: loc(t.name_location()),
            },
            Node::Constant(c) => Decl::Constant {
                name: type_name(c.name()),
                ty: self.ty(c.type_()),
                annotations: self.annotations(c.annotations()),
                comment: self.comment(c.comment()),
                loc: loc(c.location()),
            },
            Node::Global(g) => Decl::Global {
                name: sym(g.name()),
                ty: self.ty(g.type_()),
                annotations: self.annotations(g.annotations()),
                comment: self.comment(g.comment()),
                loc: loc(g.location()),
            },
            Node::ClassAlias(a) => Decl::ClassAlias {
                new_name: type_name(a.new_name()),
                old_name: type_name(a.old_name()),
                annotations: self.annotations(a.annotations()),
                comment: self.comment(a.comment()),
                loc: loc(a.location()),
                new_name_loc: loc(a.new_name_location()),
                old_name_loc: loc(a.old_name_location()),
            },
            Node::ModuleAlias(a) => Decl::ModuleAlias {
                new_name: type_name(a.new_name()),
                old_name: type_name(a.old_name()),
                annotations: self.annotations(a.annotations()),
                comment: self.comment(a.comment()),
                loc: loc(a.location()),
                new_name_loc: loc(a.new_name_location()),
                old_name_loc: loc(a.old_name_location()),
            },
            _ => unreachable!("not a declaration"),
        }
    }

    fn use_clauses(&self, l: n::NodeList) -> Vec<UseClause> {
        l.iter()
            .map(|c| match c {
                Node::UseSingleClause(c) => UseClause::Single {
                    type_name: type_name(c.type_name()),
                    new_name: c.new_name().map(sym),
                },
                Node::UseWildcardClause(c) => {
                    let ns = c.namespace();
                    let path = ns
                        .path()
                        .iter()
                        .map(|p| match p {
                            Node::Symbol(s) => sym(s),
                            _ => unreachable!(),
                        })
                        .collect();
                    UseClause::Wildcard {
                        namespace: (ns.absolute(), path),
                    }
                }
                _ => unreachable!(),
            })
            .collect()
    }
}

/// Parses one RBS file.
/// Parses a file whose ranges belong to the loaded file `file`.
pub fn parse_signature_in(src: &str, file: u32) -> Result<Signature, ParseError> {
    let previous = FILE.with(|f| f.replace(file));
    let r = parse_signature(src);
    FILE.with(|f| f.set(previous));
    r
}

pub fn parse_signature(src: &str) -> Result<Signature, ParseError> {
    // The gem reads the magic comment in Ruby (`Parser.magic_comment`) and starts the C
    // parser after it, so the comment is no declaration's comment. The crate parses whole
    // texts only; blanking the comment keeps every byte offset where the gem has it.
    let resolve_type_names = magic_comment(src);
    let blanked;
    let src = match resolve_type_names {
        Some((_, end)) => {
            blanked = src
                .char_indices()
                .map(|(i, c)| if i < end && c != '\n' { ' ' } else { c })
                .collect::<String>();
            blanked.as_str()
        }
        None => src,
    };
    let resolve_type_names = resolve_type_names.map(|(value, _)| value);
    match n::parse(src) {
        Ok(sig) => {
            let c = Conv { src };
            let uses = sig
                .directives()
                .iter()
                .map(|d| match d {
                    Node::Use(u) => c.use_clauses(u.clauses()),
                    _ => unreachable!(),
                })
                .collect();
            let decls = sig.declarations().iter().map(|d| c.decl(d)).collect();
            Ok(Signature {
                uses,
                decls,
                resolve_type_names,
            })
        }
        Err(message) => Err(error_token(src).unwrap_or(ParseError {
            message,
            token: Loc::default(),
            token_type: String::new(),
        })),
    }
}

/// `Parser.magic_comment`: `/\A#\s*resolve-type-names\s*:\s+(true|false)$/` against the
/// text, giving the value and the byte offset where the value ends. Ruby's `\s` takes a
/// newline too, and `$` matches before any newline or at the end.
fn magic_comment(src: &str) -> Option<(bool, usize)> {
    let b = src.as_bytes();
    let space = |c: u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'\x0b');
    let mut i = 0;
    if b.first() != Some(&b'#') {
        return None;
    }
    i += 1;
    while i < b.len() && space(b[i]) {
        i += 1;
    }
    if !src[i..].starts_with("resolve-type-names") {
        return None;
    }
    i += "resolve-type-names".len();
    while i < b.len() && space(b[i]) {
        i += 1;
    }
    if b.get(i) != Some(&b':') {
        return None;
    }
    i += 1;
    let spaces = i;
    while i < b.len() && space(b[i]) {
        i += 1;
    }
    if i == spaces {
        return None;
    }
    // `\s+` gives back what `(true|false)$` needs; a value never starts with a space, so
    // the greedy match is the only one.
    let (value, len) = if src[i..].starts_with("true") {
        (true, 4)
    } else if src[i..].starts_with("false") {
        (false, 5)
    } else {
        return None;
    };
    let end = i + len;
    match b.get(end) {
        None | Some(b'\n') => Some((value, end)),
        _ => None,
    }
}

/// `ruby_rbs::node::parse` reports an error as text alone, and Steep's
/// diagnostic needs the token, so parse again through the C API and read it.
fn error_token(src: &str) -> Option<ParseError> {
    unsafe {
        let start = src.as_ptr().cast::<std::os::raw::c_char>();
        let s = sys::rbs_string_new(start, start.add(src.len()));
        let enc = &sys::rbs_encodings[sys::rbs_encoding_type_t::RBS_ENCODING_UTF_8 as usize]
            as *const sys::rbs_encoding_t;
        let parser = sys::rbs_parser_new(s, enc, 0, src.len() as i32);
        if parser.is_null() {
            return None;
        }
        let mut sig: *mut sys::rbs_signature_t = std::ptr::null_mut();
        let ok = sys::rbs_parse_signature(parser, &mut sig);
        let mut out = None;
        if !ok && !(*parser).error.is_null() {
            let e = &*(*parser).error;
            let message = if e.message.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(e.message)
                    .to_string_lossy()
                    .into_owned()
            };
            let token_type = TOKEN_NAMES
                .get(e.token.type_ as usize)
                .unwrap_or(&"")
                .to_string();
            out = Some(ParseError {
                message,
                token: Loc {
                    start: e.token.range.start.byte_pos as usize,
                    end: e.token.range.end.byte_pos as usize,
                    file: FILE.with(|f| f.get()),
                },
                token_type,
            });
        }
        sys::rbs_parser_free(parser);
        out
    }
}

/// Token type names in the order of `enum RBSTokenType` in the C source the
/// crate vendors. The crate does not bind `rbs_token_type_str`.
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
