//! Reads RBS through the official parser (the `ruby-rbs` crate) and copies
//! its tree into scarp's own `ast`, which owns its strings and outlives the
//! parser. The crate stops short in three places, and this module fills them:
//! a parse error comes with the token it stopped at, and an attribute's
//! instance variable name is read back from the source. The crate's parser is
//! older than the rbs gem 4.3, and `newer_syntax` says how the difference is read.

use super::ast::subst_var;
use super::ast::*;
use super::newer_syntax::{self, Rewrite, SingletonSelf};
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

    /// The text as written, and as the parser read it, where names outside ASCII were
    /// replaced for the parser: a name is then read back from the first.
    static REPLACED: std::cell::RefCell<Option<(String, String)>> =
        const { std::cell::RefCell::new(None) };
    static HAS_REPLACED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The first type name of the text that begins outside ASCII. The parser read letters
    /// there and took it for the name of a type alias; the gem refuses it.
    static REFUSED_NAME: std::cell::RefCell<Option<ParseError>> =
        const { std::cell::RefCell::new(None) };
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
    singleton_selves: &'s [SingletonSelf],
    /// The text the parser read, which the locations of its nodes point into.
    text: &'s str,
    /// Whether a record may repeat a key.
    repeats_key: std::cell::Cell<bool>,
}

fn sym(s: n::SymbolNode) -> String {
    if HAS_REPLACED.with(|h| h.get()) {
        let place = loc(s.location());
        let name = REPLACED.with(|r| {
            let r = r.borrow();
            let (written, read) = r.as_ref()?;
            let at = place.start + read.get(place.start..place.end)?.find(s.as_str())?;
            written.get(at..at + s.as_str().len()).map(str::to_string)
        });
        if let Some(name) = name {
            return name;
        }
    }
    s.as_str().to_string()
}

fn type_name(t: n::TypeNameNode) -> TypeName {
    let ns = t.namespace();
    let expected = if ns.absolute() || ns.path().iter().next().is_some() {
        "expected one of class/module/constant name"
    } else {
        "unexpected token for simple type"
    };
    type_name_expected(t, expected)
}

/// `type_name` where the gem's parser says `expected` of a name that cannot stand there.
fn type_name_expected(t: n::TypeNameNode, expected: &str) -> TypeName {
    let ns = t.namespace();
    let path: Vec<String> = ns
        .path()
        .iter()
        .map(|p| match p {
            Node::Symbol(s) => sym(s),
            _ => unreachable!("a namespace path holds symbols"),
        })
        .collect();
    let place = loc(t.name().location());
    let name = sym(t.name());
    if name.starts_with(|c: char| !c.is_ascii()) {
        REFUSED_NAME.with(|r| {
            let mut r = r.borrow_mut();
            if r.as_ref().is_none_or(|e| place.start < e.token.start) {
                *r = Some(ParseError {
                    message: expected.to_string(),
                    token: place,
                    token_type: "tNONASCIIIDENT".to_string(),
                });
            }
        });
    }
    crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
        absolute: ns.absolute(),
        path,
        name,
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
        c.map(|c| {
            let mut place = loc(c.location());
            let mut string = c.string().as_str().to_string();
            // The crate keeps the carriage return of a line's end in the comment.
            if self.src.as_bytes().get(place.end.wrapping_sub(1)) == Some(&b'\r') {
                place.end -= 1;
                string = string.replace("\r\n", "\n");
            }
            Box::new(Comment {
                string: string.into(),
                loc: place,
            })
        })
    }

    /// The comment of a constant or a global. The crate looks above the declaration, the gem
    /// above its first annotation.
    fn comment_above(
        &self,
        c: Option<n::CommentNode>,
        annotations: &[Annotation],
    ) -> Option<Box<Comment>> {
        let Some(first) = annotations.first() else {
            return self.comment(c);
        };
        let mut below = self.src[..first.loc.start].rfind('\n').map_or(0, |i| i + 1);
        let mut lines: Vec<Loc> = Vec::new();
        while below > 0 {
            let start = self.src[..below - 1].rfind('\n').map_or(0, |i| i + 1);
            let line = self.src[start..below - 1].trim_end_matches('\r');
            let text = line.trim_start();
            if !text.starts_with('#') {
                break;
            }
            let end = start + line.len();
            lines.push(Loc {
                start: end - text.len(),
                end,
                ..first.loc
            });
            below = start;
        }
        lines.reverse();
        let place = Loc {
            start: lines.first()?.start,
            end: lines.last()?.end,
            ..first.loc
        };
        let string: String = lines
            .iter()
            .map(|l| {
                let text = &self.src[l.start + 1..l.end];
                format!("{}\n", text.strip_prefix(' ').unwrap_or(text))
            })
            .collect();
        Some(Box::new(Comment {
            string: string.into(),
            loc: place,
        }))
    }

    fn types(&self, l: n::NodeList) -> Vec<Type> {
        l.iter().map(|t| self.ty(t)).collect()
    }

    fn literal(&self, node: Node) -> Literal {
        // A literal with an escape is read again from the text, for the escapes the crate
        // reads as an older gem.
        let escaped = |r: n::RBSLocationRange| {
            let place = loc(r);
            let text = self.src.get(place.start..place.end)?;
            text.contains('\\').then_some(text)
        };
        match node {
            Node::Integer(i) => Literal::Integer(i.string_representation().as_str().to_string()),
            Node::String(s) => Literal::String(match escaped(s.location()) {
                Some(text) => newer_syntax::unquote(text),
                None => s.string().as_str().to_string(),
            }),
            Node::Symbol(s) => Literal::Symbol(match escaped(s.location()) {
                Some(text) if text.starts_with(':') => newer_syntax::unquote(&text[1..]),
                _ => sym(s),
            }),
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
                            Node::RecordFieldType(f) => {
                                let ty = self.ty(f.type_());
                                // A repeated key keeps its first place and takes the last
                                // type, so the comma after its first type lies between.
                                let key = loc(k.location()).end;
                                if self
                                    .text
                                    .get(key..ty.loc.start)
                                    .is_none_or(|t| t.contains(','))
                                {
                                    self.repeats_key.set(true);
                                }
                                RecordField {
                                    ty,
                                    required: f.required(),
                                }
                            }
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
                        Node::ModuleSelf(s) => {
                            let mut place = loc(s.location());
                            let singleton = self
                                .singleton_selves
                                .iter()
                                .find(|p| p.name_start == place.start);
                            if let Some(p) = singleton {
                                (place.start, place.end) = (p.start, p.end);
                            }
                            ModuleSelf {
                                name: type_name(s.name()),
                                args: self.types(s.args()),
                                singleton: singleton.is_some(),
                                loc: place,
                            }
                        }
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
                name: type_name_expected(t.name(), "expected one of alias name"),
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
                comment: self.comment_above(c.comment(), &self.annotations(c.annotations())),
                loc: loc(c.location()),
            },
            Node::Global(g) => Decl::Global {
                name: sym(g.name()),
                ty: self.ty(g.type_()),
                annotations: self.annotations(g.annotations()),
                comment: self.comment_above(g.comment(), &self.annotations(g.annotations())),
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
                    type_name: type_name_expected(c.type_name(), "use clause is expected"),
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
    let mut text = std::borrow::Cow::Borrowed(src);
    let mut singleton_selves: Vec<SingletonSelf> = Vec::new();
    let mut masked = false;
    loop {
        let error = match n::parse(&text) {
            Ok(sig) => {
                let c = Conv {
                    src,
                    singleton_selves: &singleton_selves,
                    text: &text,
                    repeats_key: std::cell::Cell::new(false),
                };
                if masked {
                    let texts = (src.to_string(), text.to_string());
                    REPLACED.with(|r| *r.borrow_mut() = Some(texts));
                    HAS_REPLACED.with(|h| h.set(true));
                }
                let uses = sig
                    .directives()
                    .iter()
                    .map(|d| match d {
                        Node::Use(u) => c.use_clauses(u.clauses()),
                        _ => unreachable!(),
                    })
                    .collect();
                let decls = sig.declarations().iter().map(|d| c.decl(d)).collect();
                HAS_REPLACED.with(|h| h.set(false));
                REPLACED.with(|r| r.borrow_mut().take());
                if let Some(e) = REFUSED_NAME.with(|r| r.borrow_mut().take()) {
                    return Err(e);
                }
                // A repeated record key leaves its error in the parser and goes on. Reading it
                // takes a second parse, so only a text that may repeat one pays for that.
                if c.repeats_key.get()
                    && let Some(e) = parser_error(&text)
                {
                    return Err(e);
                }
                return Ok(Signature {
                    uses,
                    decls,
                    resolve_type_names,
                });
            }
            Err(message) => parser_error(&text).unwrap_or(ParseError {
                message,
                token: Loc::default(),
                token_type: String::new(),
            }),
        };
        match newer_syntax::rewrite(&text, &error, masked) {
            Rewrite::Text(t, Some(place)) => {
                singleton_selves.push(place);
                text = t.into();
            }
            Rewrite::Text(t, None) => {
                // Two rewrites keep the length: one spells a hexadecimal escape, and then
                // every character outside ASCII stays.
                masked |= t.chars().filter(|c| !c.is_ascii()).count()
                    < text.chars().filter(|c| !c.is_ascii()).count();
                text = t.into();
            }
            Rewrite::Error(mut e) => {
                e.token.file = FILE.with(|f| f.get());
                refused_namespace(src, &mut e);
                // The text as written opens the token with a character outside ASCII.
                let token = &src[e.token.start..];
                if matches!(e.token_type.as_str(), "tLIDENT" | "tULLIDENT")
                    && token
                        .strip_prefix('_')
                        .unwrap_or(token)
                        .starts_with(|c: char| !c.is_ascii())
                {
                    e.token_type = "tNONASCIIIDENT".to_string();
                }
                return Err(e);
            }
        }
    }
}

/// Moves an error at `b` of `あ::b` to `あ`, which the parser read as letters and went past.
fn refused_namespace(src: &str, e: &mut ParseError) {
    if e.message != "expected one of class/module/constant name" {
        return;
    }
    let mut at = e.token.start;
    while let Some(before) = src[..at].strip_suffix("::") {
        let start = before
            .rfind(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_')
            .map_or(0, |i| i + 1);
        if start == before.len() {
            break;
        }
        if before[start..].starts_with(|c: char| !c.is_ascii()) {
            (e.token.start, e.token.end) = (start, before.len());
            e.message = if src[..start].ends_with("::") {
                "expected one of class/module/constant name".to_string()
            } else {
                "unexpected token for simple type".to_string()
            };
        }
        at = start;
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

/// The error the parser holds after `src`, with its token. `ruby_rbs::node::parse` reports an
/// error as text alone, and none where the parser went on, so this parses again through the C
/// API and reads it.
fn parser_error(src: &str) -> Option<ParseError> {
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
        sys::rbs_parse_signature(parser, &mut sig);
        let mut out = None;
        if !(*parser).error.is_null() {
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
