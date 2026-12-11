//! Steep's `TypeInference::MethodParams` (`method_params.rb`): the
//! parameters of a `def` matched against its method type, the type each
//! parameter variable gets, and the errors where they disagree.
//!
//! The boundary: it reads the `args` node of a `def` or `defs` and one
//! method type, and types nothing else. A parameter without a name (`*`,
//! `**`, `&`) is keyed by `None`, as Steep keys it by `nil`.

use crate::diagnostic::ruby::{Kind, RubyDiagnostic};
use crate::ruby::ast::{Node, Value};
use crate::types::builtin::{ARRAY, HASH, SYMBOL};
use crate::types::{Block, Function, MethodType, PositionalParam, Proc, Ty};

use super::context::ForwardArgType;

/// What a parameter is: `PositionalParameter`, `KeywordParameter`,
/// `PositionalRestParameter`, `KeywordRestParameter`, or `BlockParameter`.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    Positional,
    Keyword,
    PositionalRest,
    KeywordRest,
    Block {
        optional: bool,
        self_type: Option<Ty>,
    },
}

/// A parameter of the method. A block parameter's `type` is its function
/// (`block_type`); every other parameter's is a value type.
#[derive(Clone, Debug)]
pub struct Param<'a> {
    pub kind: ParamKind,
    pub name: Option<String>,
    pub ty: Option<ParamType>,
    pub node: &'a Node,
}

/// A parameter's declared type.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamType {
    Value(Ty),
    Function(Function),
}

impl ParamType {
    fn value(&self) -> &Ty {
        match self {
            ParamType::Value(t) => t,
            ParamType::Function(_) => unreachable!("a value parameter holds a value type"),
        }
    }
}

impl<'a> Param<'a> {
    fn new(kind: ParamKind, name: Option<String>, ty: Option<Ty>, node: &'a Node) -> Param<'a> {
        Param {
            kind,
            name,
            ty: ty.map(ParamType::Value),
            node,
        }
    }

    /// The declared value type, for every parameter but a block.
    pub fn value_type(&self) -> Option<&Ty> {
        match &self.ty {
            Some(ParamType::Value(t)) => Some(t),
            _ => None,
        }
    }

    /// `optional?`: an `optarg` or `kwoptarg`, or an optional block.
    pub fn optional(&self) -> bool {
        match &self.kind {
            ParamKind::Block { optional, .. } => *optional,
            ParamKind::Positional | ParamKind::Keyword => {
                matches!(self.node.ty, "optarg" | "kwoptarg")
            }
            _ => false,
        }
    }

    /// `value`: the default value node of an `optarg` or `kwoptarg`.
    pub fn value(&self) -> Option<&'a Node> {
        match self.node.ty {
            "optarg" | "kwoptarg"
                if matches!(self.kind, ParamKind::Positional | ParamKind::Keyword) =>
            {
                self.node.child_node(1)
            }
            _ => None,
        }
    }

    /// `untyped?`.
    pub fn untyped(&self) -> bool {
        self.ty.is_none()
    }

    /// `var_type`: the type of the parameter's variable in the body.
    pub fn var_type(&self) -> Ty {
        match &self.kind {
            ParamKind::Positional | ParamKind::Keyword => {
                self.value_type().cloned().unwrap_or(Ty::Any)
            }
            ParamKind::PositionalRest => {
                ARRAY.instance_type(vec![self.value_type().cloned().unwrap_or(Ty::Any)])
            }
            ParamKind::KeywordRest => HASH.instance_type(vec![
                SYMBOL.instance_type(vec![]),
                self.value_type().cloned().unwrap_or(Ty::Any),
            ]),
            ParamKind::Block {
                optional,
                self_type,
            } => match &self.ty {
                Some(ParamType::Function(f)) => {
                    let proc_type = Ty::Proc(Box::new(Proc {
                        ty: f.clone(),
                        block: None,
                        self_type: self_type.clone(),
                    }));
                    if *optional {
                        Ty::union(vec![proc_type, Ty::Nil])
                    } else {
                        proc_type
                    }
                }
                _ => Ty::Nil,
            },
        }
    }
}

impl PartialEq for Param<'_> {
    /// Steep compares the node with `Parser::AST::Node#==`, which ignores
    /// location.
    fn eq(&self, other: &Param<'_>) -> bool {
        self.kind == other.kind
            && self.name == other.name
            && self.ty == other.ty
            && super::node_key::same(self.node, other.node)
    }
}

/// `MethodParams`.
#[derive(Clone, Debug)]
pub struct MethodParams<'a> {
    pub args: Vec<&'a Node>,
    pub method_type: Option<MethodType>,
    /// In insertion order, as Steep's hash.
    pub params: Vec<(Option<String>, Param<'a>)>,
    pub errors: Vec<RubyDiagnostic>,
    pub forward_arg_type: Option<ForwardArgType>,
}

fn arg_nodes(node: &Node) -> Vec<&Node> {
    let args = match node.ty {
        "def" => node.child_node(1),
        "defs" => node.child_node(2),
        t => panic!("MethodParams of a {t} node"),
    };
    args.map(|a| a.children.iter().filter_map(Value::node).collect())
        .unwrap_or_default()
}

fn name_of(arg: &Node) -> Option<String> {
    arg.children
        .first()
        .and_then(Value::sym)
        .map(str::to_string)
}

impl<'a> MethodParams<'a> {
    fn new(args: Vec<&'a Node>, method_type: Option<MethodType>) -> MethodParams<'a> {
        MethodParams {
            args,
            method_type,
            params: Vec::new(),
            errors: Vec::new(),
            forward_arg_type: None,
        }
    }

    fn set(&mut self, param: Param<'a>) {
        let name = param.name.clone();
        match self.params.iter_mut().find(|(n, _)| *n == name) {
            Some(e) => e.1 = param,
            None => self.params.push((name, param)),
        }
    }

    /// `self[name]`. Steep raises on an unknown name; this answers `None`.
    pub fn get(&self, name: Option<&str>) -> Option<&Param<'a>> {
        self.params
            .iter()
            .find(|(n, _)| n.as_deref() == name)
            .map(|(_, p)| p)
    }

    /// `param?(name)`.
    pub fn has_param(&self, name: Option<&str>) -> bool {
        self.get(name).is_some()
    }

    pub fn size(&self) -> usize {
        self.params.len()
    }

    /// `each_param`.
    pub fn each_param(&self) -> impl Iterator<Item = &Param<'a>> {
        self.params.iter().map(|(_, p)| p)
    }

    /// `each`: each parameter's name and variable type.
    pub fn each(&self) -> impl Iterator<Item = (Option<&str>, Ty)> {
        self.params
            .iter()
            .map(|(n, p)| (n.as_deref(), p.var_type()))
    }

    /// `update(forward_arg_type:)`. Steep's `update` builds a new instance
    /// from `args` and `method_type` alone, so the parameters and errors
    /// found so far are dropped; that is kept.
    fn update(&self, forward_arg_type: ForwardArgType) -> MethodParams<'a> {
        MethodParams {
            args: self.args.clone(),
            method_type: self.method_type.clone(),
            params: Vec::new(),
            errors: Vec::new(),
            forward_arg_type: Some(forward_arg_type),
        }
    }

    /// `MethodParams.empty(node:)`: the parameters of a method without a
    /// type, all untyped.
    pub fn empty(node: &'a Node) -> MethodParams<'a> {
        let args = arg_nodes(node);
        let mut params = MethodParams::new(args.clone(), None);
        for arg in args {
            let name = name_of(arg);
            let kind = match arg.ty {
                "arg" | "optarg" => ParamKind::Positional,
                "kwarg" | "kwoptarg" => ParamKind::Keyword,
                "restarg" => ParamKind::PositionalRest,
                "kwrestarg" => ParamKind::KeywordRest,
                "blockarg" => ParamKind::Block {
                    optional: false,
                    self_type: None,
                },
                _ => continue,
            };
            params.set(Param::new(kind, name, None, arg));
        }
        params
    }

    /// `MethodParams.build(node:, method_type:)`.
    pub fn build(node: &'a Node, method_type: &MethodType) -> MethodParams<'a> {
        let original = arg_nodes(node);
        let mut args: &[&'a Node] = &original;
        let mut instance = MethodParams::new(original.clone(), Some(method_type.clone()));
        let mismatch = |p: &Param<'_>| {
            RubyDiagnostic::new(
                p.node,
                Kind::MethodParameterMismatch {
                    method_type: method_type.clone(),
                },
            )
        };
        let different = |p: &Param<'_>| {
            RubyDiagnostic::new(
                p.node,
                Kind::DifferentMethodParameterKind {
                    method_type: method_type.clone(),
                },
            )
        };

        let Some(fparams) = &method_type.ty.params else {
            for arg in args {
                match arg.ty {
                    "arg" | "optarg" => {
                        instance.set(Param::new(
                            ParamKind::Positional,
                            name_of(arg),
                            Some(Ty::Any),
                            arg,
                        ));
                    }
                    "forward_arg" => return instance.update(ForwardArgType::Untyped),
                    _ => {}
                }
            }
            return instance;
        };

        let mut positional: &[PositionalParam] = &fparams.positional;
        while let Some(arg) = args.first() {
            let param = positional.first();
            let ty = param.map(|p| p.ty().clone());
            let mp = |kind| Param::new(kind, name_of(arg), ty.clone(), arg);
            match arg.ty {
                "arg" => {
                    let p = mp(ParamKind::Positional);
                    if !matches!(param, Some(PositionalParam::Required(_))) {
                        instance.errors.push(mismatch(&p));
                    }
                    instance.set(p);
                }
                "optarg" => {
                    let p = mp(ParamKind::Positional);
                    if !matches!(param, Some(PositionalParam::Optional(_))) {
                        instance.errors.push(different(&p));
                    }
                    instance.set(p);
                }
                _ => break,
            }
            positional = positional.get(1..).unwrap_or(&[]);
            args = &args[1..];
        }

        if let Some(arg) = args.first()
            && arg.ty == "forward_arg"
        {
            let mut forward = fparams.clone();
            forward.positional = positional.to_vec();
            return instance.update(ForwardArgType::Typed(
                forward,
                method_type.block.as_deref().cloned(),
            ));
        }

        if let Some(arg) = args.first()
            && arg.ty == "restarg"
        {
            let mut rest_types = Vec::new();
            let mut has_error = false;
            loop {
                match positional.first() {
                    Some(PositionalParam::Required(t)) | Some(PositionalParam::Optional(t)) => {
                        rest_types.push(t.clone());
                        has_error = true;
                    }
                    Some(PositionalParam::Rest(t)) => {
                        rest_types.push(t.clone());
                        positional = &[];
                        args = &args[1..];
                        break;
                    }
                    None => {
                        has_error = true;
                        break;
                    }
                }
                positional = &positional[1..];
            }
            let ty = if rest_types.is_empty() {
                None
            } else {
                Some(Ty::union(rest_types))
            };
            let p = Param::new(ParamKind::PositionalRest, name_of(arg), ty, arg);
            if has_error {
                instance.errors.push(different(&p));
            }
            instance.set(p);
        }

        if !positional.is_empty() {
            instance.errors.push(RubyDiagnostic::new(
                node,
                Kind::MethodArityMismatch {
                    method_type: method_type.clone(),
                },
            ));
        }

        let kp = &fparams.keywords;
        let lookup =
            |m: &[(String, Ty)], n: &str| m.iter().find(|(k, _)| k == n).map(|(_, t)| t.clone());
        let mut keywords: Vec<String> = kp
            .requireds
            .iter()
            .chain(kp.optionals.iter())
            .map(|(k, _)| k.clone())
            .collect();
        while let Some(arg) = args.first() {
            let name = name_of(arg);
            let n = name.as_deref().unwrap_or("");
            let (ty, which) = if let Some(t) = lookup(&kp.requireds, n) {
                (Some(t), 0)
            } else if let Some(t) = lookup(&kp.optionals, n) {
                (Some(t), 1)
            } else if let Some(t) = &kp.rest {
                (Some(t.clone()), 2)
            } else {
                (None, 3)
            };
            let p = Param::new(ParamKind::Keyword, name.clone(), ty, arg);
            match arg.ty {
                "kwarg" => {
                    if which != 0 {
                        instance.errors.push(mismatch(&p));
                    }
                }
                "kwoptarg" => {
                    if which != 1 {
                        instance.errors.push(different(&p));
                    }
                }
                _ => break,
            }
            if which != 3 {
                keywords.retain(|k| k != n);
            }
            instance.set(p);
            args = &args[1..];
        }

        if let Some(arg) = args.first()
            && arg.ty == "kwrestarg"
        {
            let mut rest_types = Vec::new();
            let mut has_error = false;
            for k in &keywords {
                let t = lookup(&kp.requireds, k)
                    .or_else(|| lookup(&kp.optionals, k))
                    .expect("a keyword of the method type");
                rest_types.push(t);
                has_error = true;
            }
            match &kp.rest {
                Some(t) => rest_types.push(t.clone()),
                None => has_error = true,
            }
            let ty = if rest_types.is_empty() {
                None
            } else {
                Some(Ty::union(rest_types))
            };
            let p = Param::new(ParamKind::KeywordRest, name_of(arg), ty, arg);
            if has_error {
                instance.errors.push(different(&p));
            }
            instance.set(p);
            args = &args[1..];
        } else if !keywords.is_empty() || kp.rest.is_some() {
            instance.errors.push(RubyDiagnostic::new(
                node,
                Kind::MethodArityMismatch {
                    method_type: method_type.clone(),
                },
            ));
        }

        if let Some(arg) = args.first()
            && arg.ty == "blockarg"
        {
            let p = match method_type.block.as_deref() {
                Some(Block {
                    ty,
                    optional,
                    self_type,
                }) => Param {
                    kind: ParamKind::Block {
                        optional: *optional,
                        self_type: self_type.clone(),
                    },
                    name: name_of(arg),
                    ty: Some(ParamType::Function(ty.clone())),
                    node: arg,
                },
                None => Param {
                    kind: ParamKind::Block {
                        optional: false,
                        self_type: None,
                    },
                    name: name_of(arg),
                    ty: None,
                    node: arg,
                },
            };
            instance.set(p);
        }

        instance
    }
}

/// A value parameter's declared type, for callers that know the kind.
pub fn param_value_type<'p>(p: &'p Param<'_>) -> Option<&'p Ty> {
    p.ty.as_ref().map(ParamType::value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Factory;
    use crate::types::debug::parse_method_type;
    use crate::types::declared::Declared;

    fn with_params(def: &str, method_type: &str, f: impl FnOnce(&MethodParams<'_>)) {
        let declared = Declared::new(&[]);
        let factory = Factory::new(&declared);
        let mt = factory.method_type(&parse_method_type(method_type, &[]).unwrap());
        let node = crate::ruby::translate::parse(def.as_bytes(), "a.rb")
            .unwrap()
            .unwrap();
        let params = MethodParams::build(&node, &mt);
        f(&params);
    }

    fn summary(p: &MethodParams<'_>) -> Vec<String> {
        p.each()
            .map(|(n, t)| format!("{}: {t}", n.unwrap_or("nil")))
            .collect()
    }

    fn errors(p: &MethodParams<'_>) -> Vec<String> {
        p.errors
            .iter()
            .map(|e| format!("{} {}", e.error_name(), e.header_line()))
            .collect()
    }

    #[test]
    fn matches_each_kind_of_parameter() {
        with_params(
            "def f(a, b = 1, *c, d:, e: 2, **f, &g); end",
            "(Integer, ?String, *Symbol, d: Integer, ?e: String, **bool) { (Integer) -> void } -> void",
            |p| {
                assert_eq!(
                    summary(p),
                    [
                        "a: Integer",
                        "b: String",
                        "c: ::Array[Symbol]",
                        "d: Integer",
                        "e: String",
                        "f: ::Hash[::Symbol, bool]",
                        "g: ^(Integer) -> void",
                    ]
                );
                assert!(p.errors.is_empty());
            },
        );
    }

    #[test]
    fn reports_kind_and_arity_mismatches() {
        with_params("def f(a = 1, b); end", "(Integer) -> void", |p| {
            assert_eq!(summary(p), ["a: Integer", "b: untyped"]);
            assert_eq!(
                errors(p),
                [
                    "DifferentMethodParameterKind The method parameter has different kind from the declaration `(Integer) -> void`",
                    "MethodParameterMismatch The method parameter is incompatible with the declaration `(Integer) -> void`",
                ]
            );
        });
        with_params("def f(a); end", "(Integer, String) -> void", |p| {
            assert_eq!(
                errors(p),
                [
                    "MethodArityMismatch Method parameters are incompatible with declaration `(Integer, String) -> void`"
                ]
            );
        });
        with_params("def f(**kw); end", "(a: Integer) -> void", |p| {
            assert_eq!(summary(p), ["kw: ::Hash[::Symbol, Integer]"]);
            assert_eq!(errors(p).len(), 1);
            assert!(errors(p)[0].starts_with("DifferentMethodParameterKind"));
        });
    }

    #[test]
    fn forwards_the_rest_of_the_params() {
        with_params(
            "def f(a, ...); end",
            "(Integer, String) { () -> void } -> void",
            |p| {
                match &p.forward_arg_type {
                    Some(ForwardArgType::Typed(params, block)) => {
                        assert_eq!(
                            params.positional,
                            [PositionalParam::Required(Ty::instance(
                                crate::rbs::ast::TypeName::parse("String"),
                                vec![]
                            ))]
                        );
                        assert!(block.is_some());
                    }
                    other => panic!("{other:?}"),
                }
                assert!(p.params.is_empty());
            },
        );
        with_params("def f(...); end", "(?) -> void", |p| {
            assert!(matches!(p.forward_arg_type, Some(ForwardArgType::Untyped)));
        });
    }

    #[test]
    fn an_untyped_method_has_untyped_parameters() {
        let node = crate::ruby::translate::parse(b"def f(a, *, &b); end", "a.rb")
            .unwrap()
            .unwrap();
        let p = MethodParams::empty(&node);
        assert_eq!(
            summary(&p),
            ["a: untyped", "nil: ::Array[untyped]", "b: nil"]
        );
    }
}
