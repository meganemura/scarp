//! Operations on the RBS tree that the environment and definition layers
//! need, ported from the rbs gem 4.3.0 (`types.rb`, `method_type.rb`,
//! `type_name.rb`, `namespace.rb`, `ast/type_param.rb`): name kinds and
//! prefixes, structural equality, `to_s`, `sub`, `map_type`,
//! `map_type_name`, `each_type`, `free_variables`, and the type parameter
//! helpers. They work on `ast` values and know nothing of an environment.
//!
//! Equality here ignores locations, as the gem's `==` does; the derived
//! `PartialEq` of `ast` compares locations too, so it is not used for types.

use super::ast::*;
use super::subst::Subst;

/// `RBS::Namespace`: a type name's path, absolute or relative.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Namespace {
    pub absolute: bool,
    pub path: Vec<String>,
}

impl Namespace {
    pub fn root() -> Namespace {
        Namespace {
            absolute: true,
            path: vec![],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.path.is_empty()
    }

    /// `Namespace#+`: an absolute right side replaces the left.
    pub fn plus(&self, other: &Namespace) -> Namespace {
        if other.absolute {
            other.clone()
        } else {
            let mut path = self.path.clone();
            path.extend(other.path.iter().cloned());
            Namespace {
                absolute: self.absolute,
                path,
            }
        }
    }

    /// `Namespace#to_type_name`; `None` for an empty namespace.
    pub fn to_type_name(&self) -> Option<TypeName> {
        let (name, path) = self.path.split_last()?;
        Some(crate::rbs::ast::TypeName::from_data(
            crate::rbs::ast::TypeNameData {
                absolute: self.absolute,
                path: path.to_vec(),
                name: name.clone(),
            },
        ))
    }

    /// `Namespace#ascend`: this namespace, then each parent down to the empty one.
    pub fn ascend(&self) -> Vec<Namespace> {
        (0..=self.path.len())
            .rev()
            .map(|n| Namespace {
                absolute: self.absolute,
                path: self.path[..n].to_vec(),
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameKind {
    Class,
    Alias,
    Interface,
}

impl TypeName {
    pub fn new(absolute: bool, path: Vec<String>, name: &str) -> TypeName {
        crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
            absolute,
            path,
            name: name.to_string(),
        })
    }

    /// `TypeName.parse`.
    pub fn parse(s: &str) -> TypeName {
        let absolute = s.starts_with("::");
        let mut parts: Vec<String> = s
            .trim_start_matches("::")
            .split("::")
            .map(str::to_string)
            .collect();
        let name = parts.pop().unwrap_or_default();
        crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
            absolute,
            path: parts,
            name,
        })
    }

    /// The kind follows the first character, as `TypeName#initialize` decides it.
    pub fn kind(&self) -> NameKind {
        match self.name.chars().next() {
            Some(c) if c.is_ascii_uppercase() => NameKind::Class,
            Some(c) if c.is_ascii_lowercase() => NameKind::Alias,
            Some('_') => NameKind::Interface,
            _ => NameKind::Class,
        }
    }

    pub fn is_class(&self) -> bool {
        self.kind() == NameKind::Class
    }

    pub fn is_alias(&self) -> bool {
        self.kind() == NameKind::Alias
    }

    pub fn is_interface(&self) -> bool {
        self.kind() == NameKind::Interface
    }

    pub fn namespace(&self) -> Namespace {
        Namespace {
            absolute: self.absolute,
            path: self.path.clone(),
        }
    }

    /// `TypeName#to_namespace`.
    pub fn to_namespace(&self) -> Namespace {
        let mut path = self.path.clone();
        path.push(self.name.clone());
        Namespace {
            absolute: self.absolute,
            path,
        }
    }

    /// `TypeName#absolute!`.
    pub fn absolute(&self) -> TypeName {
        crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
            absolute: true,
            path: self.path.clone(),
            name: self.name.clone(),
        })
    }

    /// `TypeName#with_prefix`.
    pub fn with_prefix(&self, ns: &Namespace) -> TypeName {
        let ns = ns.plus(&self.namespace());
        crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
            absolute: ns.absolute,
            path: ns.path,
            name: self.name.clone(),
        })
    }

    /// `TypeName#+`.
    pub fn plus(&self, other: &TypeName) -> TypeName {
        if other.absolute {
            other.clone()
        } else {
            other.with_prefix(&self.to_namespace())
        }
    }

    /// `TypeName[self.to_namespace, name]`.
    pub fn child(&self, name: &str) -> TypeName {
        let mut path = self.path.clone();
        path.push(self.name.clone());
        crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
            absolute: self.absolute,
            path,
            name: name.to_string(),
        })
    }

    /// `TypeName[Namespace.root, name]`.
    pub fn root(name: &str) -> TypeName {
        crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
            absolute: true,
            path: vec![],
            name: name.to_string(),
        })
    }

    /// `namespace.to_type_name`, for a name with a non-empty namespace.
    pub fn parent(&self) -> Option<TypeName> {
        self.namespace().to_type_name()
    }
}

impl std::fmt::Display for TypeName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_s())
    }
}

// ---- building types -------------------------------------------------------

pub fn mk(kind: TypeKind) -> Type {
    Type {
        kind,
        loc: Loc::default(),
    }
}

pub fn var(name: &str) -> Type {
    mk(TypeKind::Variable(name.to_string()))
}

pub fn untyped() -> Type {
    mk(TypeKind::Any { todo: false })
}

pub fn class_instance(name: TypeName, args: Vec<Type>) -> Type {
    mk(TypeKind::ClassInstance { name, args })
}

// ---- equality -------------------------------------------------------------

/// The value an integer literal stands for, as the gem's `Integer` holds it.
pub fn integer_value(spelling: &str) -> String {
    let s: String = spelling.chars().filter(|c| *c != '_').collect();
    let (neg, digits) = match s.strip_prefix('-') {
        Some(d) => (true, d.to_string()),
        None => (false, s.trim_start_matches('+').to_string()),
    };
    let digits = digits.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    if neg && digits != "0" {
        format!("-{digits}")
    } else {
        digits.to_string()
    }
}

pub fn literal_eq(a: &Literal, b: &Literal) -> bool {
    match (a, b) {
        (Literal::Integer(x), Literal::Integer(y)) => integer_value(x) == integer_value(y),
        _ => a == b,
    }
}

pub fn type_eq(a: &Type, b: &Type) -> bool {
    use TypeKind::*;
    match (&a.kind, &b.kind) {
        (Bool, Bool)
        | (Bot, Bot)
        | (Class, Class)
        | (Instance, Instance)
        | (Nil, Nil)
        | (SelfType, SelfType)
        | (Top, Top)
        | (Void, Void)
        | (Any { .. }, Any { .. }) => true,
        (Literal(x), Literal(y)) => literal_eq(x, y),
        (Variable(x), Variable(y)) => x == y,
        (ClassInstance { name: n1, args: a1 }, ClassInstance { name: n2, args: a2 })
        | (Interface { name: n1, args: a1 }, Interface { name: n2, args: a2 })
        | (Alias { name: n1, args: a1 }, Alias { name: n2, args: a2 })
        | (ClassSingleton { name: n1, args: a1 }, ClassSingleton { name: n2, args: a2 }) => {
            n1 == n2 && types_eq(a1, a2)
        }
        (Tuple(x), Tuple(y)) | (Union(x), Union(y)) | (Intersection(x), Intersection(y)) => {
            types_eq(x, y)
        }
        (Optional(x), Optional(y)) => type_eq(x, y),
        (Record(x), Record(y)) => {
            // Two hashes are equal whatever the order of their keys.
            x.len() == y.len()
                && x.iter().all(|(k, f)| {
                    y.iter().any(|(k2, f2)| {
                        literal_eq(k, k2) && f.required == f2.required && type_eq(&f.ty, &f2.ty)
                    })
                })
        }
        (
            Proc {
                func: f1,
                block: b1,
                self_type: s1,
            },
            Proc {
                func: f2,
                block: b2,
                self_type: s2,
            },
        ) => {
            func_eq(f1, f2)
                && opt_eq(b1.as_deref(), b2.as_deref(), block_eq)
                && opt_eq(s1.as_deref(), s2.as_deref(), type_eq)
        }
        _ => false,
    }
}

fn opt_eq<T>(a: Option<&T>, b: Option<&T>, f: fn(&T, &T) -> bool) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => f(a, b),
        _ => false,
    }
}

pub fn types_eq(a: &[Type], b: &[Type]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| type_eq(x, y))
}

fn param_eq(a: &Param, b: &Param) -> bool {
    a.name == b.name && type_eq(&a.ty, &b.ty)
}

fn params_eq(a: &[Param], b: &[Param]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| param_eq(x, y))
}

fn keywords_eq(a: &[(String, Param)], b: &[(String, Param)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .all(|(k, p)| b.iter().any(|(k2, p2)| k == k2 && param_eq(p, p2)))
}

pub fn func_eq(a: &Function, b: &Function) -> bool {
    match (a, b) {
        (Function::Untyped { ret: r1, .. }, Function::Untyped { ret: r2, .. }) => type_eq(r1, r2),
        (
            Function::Typed {
                params: p1,
                ret: r1,
                ..
            },
            Function::Typed {
                params: p2,
                ret: r2,
                ..
            },
        ) => {
            params_eq(&p1.required, &p2.required)
                && params_eq(&p1.optional, &p2.optional)
                && opt_eq(p1.rest.as_deref(), p2.rest.as_deref(), param_eq)
                && params_eq(&p1.trailing, &p2.trailing)
                && keywords_eq(&p1.required_keywords, &p2.required_keywords)
                && keywords_eq(&p1.optional_keywords, &p2.optional_keywords)
                && opt_eq(
                    p1.rest_keywords.as_deref(),
                    p2.rest_keywords.as_deref(),
                    param_eq,
                )
                && p1.forwarding == p2.forwarding
                && type_eq(r1, r2)
        }
        _ => false,
    }
}

pub fn block_eq(a: &Block, b: &Block) -> bool {
    a.required == b.required
        && func_eq(&a.func, &b.func)
        && opt_eq(a.self_type.as_ref(), b.self_type.as_ref(), type_eq)
}

pub fn type_param_eq(a: &TypeParam, b: &TypeParam) -> bool {
    a.name == b.name
        && a.variance == b.variance
        && a.unchecked == b.unchecked
        && opt_eq(a.upper_bound.as_ref(), b.upper_bound.as_ref(), type_eq)
        && opt_eq(a.lower_bound.as_ref(), b.lower_bound.as_ref(), type_eq)
        && opt_eq(a.default_type.as_ref(), b.default_type.as_ref(), type_eq)
}

pub fn type_params_eq(a: &[TypeParam], b: &[TypeParam]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| type_param_eq(x, y))
}

pub fn method_type_eq(a: &MethodType, b: &MethodType) -> bool {
    type_params_eq(&a.type_params, &b.type_params)
        && func_eq(&a.func, &b.func)
        && opt_eq(a.block.as_deref(), b.block.as_deref(), block_eq)
}

// ---- to_s -----------------------------------------------------------------

/// `String#inspect` for a UTF-8 string.
pub fn string_inspect(s: &str) -> String {
    let mut out = String::from("\"");
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\x0c' => out.push_str("\\f"),
            '\x0b' => out.push_str("\\v"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x1b' => out.push_str("\\e"),
            '#' if matches!(chars.get(i + 1), Some('{' | '$' | '@')) => out.push_str("\\#"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\u{:04X}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic() || !c.is_ascii()
}

fn is_ident_char(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric() || !c.is_ascii()
}

/// Whether `Symbol#inspect` prints the symbol bare, after the colon.
fn symbol_is_simple(s: &str) -> bool {
    const OPERATORS: &[&str] = &[
        "+", "-", "*", "/", "%", "**", "==", "===", "!=", "=~", "!~", "!", "<", ">", "<=", ">=",
        "<=>", "<<", ">>", "&", "|", "^", "~", "+@", "-@", "[]", "[]=", "`",
    ];
    if OPERATORS.contains(&s) {
        return true;
    }
    let body = if let Some(r) = s.strip_prefix("@@") {
        r
    } else if let Some(r) = s.strip_prefix('@') {
        r
    } else if let Some(r) = s.strip_prefix('$') {
        r
    } else {
        let mut chars: Vec<char> = s.chars().collect();
        if matches!(chars.last(), Some('?' | '!' | '=')) {
            chars.pop();
        }
        return !chars.is_empty()
            && is_ident_start(chars[0])
            && chars.iter().all(|c| is_ident_char(*c));
    };
    let chars: Vec<char> = body.chars().collect();
    !chars.is_empty() && is_ident_start(chars[0]) && chars.iter().all(|c| is_ident_char(*c))
}

pub fn literal_to_s(l: &Literal) -> String {
    match l {
        Literal::Integer(i) => integer_value(i),
        Literal::String(s) => string_inspect(s),
        Literal::Symbol(s) => {
            if symbol_is_simple(s) {
                format!(":{s}")
            } else {
                format!(":{}", string_inspect(s))
            }
        }
        Literal::Bool(b) => b.to_string(),
    }
}

fn join(ts: &[Type]) -> String {
    ts.iter()
        .map(|t| type_to_s(t, 0))
        .collect::<Vec<_>>()
        .join(", ")
}

fn application_to_s(name: &TypeName, args: &[Type]) -> String {
    if args.is_empty() {
        name.to_s()
    } else {
        format!("{}[{}]", name.to_s(), join(args))
    }
}

fn self_binding(t: Option<&Type>) -> String {
    match t {
        Some(t) => format!("[self: {}] ", type_to_s(t, 0)),
        None => String::new(),
    }
}

/// `RBS::Types::*#to_s(level)`.
pub fn type_to_s(t: &Type, level: usize) -> String {
    use TypeKind::*;
    match &t.kind {
        Bool => "bool".into(),
        Bot => "bot".into(),
        Class => "class".into(),
        Instance => "instance".into(),
        Nil => "nil".into(),
        SelfType => "self".into(),
        Top => "top".into(),
        Void => "void".into(),
        Any { todo } => if *todo { "__todo__" } else { "untyped" }.into(),
        Literal(l) => literal_to_s(l),
        Variable(v) => v.clone(),
        ClassInstance { name, args } | Interface { name, args } | Alias { name, args } => {
            application_to_s(name, args)
        }
        ClassSingleton { name, args } => {
            if args.is_empty() {
                format!("singleton({})", name.to_s())
            } else {
                format!("singleton({})[{}]", name.to_s(), join(args))
            }
        }
        Tuple(ts) => {
            if ts.is_empty() {
                "[ ]".into()
            } else {
                format!("[ {} ]", join(ts))
            }
        }
        Record(fields) => {
            if fields.is_empty() {
                return "{ }".into();
            }
            let fs: Vec<String> = fields
                .iter()
                .map(|(k, f)| {
                    let simple = match k {
                        super::ast::Literal::Symbol(s) => {
                            let cs: Vec<char> = s.chars().collect();
                            !cs.is_empty()
                                && (cs[0] == '_' || cs[0].is_ascii_alphabetic())
                                && cs.iter().all(|c| *c == '_' || c.is_ascii_alphanumeric())
                        }
                        _ => false,
                    };
                    let field = if simple {
                        match k {
                            super::ast::Literal::Symbol(s) => {
                                format!("{s}: {}", type_to_s(&f.ty, 0))
                            }
                            _ => unreachable!(),
                        }
                    } else {
                        format!("{} => {}", literal_to_s(k), type_to_s(&f.ty, 0))
                    };
                    if f.required {
                        field
                    } else {
                        format!("?{field}")
                    }
                })
                .collect();
            format!("{{ {} }}", fs.join(", "))
        }
        Optional(inner) => match &inner.kind {
            Literal(super::ast::Literal::Symbol(_)) => format!("{} ?", type_to_s(inner, 1)),
            Proc { .. } => format!("({})?", type_to_s(inner, 1)),
            _ => format!("{}?", type_to_s(inner, 1)),
        },
        Union(ts) => {
            let strs: Vec<String> = ts
                .iter()
                .map(|t| match t.kind {
                    Intersection(_) => type_to_s(t, level.max(1)),
                    _ => type_to_s(t, 0),
                })
                .collect();
            if level > 0 {
                format!("({})", strs.join(" | "))
            } else {
                strs.join(" | ")
            }
        }
        Intersection(ts) => {
            let strs: Vec<String> = ts.iter().map(|t| type_to_s(t, 2)).collect();
            if level > 0 {
                format!("({})", strs.join(" & "))
            } else {
                strs.join(" & ")
            }
        }
        Proc {
            func,
            block,
            self_type,
        } => {
            let sb = self_binding(self_type.as_deref());
            match block {
                Some(b) => {
                    let bsb = self_binding(b.self_type.as_ref());
                    format!(
                        "^({}) {}{}{{ ({}) {}-> {} }} -> {}",
                        param_to_s(func),
                        sb,
                        if b.required { "" } else { "?" },
                        param_to_s(&b.func),
                        bsb,
                        return_to_s(&b.func),
                        return_to_s(func)
                    )
                }
                None => format!("^({}) {}-> {}", param_to_s(func), sb, return_to_s(func)),
            }
        }
    }
}

fn fparam_to_s(p: &Param) -> String {
    let t = type_to_s(&p.ty, 0);
    match &p.name {
        Some(n) if n.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()) && !n.is_empty() => {
            format!("{t} {n}")
        }
        Some(n) => format!("{t} `{n}`"),
        None => t,
    }
}

/// `Function#param_to_s` / `UntypedFunction#param_to_s`.
pub fn param_to_s(f: &Function) -> String {
    match f {
        Function::Untyped { .. } => "?".into(),
        Function::Typed { params, .. } => {
            let mut v: Vec<String> = Vec::new();
            v.extend(params.required.iter().map(fparam_to_s));
            if params.forwarding {
                v.push("...".into());
            }
            v.extend(
                params
                    .optional
                    .iter()
                    .map(|p| format!("?{}", fparam_to_s(p))),
            );
            if let Some(r) = &params.rest {
                v.push(format!("*{}", fparam_to_s(r)));
            }
            v.extend(params.trailing.iter().map(fparam_to_s));
            v.extend(
                params
                    .required_keywords
                    .iter()
                    .map(|(k, p)| format!("{k}: {}", fparam_to_s(p))),
            );
            v.extend(
                params
                    .optional_keywords
                    .iter()
                    .map(|(k, p)| format!("?{k}: {}", fparam_to_s(p))),
            );
            if let Some(r) = &params.rest_keywords {
                v.push(format!("**{}", fparam_to_s(r)));
            }
            v.join(", ")
        }
    }
}

pub fn return_to_s(f: &Function) -> String {
    type_to_s(f.return_type(), 1)
}

pub fn type_param_to_s(p: &TypeParam) -> String {
    let mut s = String::new();
    if p.unchecked {
        s.push_str("unchecked ");
    }
    match p.variance {
        Variance::Invariant => {}
        Variance::Covariant => s.push_str("out "),
        Variance::Contravariant => s.push_str("in "),
    }
    s.push_str(&p.name);
    if let Some(t) = &p.upper_bound {
        s.push_str(&format!(" < {}", type_to_s(t, 0)));
    }
    if let Some(t) = &p.lower_bound {
        s.push_str(&format!(" > {}", type_to_s(t, 0)));
    }
    if let Some(t) = &p.default_type {
        s.push_str(&format!(" = {}", type_to_s(t, 0)));
    }
    s
}

/// `MethodType#to_s`.
pub fn method_type_to_s(m: &MethodType) -> String {
    let s = match &m.block {
        Some(b) => format!(
            "({}) {}{{ ({}) {}-> {} }} -> {}",
            param_to_s(&m.func),
            if b.required { "" } else { "?" },
            param_to_s(&b.func),
            self_binding(b.self_type.as_ref()),
            return_to_s(&b.func),
            return_to_s(&m.func)
        ),
        None => format!("({}) -> {}", param_to_s(&m.func), return_to_s(&m.func)),
    };
    if m.type_params.is_empty() {
        s
    } else {
        let ps: Vec<String> = m.type_params.iter().map(type_param_to_s).collect();
        format!("[{}] {}", ps.join(", "), s)
    }
}

// ---- traversal ------------------------------------------------------------

/// `Function#each_type`: parameters in order, then the return type.
pub fn func_each_type(f: &Function) -> Vec<&Type> {
    match f {
        Function::Untyped { ret, .. } => vec![ret.as_ref()],
        Function::Typed { params, ret, .. } => {
            let mut v: Vec<&Type> = func_each_param(f).into_iter().map(|p| &p.ty).collect();
            let _ = params;
            v.push(ret.as_ref());
            v
        }
    }
}

/// `Function#each_param`.
pub fn func_each_param(f: &Function) -> Vec<&Param> {
    match f {
        Function::Untyped { .. } => vec![],
        Function::Typed { params: p, .. } => {
            let mut v: Vec<&Param> = Vec::new();
            v.extend(p.required.iter());
            v.extend(p.optional.iter());
            v.extend(p.rest.as_deref());
            v.extend(p.trailing.iter());
            v.extend(p.required_keywords.iter().map(|(_, p)| p));
            v.extend(p.optional_keywords.iter().map(|(_, p)| p));
            v.extend(p.rest_keywords.as_deref());
            v
        }
    }
}

/// `Types::*#each_type`: the types directly inside, in the gem's order.
pub fn each_type(t: &Type) -> Vec<&Type> {
    use TypeKind::*;
    match &t.kind {
        ClassInstance { args, .. }
        | Interface { args, .. }
        | Alias { args, .. }
        | ClassSingleton { args, .. }
        | Tuple(args)
        | Union(args)
        | Intersection(args) => args.iter().collect(),
        Optional(t) => vec![t.as_ref()],
        Record(fs) => fs
            .iter()
            .filter(|(_, f)| f.required)
            .chain(fs.iter().filter(|(_, f)| !f.required))
            .map(|(_, f)| &f.ty)
            .collect(),
        Proc {
            func,
            block,
            self_type,
        } => {
            let mut v = func_each_type(func);
            v.extend(self_type.as_deref());
            if let Some(b) = block {
                v.extend(func_each_type(&b.func));
                v.extend(b.self_type.as_ref());
            }
            v
        }
        _ => vec![],
    }
}

/// `MethodType#each_type`.
pub fn method_type_each_type(m: &MethodType) -> Vec<&Type> {
    let mut v = func_each_type(&m.func);
    if let Some(b) = &m.block {
        v.extend(func_each_type(&b.func));
        v.extend(b.self_type.as_ref());
    }
    v
}

/// `free_variables` in the order the gem adds them to its set.
pub fn free_variables(t: &Type, acc: &mut Vec<String>) {
    use TypeKind::*;
    match &t.kind {
        Variable(v) => {
            if !acc.contains(v) {
                acc.push(v.clone())
            }
        }
        Proc {
            func,
            block,
            self_type,
        } => {
            for c in func_each_type(func) {
                free_variables(c, acc);
            }
            if let Some(b) = block {
                for c in func_each_type(&b.func) {
                    free_variables(c, acc);
                }
            }
            if let Some(s) = self_type {
                free_variables(s, acc);
            }
        }
        _ => {
            for c in each_type(t) {
                free_variables(c, acc);
            }
        }
    }
}

/// `Function#map_type`.
pub fn func_map_type(f: &Function, g: &mut dyn FnMut(&Type) -> Type) -> Function {
    match f {
        Function::Untyped { ret, loc } => Function::Untyped {
            ret: Box::new(g(ret)),
            loc: *loc,
        },
        Function::Typed { params, ret, loc } => {
            let mut mp = |p: &Param| Param {
                ty: g(&p.ty),
                name: p.name.clone(),
                loc: p.loc,
            };
            let required = params.required.iter().map(&mut mp).collect();
            let optional = params.optional.iter().map(&mut mp).collect();
            let rest = params.rest.as_deref().map(&mut mp).map(Box::new);
            let trailing = params.trailing.iter().map(&mut mp).collect();
            let required_keywords = params
                .required_keywords
                .iter()
                .map(|(k, p)| (k.clone(), mp(p)))
                .collect();
            let optional_keywords = params
                .optional_keywords
                .iter()
                .map(|(k, p)| (k.clone(), mp(p)))
                .collect();
            let rest_keywords = params.rest_keywords.as_deref().map(&mut mp).map(Box::new);
            Function::Typed {
                params: Box::new(Params {
                    required,
                    optional,
                    rest,
                    trailing,
                    required_keywords,
                    optional_keywords,
                    rest_keywords,
                    forwarding: params.forwarding,
                }),
                ret: Box::new(g(ret)),
                loc: *loc,
            }
        }
    }
}

/// `Block#map_type`.
pub fn block_map_type(b: &Block, g: &mut dyn FnMut(&Type) -> Type) -> Block {
    Block {
        func: func_map_type(&b.func, g),
        required: b.required,
        self_type: b.self_type.as_ref().map(&mut *g),
        loc: b.loc,
    }
}

/// `Types::*#map_type`: the same type with each direct child replaced.
pub fn map_type(t: &Type, g: &mut dyn FnMut(&Type) -> Type) -> Type {
    use TypeKind::*;
    let kind = match &t.kind {
        ClassInstance { name, args } => ClassInstance {
            name: name.clone(),
            args: args.iter().map(&mut *g).collect(),
        },
        Interface { name, args } => Interface {
            name: name.clone(),
            args: args.iter().map(&mut *g).collect(),
        },
        Alias { name, args } => Alias {
            name: name.clone(),
            args: args.iter().map(&mut *g).collect(),
        },
        ClassSingleton { name, args } => ClassSingleton {
            name: name.clone(),
            args: args.iter().map(&mut *g).collect(),
        },
        Tuple(ts) => Tuple(ts.iter().map(&mut *g).collect()),
        Union(ts) => Union(ts.iter().map(&mut *g).collect()),
        Intersection(ts) => Intersection(ts.iter().map(&mut *g).collect()),
        Optional(x) => Optional(Box::new(g(x))),
        Record(fs) => Record(
            fs.iter()
                .map(|(k, f)| {
                    (
                        k.clone(),
                        RecordField {
                            ty: g(&f.ty),
                            required: f.required,
                        },
                    )
                })
                .collect(),
        ),
        Proc {
            func,
            block,
            self_type,
        } => Proc {
            func: Box::new(func_map_type(func, g)),
            block: block.as_ref().map(|b| Box::new(block_map_type(b, g))),
            self_type: self_type.as_ref().map(|s| Box::new(g(s))),
        },
        other => other.clone(),
    };
    Type { kind, loc: t.loc }
}

/// `Types::*#map_type_name`: every type name inside, replaced by `f`.
pub fn map_type_name(t: &Type, f: &mut dyn FnMut(&TypeName) -> TypeName) -> Type {
    use TypeKind::*;
    let kind = match &t.kind {
        ClassInstance { name, args } => ClassInstance {
            name: f(name),
            args: args.iter().map(|a| map_type_name(a, f)).collect(),
        },
        Interface { name, args } => Interface {
            name: f(name),
            args: args.iter().map(|a| map_type_name(a, f)).collect(),
        },
        Alias { name, args } => Alias {
            name: f(name),
            args: args.iter().map(|a| map_type_name(a, f)).collect(),
        },
        ClassSingleton { name, args } => ClassSingleton {
            name: f(name),
            args: args.iter().map(|a| map_type_name(a, f)).collect(),
        },
        _ => return map_type(t, &mut |c| map_type_name(c, f)),
    };
    Type { kind, loc: t.loc }
}

/// `MethodType#map_type`: the function and the block, not the type parameters.
pub fn method_type_map_type(m: &MethodType, g: &mut dyn FnMut(&Type) -> Type) -> MethodType {
    MethodType {
        type_params: m.type_params.clone(),
        func: func_map_type(&m.func, g),
        block: m.block.as_ref().map(|b| Box::new(block_map_type(b, g))),
        loc: m.loc,
    }
}

/// `TypeParam#map_type`: the bounds and the default.
pub fn type_param_map_type(p: &TypeParam, g: &mut dyn FnMut(&Type) -> Type) -> TypeParam {
    TypeParam {
        name: p.name.clone(),
        variance: p.variance,
        unchecked: p.unchecked,
        upper_bound: p.upper_bound.as_ref().map(&mut *g),
        lower_bound: p.lower_bound.as_ref().map(&mut *g),
        default_type: p.default_type.as_ref().map(&mut *g),
        loc: p.loc,
    }
}

/// `MethodType#map_type_bound`.
pub fn method_type_map_bound(m: &MethodType, g: &mut dyn FnMut(&Type) -> Type) -> MethodType {
    MethodType {
        type_params: m
            .type_params
            .iter()
            .map(|p| type_param_map_type(p, g))
            .collect(),
        func: m.func.clone(),
        block: m.block.clone(),
        loc: m.loc,
    }
}

// ---- substitution ---------------------------------------------------------

/// `Types::*#sub`.
pub fn sub(t: &Type, s: &Subst) -> Type {
    if s.is_empty() {
        return t.clone();
    }
    match &t.kind {
        TypeKind::Variable(_) | TypeKind::Instance | TypeKind::Class => s.apply(t),
        TypeKind::Bool
        | TypeKind::Bot
        | TypeKind::Nil
        | TypeKind::SelfType
        | TypeKind::Top
        | TypeKind::Void
        | TypeKind::Any { .. }
        | TypeKind::Literal(_) => t.clone(),
        _ => map_type(t, &mut |c| sub(c, s)),
    }
}

pub fn func_sub(f: &Function, s: &Subst) -> Function {
    if s.is_empty() {
        return f.clone();
    }
    func_map_type(f, &mut |t| sub(t, s))
}

/// `MethodType#sub`: the method's own type parameters shadow the substitution.
pub fn method_type_sub(m: &MethodType, s: &Subst) -> MethodType {
    let names: Vec<&str> = m.type_params.iter().map(|p| p.name.as_str()).collect();
    let s = s.without(&names);
    if s.is_empty() {
        return m.clone();
    }
    MethodType {
        // The gem maps the children of each bound, not the bound itself.
        type_params: m
            .type_params
            .iter()
            .map(|p| type_param_map_type(p, &mut |b| map_type(b, &mut |t| sub(t, &s))))
            .collect(),
        func: func_sub(&m.func, &s),
        block: m.block.as_ref().map(|b| {
            Box::new(Block {
                func: func_sub(&b.func, &s),
                required: b.required,
                self_type: b.self_type.as_ref().map(|t| sub(t, &s)),
                loc: Loc::default(),
            })
        }),
        loc: m.loc,
    }
}

/// `Function#with_return_type`.
pub fn with_return_type(f: &Function, ret: Type) -> Function {
    match f {
        Function::Untyped { loc, .. } => Function::Untyped {
            ret: Box::new(ret),
            loc: *loc,
        },
        Function::Typed { params, loc, .. } => Function::Typed {
            params: params.clone(),
            ret: Box::new(ret),
            loc: *loc,
        },
    }
}

/// `Function.empty(return_type)`.
pub fn empty_function(ret: Type) -> Function {
    Function::Typed {
        params: Box::new(Params {
            required: vec![],
            optional: vec![],
            rest: None,
            trailing: vec![],
            required_keywords: vec![],
            optional_keywords: vec![],
            rest_keywords: None,
            forwarding: false,
        }),
        ret: Box::new(ret),
        loc: Loc::default(),
    }
}

// ---- type parameters ------------------------------------------------------

/// `TypeParam.rename`.
pub fn rename_type_params(params: &[TypeParam], new_names: &[String]) -> Vec<TypeParam> {
    let s = Subst::build(
        &params.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
        &new_names.iter().map(|n| var(n)).collect::<Vec<_>>(),
    );
    params
        .iter()
        .zip(new_names)
        .map(|(p, n)| {
            let mut g = |t: &Type| map_type(t, &mut |c| sub(c, &s));
            TypeParam {
                name: n.clone(),
                variance: p.variance,
                unchecked: p.unchecked,
                upper_bound: p.upper_bound.as_ref().map(&mut g),
                lower_bound: p.lower_bound.as_ref().map(&mut g),
                default_type: p.default_type.as_ref().map(&mut g),
                loc: p.loc,
            }
        })
        .collect()
}

/// `TypeParam.application`: `None` when there are no parameters.
pub fn type_param_application(params: &[TypeParam], args: &[Type]) -> Option<Subst> {
    if params.is_empty() {
        return None;
    }
    let (optional, required): (Vec<&TypeParam>, Vec<&TypeParam>) =
        params.iter().partition(|p| p.default_type.is_some());
    let mut param_subst = Subst::new();
    let mut app_subst = Subst::new();
    for (i, p) in required.iter().enumerate() {
        let arg = args.get(i).cloned().unwrap_or_else(untyped);
        param_subst.add(&p.name, arg.clone());
        app_subst.add(&p.name, arg);
    }
    for p in &optional {
        param_subst.add(&p.name, untyped());
    }
    for (i, p) in optional.iter().enumerate() {
        match args.get(required.len() + i) {
            Some(arg) => app_subst.add(&p.name, arg.clone()),
            None => {
                let d = p.default_type.as_ref().expect("an optional parameter");
                app_subst.add(&p.name, sub(d, &param_subst));
            }
        }
    }
    Some(app_subst)
}

/// `TypeParam.normalize_args`: defaults filled in for omitted arguments.
pub fn normalize_args(params: &[TypeParam], args: &[Type]) -> Vec<Type> {
    let Some(app) = type_param_application(params, args) else {
        return args.to_vec();
    };
    let min = params.iter().filter(|p| p.default_type.is_none()).count();
    if !(min <= args.len() && args.len() <= params.len()) {
        return args.to_vec();
    }
    params
        .iter()
        .enumerate()
        .map(|(i, p)| match args.get(i) {
            Some(a) => a.clone(),
            None => match &p.default_type {
                Some(d) => sub(d, &app),
                None => untyped(),
            },
        })
        .collect()
}

/// A type's location, or `None` for a type the builders made, which the
/// gem builds with `location: nil`. Such a type has the default range, and
/// no written type spans zero bytes at the start of a file.
pub fn type_location(t: &Type) -> Option<Loc> {
    (t.loc != Loc::default()).then_some(t.loc)
}
