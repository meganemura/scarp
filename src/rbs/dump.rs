//! A plain text form of the tree, one declaration per line, that
//! `test/support/rbs_dump.rb` also prints from the rbs gem. Comparing the two
//! shows where the official crate and the gem read a file differently.

use super::ast::*;
use crate::source::LineIndex;

pub struct Dumper<'a> {
    pub idx: &'a LineIndex,
    pub out: String,
}

/// Quotes as Ruby's `String#inspect` does for the characters signatures hold.
fn q(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            '\x1b' => o.push_str("\\e"),
            c if (c as u32) < 0x20 || c == '\x7f' => o.push_str(&format!("\\x{:02X}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

impl<'a> Dumper<'a> {
    fn l(&self, l: Loc) -> String {
        format!(
            "@{}-{}",
            self.idx.char_pos(l.start),
            self.idx.char_pos(l.end)
        )
    }

    fn lit(&self, l: &Literal) -> String {
        match l {
            Literal::Integer(s) => format!("(int {})", s.replace('_', "").trim_start_matches('+')),
            Literal::String(s) => format!("(str {})", q(s)),
            Literal::Symbol(s) => format!("(sym {})", q(s)),
            Literal::Bool(b) => format!("(bool {})", b),
        }
    }

    fn tys(&self, ts: &[Type]) -> String {
        ts.iter().map(|t| self.ty(t)).collect::<Vec<_>>().join(" ")
    }

    pub fn ty(&self, t: &Type) -> String {
        let body = match &t.kind {
            TypeKind::Bool => "bool".to_string(),
            TypeKind::Bot => "bot".to_string(),
            TypeKind::Class => "class".to_string(),
            TypeKind::Instance => "instance".to_string(),
            TypeKind::Nil => "nil".to_string(),
            TypeKind::SelfType => "self".to_string(),
            TypeKind::Top => "top".to_string(),
            TypeKind::Void => "void".to_string(),
            TypeKind::Any { todo } => {
                if *todo {
                    "__todo__".to_string()
                } else {
                    "untyped".to_string()
                }
            }
            TypeKind::Literal(l) => format!("(lit {})", self.lit(l)),
            TypeKind::Variable(v) => format!("(var {})", v),
            TypeKind::ClassInstance { name, args } => {
                format!("(inst {} [{}])", name.to_s(), self.tys(args))
            }
            TypeKind::Interface { name, args } => {
                format!("(iface {} [{}])", name.to_s(), self.tys(args))
            }
            TypeKind::Alias { name, args } => {
                format!("(alias {} [{}])", name.to_s(), self.tys(args))
            }
            TypeKind::ClassSingleton { name, args } => {
                format!("(singleton {} [{}])", name.to_s(), self.tys(args))
            }
            TypeKind::Tuple(ts) => format!("(tuple {})", self.tys(ts)),
            TypeKind::Union(ts) => format!("(union {})", self.tys(ts)),
            TypeKind::Intersection(ts) => format!("(inter {})", self.tys(ts)),
            TypeKind::Optional(t) => format!("(opt {})", self.ty(t)),
            TypeKind::Record(fs) => {
                let v: Vec<String> = fs
                    .iter()
                    .map(|(k, f)| format!("({} {} {})", self.lit(k), f.required, self.ty(&f.ty)))
                    .collect();
                format!("(record {})", v.join(" "))
            }
            TypeKind::Proc {
                func,
                block,
                self_type,
            } => format!(
                "(proc {} {} {})",
                self.func(func),
                block.as_ref().map_or("-".to_string(), |b| self.block(b)),
                self_type.as_ref().map_or("-".to_string(), |t| self.ty(t))
            ),
        };
        format!("{}{}", body, self.l(t.loc))
    }

    fn param(&self, p: &Param) -> String {
        format!(
            "(param {} {})",
            self.ty(&p.ty),
            p.name.as_deref().unwrap_or("-")
        )
    }

    fn params(&self, ps: &[Param]) -> String {
        ps.iter()
            .map(|p| self.param(p))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn kws(&self, ks: &[(String, Param)]) -> String {
        ks.iter()
            .map(|(k, p)| format!("({} {})", k, self.param(p)))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn func(&self, f: &Function) -> String {
        match f {
            Function::Typed { params, ret, .. } => format!(
                "(fn (req {}) (opt {}) (rest {}) (trail {}) (reqkw {}) (optkw {}) (restkw {}) -> {})",
                self.params(&params.required),
                self.params(&params.optional),
                params
                    .rest
                    .as_ref()
                    .map_or("-".to_string(), |p| self.param(p)),
                self.params(&params.trailing),
                self.kws(&params.required_keywords),
                self.kws(&params.optional_keywords),
                params
                    .rest_keywords
                    .as_ref()
                    .map_or("-".to_string(), |p| self.param(p)),
                self.ty(ret)
            ),
            Function::Untyped { ret, .. } => format!("(untyped-fn -> {})", self.ty(ret)),
        }
    }

    fn block(&self, b: &Block) -> String {
        format!(
            "(block {} {} {})",
            b.required,
            self.func(&b.func),
            b.self_type.as_ref().map_or("-".to_string(), |t| self.ty(t))
        )
    }

    fn type_params(&self, ps: &[TypeParam]) -> String {
        let v: Vec<String> = ps
            .iter()
            .map(|p| {
                format!(
                    "({} {:?} {} {} {} {})",
                    p.name,
                    p.variance,
                    p.unchecked,
                    p.upper_bound
                        .as_ref()
                        .map_or("-".to_string(), |t| self.ty(t)),
                    p.lower_bound
                        .as_ref()
                        .map_or("-".to_string(), |t| self.ty(t)),
                    p.default_type
                        .as_ref()
                        .map_or("-".to_string(), |t| self.ty(t))
                )
            })
            .collect();
        format!("[{}]", v.join(" "))
    }

    fn method_type(&self, m: &MethodType) -> String {
        format!(
            "(mt {} {} {}){}",
            self.type_params(&m.type_params),
            self.func(&m.func),
            m.block.as_ref().map_or("-".to_string(), |b| self.block(b)),
            self.l(m.loc)
        )
    }

    fn anns(&self, a: &[Annotation]) -> String {
        format!(
            "[{}]",
            a.iter().map(|a| q(&a.string)).collect::<Vec<_>>().join(" ")
        )
    }

    fn comment(&self, c: &Option<Box<Comment>>) -> String {
        c.as_ref().map_or("-".to_string(), |c| q(&c.string))
    }

    fn member(&self, m: &Member, depth: usize) -> String {
        let ind = "  ".repeat(depth);
        match m {
            Member::MethodDefinition {
                name,
                kind,
                overloads,
                annotations,
                comment,
                overloading,
                visibility,
                loc,
                ..
            } => {
                let ov: Vec<String> = overloads
                    .iter()
                    .map(|o| {
                        format!(
                            "({} {})",
                            self.anns(&o.annotations),
                            self.method_type(&o.method_type)
                        )
                    })
                    .collect();
                format!(
                    "{}(def {} {:?} {:?} {} {} {} [{}]){}",
                    ind,
                    name,
                    kind,
                    visibility,
                    overloading,
                    self.anns(annotations),
                    self.comment(comment),
                    ov.join(" "),
                    self.l(*loc)
                )
            }
            Member::InstanceVariable {
                name,
                ty,
                comment,
                loc,
            } => format!(
                "{}(ivar {} {} {}){}",
                ind,
                name,
                self.ty(ty),
                self.comment(comment),
                self.l(*loc)
            ),
            Member::ClassInstanceVariable {
                name,
                ty,
                comment,
                loc,
            } => format!(
                "{}(civar {} {} {}){}",
                ind,
                name,
                self.ty(ty),
                self.comment(comment),
                self.l(*loc)
            ),
            Member::ClassVariable {
                name,
                ty,
                comment,
                loc,
            } => format!(
                "{}(cvar {} {} {}){}",
                ind,
                name,
                self.ty(ty),
                self.comment(comment),
                self.l(*loc)
            ),
            Member::Mixin {
                kind,
                name,
                args,
                annotations,
                comment,
                loc,
                ..
            } => {
                format!(
                    "{}({:?} {} [{}] {} {}){}",
                    ind,
                    kind,
                    name.to_s(),
                    self.tys(args),
                    self.anns(annotations),
                    self.comment(comment),
                    self.l(*loc)
                )
            }
            Member::Attribute {
                attr,
                name,
                ty,
                ivar_name,
                kind,
                annotations,
                comment,
                visibility,
                loc,
            } => {
                let iv = match ivar_name {
                    IvarName::Unspecified => "-".to_string(),
                    IvarName::Empty => "false".to_string(),
                    IvarName::Name(n) => n.clone(),
                };
                format!(
                    "{}(attr {:?} {} {} {} {:?} {:?} {} {}){}",
                    ind,
                    attr,
                    name,
                    self.ty(ty),
                    iv,
                    kind,
                    visibility,
                    self.anns(annotations),
                    self.comment(comment),
                    self.l(*loc)
                )
            }
            Member::Public(l) => format!("{}(public){}", ind, self.l(*l)),
            Member::Private(l) => format!("{}(private){}", ind, self.l(*l)),
            Member::Alias {
                new_name,
                old_name,
                kind,
                annotations,
                comment,
                loc,
            } => {
                format!(
                    "{}(alias {} {} {:?} {} {}){}",
                    ind,
                    new_name,
                    old_name,
                    kind,
                    self.anns(annotations),
                    self.comment(comment),
                    self.l(*loc)
                )
            }
            Member::Decl(d) => self.decl(d, depth),
        }
    }

    fn members(&self, ms: &[Member], depth: usize) -> String {
        ms.iter()
            .map(|m| format!("\n{}", self.member(m, depth)))
            .collect()
    }

    pub fn decl(&self, d: &Decl, depth: usize) -> String {
        let ind = "  ".repeat(depth);
        match d {
            Decl::Class {
                name,
                type_params,
                super_class,
                members,
                annotations,
                comment,
                loc,
                ..
            } => format!(
                "{}(class {} {} {} {} {}){}{}",
                ind,
                name.to_s(),
                self.type_params(type_params),
                super_class.as_ref().map_or("-".to_string(), |s| format!(
                    "({} [{}])",
                    s.name.to_s(),
                    self.tys(&s.args)
                )),
                self.anns(annotations),
                self.comment(comment),
                self.l(*loc),
                self.members(members, depth + 1)
            ),
            Decl::Module {
                name,
                type_params,
                self_types,
                members,
                annotations,
                comment,
                loc,
                ..
            } => format!(
                "{}(module {} {} [{}] {} {}){}{}",
                ind,
                name.to_s(),
                self.type_params(type_params),
                self_types
                    .iter()
                    .map(|s| {
                        if s.singleton {
                            format!("(singleton {}){}", s.name.to_s(), self.l(s.loc))
                        } else {
                            format!("({} [{}])", s.name.to_s(), self.tys(&s.args))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
                self.anns(annotations),
                self.comment(comment),
                self.l(*loc),
                self.members(members, depth + 1)
            ),
            Decl::Interface {
                name,
                type_params,
                members,
                annotations,
                comment,
                loc,
                ..
            } => format!(
                "{}(interface {} {} {} {}){}{}",
                ind,
                name.to_s(),
                self.type_params(type_params),
                self.anns(annotations),
                self.comment(comment),
                self.l(*loc),
                self.members(members, depth + 1)
            ),
            Decl::TypeAlias {
                name,
                type_params,
                ty,
                annotations,
                comment,
                loc,
                ..
            } => {
                format!(
                    "{}(type {} {} {} {} {}){}",
                    ind,
                    name.to_s(),
                    self.type_params(type_params),
                    self.ty(ty),
                    self.anns(annotations),
                    self.comment(comment),
                    self.l(*loc)
                )
            }
            Decl::Constant {
                name,
                ty,
                annotations,
                comment,
                loc,
            } => format!(
                "{}(const {} {} {} {}){}",
                ind,
                name.to_s(),
                self.ty(ty),
                self.anns(annotations),
                self.comment(comment),
                self.l(*loc)
            ),
            Decl::Global {
                name,
                ty,
                annotations,
                comment,
                loc,
            } => format!(
                "{}(global {} {} {} {}){}",
                ind,
                name,
                self.ty(ty),
                self.anns(annotations),
                self.comment(comment),
                self.l(*loc)
            ),
            Decl::ClassAlias {
                new_name,
                old_name,
                annotations,
                comment,
                loc,
                ..
            } => {
                format!(
                    "{}(class-alias {} {} {} {}){}",
                    ind,
                    new_name.to_s(),
                    old_name.to_s(),
                    self.anns(annotations),
                    self.comment(comment),
                    self.l(*loc)
                )
            }
            Decl::ModuleAlias {
                new_name,
                old_name,
                annotations,
                comment,
                loc,
                ..
            } => {
                format!(
                    "{}(module-alias {} {} {} {}){}",
                    ind,
                    new_name.to_s(),
                    old_name.to_s(),
                    self.anns(annotations),
                    self.comment(comment),
                    self.l(*loc)
                )
            }
        }
    }

    pub fn signature(&mut self, s: &Signature) {
        if let Some(value) = s.resolve_type_names {
            self.out
                .push_str(&format!("(resolve-type-names {value})\n"));
        }
        for u in &s.uses {
            let v: Vec<String> = u
                .iter()
                .map(|c| match c {
                    UseClause::Single {
                        type_name,
                        new_name,
                    } => format!(
                        "({} {})",
                        type_name.to_s(),
                        new_name.as_deref().unwrap_or("-")
                    ),
                    UseClause::Wildcard { namespace } => format!(
                        "({}{}*)",
                        if namespace.0 { "::" } else { "" },
                        namespace
                            .1
                            .iter()
                            .map(|p| format!("{}::", p))
                            .collect::<String>()
                    ),
                })
                .collect();
            self.out.push_str(&format!("(use {})\n", v.join(" ")));
        }
        for d in &s.decls {
            self.out.push_str(&self.decl(d, 0));
            self.out.push('\n');
        }
    }
}

pub fn dump(src: &str, s: &Signature) -> String {
    let idx = LineIndex::new(src);
    let mut d = Dumper {
        idx: &idx,
        out: String::new(),
    };
    d.signature(s);
    d.out
}

/// A parse error, as `test/support/rbs_dump.rb` prints the gem's.
pub fn dump_error(src: &str, e: &super::convert::ParseError) -> String {
    let idx = LineIndex::new(src);
    format!(
        "(error {} {})@{}-{}\n",
        q(&e.message),
        e.token_type,
        idx.char_pos(e.token.start),
        idx.char_pos(e.token.end)
    )
}
