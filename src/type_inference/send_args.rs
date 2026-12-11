//! Steep's `TypeInference::SendArgs` (`send_args.rb`): the arguments of a
//! call matched against the parameters of one method or proc type, one
//! item at a time, and the arity errors of the match.
//!
//! The boundary: it pairs argument nodes with parameter types and types
//! nothing. Where a splat's type is needed, `each` hands the splat item to
//! the caller, which sets its type, as TypeConstruction does in Steep by
//! assigning `SplatArg#type` inside the block.

use crate::diagnostic::ruby::{Kind, RubyDiagnostic};
use crate::ruby::ast::{Node, Value};
use crate::types::builtin::{ARRAY, HASH, SYMBOL};
use crate::types::{
    Block, Function, KeywordParams, Lit, MethodType, Params, PositionalParam, Proc, Record, Ty,
};

/// One item `each` yields: Steep's `PositionalArgs::*` and
/// `KeywordArgs::*` classes.
#[derive(Clone, Debug, PartialEq)]
pub enum ArgItem<'a> {
    /// `PositionalArgs::NodeParamPair`.
    NodeParamPair {
        node: &'a Node,
        param: PositionalParam,
    },
    /// `PositionalArgs::NodeTypePair`.
    NodeTypePair { node: &'a Node, ty: Ty },
    /// `PositionalArgs::SplatArg`: the caller sets `ty`.
    PositionalSplat { node: &'a Node, ty: Option<Ty> },
    /// `PositionalArgs::UnexpectedArg`.
    UnexpectedArg { node: &'a Node },
    /// `PositionalArgs::MissingArg`.
    MissingArg { params: Vec<PositionalParam> },
    /// `KeywordArgs::ArgTypePairs`.
    ArgTypePairs { pairs: Vec<(&'a Node, Ty)> },
    /// `KeywordArgs::SplatArg`: the caller sets `ty`.
    KeywordSplat { node: &'a Node, ty: Option<Ty> },
    /// `KeywordArgs::UnexpectedKeyword`. `keyword` is `None` for a key that
    /// is not a symbol literal or a splat no keyword accepts.
    UnexpectedKeyword {
        keyword: Option<String>,
        node: &'a Node,
    },
    /// `KeywordArgs::MissingKeyword`.
    MissingKeyword { keywords: Vec<String> },
}

impl<'a> ArgItem<'a> {
    /// `NodeTypePair#node_type`: a splat's type is the array of it.
    pub fn node_type(&self) -> Option<Ty> {
        match self {
            ArgItem::NodeTypePair { node, ty } if node.ty == "splat" => {
                Some(ARRAY.instance_type(vec![ty.clone()]))
            }
            ArgItem::NodeTypePair { ty, .. } => Some(ty.clone()),
            _ => None,
        }
    }

    /// `UnexpectedKeyword#key_node` and `#value_node`.
    pub fn key_value_nodes(&self) -> Option<(&'a Node, &'a Node)> {
        match self {
            ArgItem::UnexpectedKeyword { node, .. } if node.ty == "pair" => {
                Some((node.child_node(0)?, node.child_node(1)?))
            }
            _ => None,
        }
    }
}

/// `PositionalArgs`.
#[derive(Clone, Debug)]
pub struct PositionalArgs<'a, 'p> {
    pub args: Vec<&'a Node>,
    pub index: usize,
    /// The rest of the list; Steep's `nil` is the empty slice.
    pub positional_params: &'p [PositionalParam],
}

impl<'a, 'p> PositionalArgs<'a, 'p> {
    pub fn node(&self) -> Option<&'a Node> {
        self.args.get(self.index).copied()
    }

    pub fn following_args(&self) -> &[&'a Node] {
        &self.args[self.index.min(self.args.len())..]
    }

    pub fn param(&self) -> Option<&'p PositionalParam> {
        self.positional_params.first()
    }

    fn update(&self, index: usize, positional_params: &'p [PositionalParam]) -> Self {
        PositionalArgs {
            args: self.args.clone(),
            index,
            positional_params,
        }
    }

    fn tail(&self) -> &'p [PositionalParam] {
        self.positional_params.get(1..).unwrap_or(&[])
    }

    /// `next`.
    pub fn next_arg(&self) -> Option<(ArgItem<'a>, Self)> {
        use PositionalParam::*;
        match (self.node(), self.param()) {
            (Some(n), _) if n.ty == "forwarded_args" => None,
            (None, Some(Required(_))) => Some((
                ArgItem::MissingArg {
                    params: self.positional_params.to_vec(),
                },
                self.update(self.index, &[]),
            )),
            (None, _) => None,
            (Some(n), Some(p @ (Required(_) | Optional(_)))) if n.ty != "splat" => Some((
                ArgItem::NodeParamPair {
                    node: n,
                    param: p.clone(),
                },
                self.update(self.index + 1, self.tail()),
            )),
            (Some(n), Some(p @ Rest(_))) if n.ty != "splat" => Some((
                ArgItem::NodeParamPair {
                    node: n,
                    param: p.clone(),
                },
                self.update(self.index + 1, self.positional_params),
            )),
            (Some(n), None) if n.ty != "splat" => Some((
                ArgItem::UnexpectedArg { node: n },
                self.update(self.index + 1, self.positional_params),
            )),
            (Some(n), _) => Some((ArgItem::PositionalSplat { node: n, ty: None }, self.clone())),
        }
    }

    /// `uniform_type`: when a rest parameter remains, the intersection of
    /// every remaining parameter type.
    pub fn uniform_type(&self) -> Option<Ty> {
        if self
            .positional_params
            .iter()
            .any(|p| matches!(p, PositionalParam::Rest(_)))
        {
            Some(Ty::intersection(
                self.positional_params
                    .iter()
                    .map(|p| p.ty().clone())
                    .collect(),
            ))
        } else {
            None
        }
    }

    /// `consume(n, node:)`: the parameters `n` values of a tuple splat take,
    /// or `Err` with the unexpected argument when they run out.
    pub fn consume(
        &self,
        n: usize,
        node: &'a Node,
    ) -> (Result<Vec<PositionalParam>, ArgItem<'a>>, Self) {
        let mut ps = Vec::new();
        let mut params = self.positional_params;
        for _ in 0..n {
            match params.first() {
                None => {
                    return (
                        Err(ArgItem::UnexpectedArg { node }),
                        self.update(self.index + 1, &[]),
                    );
                }
                Some(p @ PositionalParam::Rest(_)) => ps.push(p.clone()),
                Some(p) => {
                    ps.push(p.clone());
                    params = &params[1..];
                }
            }
        }
        (Ok(ps), self.update(self.index + 1, params))
    }
}

/// `KeywordArgs`.
#[derive(Clone, Debug)]
pub struct KeywordArgs<'a, 'p> {
    pub kwarg_nodes: Vec<&'a Node>,
    pub keyword_params: &'p KeywordParams,
    pub index: usize,
    pub consumed_keywords: Vec<String>,
}

fn lookup<'t>(m: &'t [(String, Ty)], k: &str) -> Option<&'t Ty> {
    m.iter().find(|(n, _)| n == k).map(|(_, t)| t)
}

impl<'a, 'p> KeywordArgs<'a, 'p> {
    fn update(&self, index: usize, consumed_keywords: Vec<String>) -> Self {
        KeywordArgs {
            kwarg_nodes: self.kwarg_nodes.clone(),
            keyword_params: self.keyword_params,
            index,
            consumed_keywords,
        }
    }

    fn consumed_plus(&self, keys: &[String]) -> Vec<String> {
        let mut out = self.consumed_keywords.clone();
        for k in keys {
            if !out.contains(k) {
                out.push(k.clone());
            }
        }
        out
    }

    pub fn rest_type(&self) -> Option<&'p Ty> {
        self.keyword_params.rest.as_ref()
    }

    /// `keyword_type(key)`.
    pub fn keyword_type(&self, key: &str) -> Option<&'p Ty> {
        lookup(&self.keyword_params.requireds, key)
            .or_else(|| lookup(&self.keyword_params.optionals, key))
    }

    /// `all_keys`: sorted by name.
    pub fn all_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for (k, _) in self
            .keyword_params
            .requireds
            .iter()
            .chain(&self.keyword_params.optionals)
        {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
        keys.sort();
        keys
    }

    /// `all_values`: the distinct value types, sorted by their text.
    pub fn all_values(&self) -> Vec<Ty> {
        let mut values: Vec<Ty> = Vec::new();
        for (_, t) in self
            .keyword_params
            .requireds
            .iter()
            .chain(&self.keyword_params.optionals)
        {
            if !values.contains(t) {
                values.push(t.clone());
            }
        }
        // `sort_by` is not stable in Ruby, but two distinct types with the
        // same text do not occur among one method's keywords in practice.
        values.sort_by_key(|t| t.to_string());
        values
    }

    pub fn possible_key_type(&self) -> Ty {
        let mut types: Vec<Ty> = self
            .all_keys()
            .into_iter()
            .map(|k| Ty::Literal(Lit::Symbol(k.into())))
            .collect();
        if self.rest_type().is_some() {
            types.push(SYMBOL.instance_type(vec![]));
        }
        Ty::union(types)
    }

    pub fn possible_value_type(&self) -> Ty {
        let mut types = self.all_values();
        if let Some(r) = self.rest_type() {
            types.push(r.clone());
        }
        Ty::intersection(types)
    }

    /// `next`.
    pub fn next_arg(&self) -> Option<(ArgItem<'a>, Self)> {
        let Some(node) = self.kwarg_nodes.get(self.index).copied() else {
            let left: Vec<String> = self
                .keyword_params
                .requireds
                .iter()
                .map(|(k, _)| k.clone())
                .filter(|k| !self.consumed_keywords.contains(k))
                .collect();
            if left.is_empty() {
                return None;
            }
            let consumed = self.consumed_plus(&left);
            return Some((
                ArgItem::MissingKeyword { keywords: left },
                self.update(self.index, consumed),
            ));
        };
        match node.ty {
            "pair" => {
                let key_node = node.child_node(0)?;
                let value_node = node.child_node(1)?;
                if key_node.ty == "sym" {
                    let key = key_node
                        .children
                        .first()
                        .and_then(Value::sym)
                        .unwrap_or("")
                        .to_string();
                    if let Some(vt) = self.keyword_type(&key) {
                        Some((
                            ArgItem::ArgTypePairs {
                                pairs: vec![
                                    (key_node, Ty::Literal(Lit::Symbol(key.as_str().into()))),
                                    (value_node, vt.clone()),
                                ],
                            },
                            self.update(self.index + 1, self.consumed_plus(&[key])),
                        ))
                    } else if let Some(vt) = self.rest_type() {
                        Some((
                            ArgItem::ArgTypePairs {
                                pairs: vec![
                                    (key_node, SYMBOL.instance_type(vec![])),
                                    (value_node, vt.clone()),
                                ],
                            },
                            self.update(self.index + 1, self.consumed_plus(&[key])),
                        ))
                    } else {
                        Some((
                            ArgItem::UnexpectedKeyword {
                                keyword: Some(key),
                                node,
                            },
                            self.update(self.index + 1, self.consumed_keywords.clone()),
                        ))
                    }
                } else if !self.all_keys().is_empty() || self.rest_type().is_some() {
                    Some((
                        ArgItem::ArgTypePairs {
                            pairs: vec![
                                (key_node, self.possible_key_type()),
                                (value_node, self.possible_value_type()),
                            ],
                        },
                        self.update(self.index + 1, self.consumed_keywords.clone()),
                    ))
                } else {
                    Some((
                        ArgItem::UnexpectedKeyword {
                            keyword: None,
                            node,
                        },
                        self.update(self.index + 1, self.consumed_keywords.clone()),
                    ))
                }
            }
            "kwsplat" => Some((ArgItem::KeywordSplat { node, ty: None }, self.clone())),
            _ => None,
        }
    }

    /// `consume_keys(keys, node:)`: the types the keys of a record splat
    /// take, or `Err` with the last key no keyword accepts. A key that is
    /// not a symbol matches no keyword.
    pub fn consume_keys(
        &self,
        keys: &[Lit],
        node: &'a Node,
    ) -> (Result<Vec<Ty>, ArgItem<'a>>, Self) {
        let mut consumed = Vec::new();
        let mut types = Vec::new();
        let mut unexpected: Option<Option<String>> = None;
        for key in keys {
            let name = match key {
                Lit::Symbol(s) => Some(&**s),
                _ => None,
            };
            if let Some(t) = name.and_then(|n| self.keyword_type(n)) {
                consumed.push(name.unwrap_or_default().to_string());
                types.push(t.clone());
            } else if let Some(t) = self.rest_type() {
                types.push(t.clone());
            } else {
                // Steep keeps the key itself; a non-symbol key is reported
                // without a keyword name, which no message reads.
                unexpected = Some(name.map(str::to_string));
            }
        }
        let next = self.update(self.index + 1, self.consumed_plus(&consumed));
        match unexpected {
            Some(keyword) => (Err(ArgItem::UnexpectedKeyword { keyword, node }), next),
            None => (Ok(types), next),
        }
    }
}

/// `BlockPassArg`: the `&blk` argument and the block parameter.
#[derive(Clone, Debug)]
pub struct BlockPassArg<'a> {
    pub node: Option<&'a Node>,
    pub block: Option<Block>,
}

impl<'a> BlockPassArg<'a> {
    pub fn no_block(&self) -> bool {
        self.node.is_none() && self.block.is_none()
    }

    pub fn compatible(&self) -> bool {
        match self.node {
            Some(_) => self.block.is_some(),
            None => self.block.as_ref().is_none_or(|b| b.optional),
        }
    }

    pub fn block_missing(&self) -> bool {
        self.node.is_none() && self.block.as_ref().is_some_and(|b| b.required())
    }

    pub fn unexpected_block(&self) -> bool {
        self.node.is_some() && self.block.is_none()
    }

    /// `pair`. Steep raises when the two are incompatible.
    pub fn pair(&self) -> Option<(&'a Node, Function)> {
        assert!(
            self.compatible(),
            "BlockPassArg#pair of an incompatible pair"
        );
        match (self.node, &self.block) {
            (Some(n), Some(b)) => Some((n, b.ty.clone())),
            _ => None,
        }
    }

    /// `proc_type`. Steep raises without a block.
    pub fn proc_type(&self) -> Ty {
        let b = self
            .block
            .as_ref()
            .expect("BlockPassArg#proc_type without a block");
        Ty::Proc(Box::new(Proc {
            ty: b.ty.clone(),
            block: None,
            self_type: b.self_type.clone(),
        }))
    }

    /// `node_type`.
    pub fn node_type(&self) -> Ty {
        let b = self
            .block
            .as_ref()
            .expect("BlockPassArg#node_type without a block");
        if b.optional {
            Ty::union(vec![self.proc_type(), Ty::Nil])
        } else {
            self.proc_type()
        }
    }
}

/// `ForwardedArgs`: a `...` argument and the params it passes to.
#[derive(Clone, Debug)]
pub struct ForwardedArgs<'a> {
    pub node: &'a Node,
    pub params: Params,
}

/// `SendArgs`.
pub struct SendArgs<'a> {
    pub node: &'a Node,
    pub arguments: Vec<&'a Node>,
    params: Params,
    block: Option<Block>,
}

impl<'a> SendArgs<'a> {
    /// `SendArgs.new(node:, arguments:, type:)` with a method type. Steep
    /// raises on an untyped function (`(?) -> T`); this answers `None`.
    pub fn of_method(
        node: &'a Node,
        arguments: Vec<&'a Node>,
        ty: &MethodType,
    ) -> Option<SendArgs<'a>> {
        Some(SendArgs {
            node,
            arguments,
            params: ty.ty.params.clone()?,
            block: ty.block.as_deref().cloned(),
        })
    }

    /// `SendArgs.new(node:, arguments:, type:)` with a proc type.
    pub fn of_proc(node: &'a Node, arguments: Vec<&'a Node>, ty: &Proc) -> Option<SendArgs<'a>> {
        Some(SendArgs {
            node,
            arguments,
            params: ty.ty.params.clone()?,
            block: ty.block.clone(),
        })
    }

    pub fn params(&self) -> &Params {
        &self.params
    }

    pub fn block(&self) -> Option<&Block> {
        self.block.as_ref()
    }

    fn keyword_params_empty(&self) -> bool {
        self.params.keywords.is_empty()
    }

    /// `kwargs_node`.
    pub fn kwargs_node(&self) -> Option<&'a Node> {
        if self.keyword_params_empty() {
            None
        } else {
            self.arguments.iter().copied().find(|n| n.ty == "kwargs")
        }
    }

    /// `positional_arg`.
    pub fn positional_arg(&self) -> PositionalArgs<'a, '_> {
        let kw_empty = self.keyword_params_empty();
        let args = self
            .arguments
            .iter()
            .copied()
            .take_while(|n| n.ty != "block_pass" && (kw_empty || n.ty != "kwargs"))
            .collect();
        PositionalArgs {
            args,
            index: 0,
            positional_params: &self.params.positional,
        }
    }

    pub fn forwarded_args_node(&self) -> Option<&'a Node> {
        self.arguments
            .iter()
            .copied()
            .find(|n| n.ty == "forwarded_args")
    }

    /// `keyword_args`.
    pub fn keyword_args(&self) -> KeywordArgs<'a, '_> {
        KeywordArgs {
            kwarg_nodes: self
                .kwargs_node()
                .map(|n| n.children.iter().filter_map(Value::node).collect())
                .unwrap_or_default(),
            keyword_params: &self.params.keywords,
            index: 0,
            consumed_keywords: Vec::new(),
        }
    }

    /// `block_pass_arg`.
    pub fn block_pass_arg(&self) -> BlockPassArg<'a> {
        BlockPassArg {
            node: self
                .arguments
                .iter()
                .copied()
                .find(|n| n.ty == "block_pass"),
            block: self.block.clone(),
        }
    }

    /// `each`: every item, in Steep's order, then the forwarded args and
    /// the arity diagnostics. The callback must set the type of each
    /// splat item it receives; Steep raises when one is left unset, and
    /// so does this.
    pub fn each(
        &self,
        mut f: impl FnMut(&mut ArgItem<'a>),
    ) -> (Option<ForwardedArgs<'a>>, Vec<RubyDiagnostic>) {
        let mut errors: Vec<ArgItem<'a>> = Vec::new();
        let yield_item = |item: ArgItem<'a>, f: &mut dyn FnMut(&mut ArgItem<'a>)| -> ArgItem<'a> {
            let mut item = item;
            f(&mut item);
            item
        };

        let first = self.positional_arg();
        let mut last_positional = first.clone();
        let mut args = first;
        while let Some((value, next)) = args.next_arg() {
            args = next;
            let value = yield_item(value, &mut f);
            match &value {
                ArgItem::PositionalSplat { node, ty } => match ty {
                    None => panic!("SendArgs#each: a splat's type was not set"),
                    Some(Ty::Tuple(types)) => {
                        let (ts, rest) = args.consume(types.len(), node);
                        args = rest;
                        match ts {
                            Ok(ps) => {
                                let ty = Ty::Tuple(ps.iter().map(|p| p.ty().clone()).collect());
                                yield_item(ArgItem::NodeTypePair { node, ty }, &mut f);
                            }
                            Err(e) => {
                                errors.push(e.clone());
                                yield_item(e, &mut f);
                            }
                        }
                    }
                    Some(_) => {
                        match args.uniform_type() {
                            Some(t) => {
                                for n in args.following_args().to_vec() {
                                    yield_item(
                                        ArgItem::NodeTypePair {
                                            node: n,
                                            ty: t.clone(),
                                        },
                                        &mut f,
                                    );
                                }
                            }
                            None => {
                                for n in args.following_args().to_vec() {
                                    let arg = ArgItem::UnexpectedArg { node: n };
                                    yield_item(arg.clone(), &mut f);
                                    errors.push(arg);
                                }
                            }
                        }
                        break;
                    }
                },
                ArgItem::UnexpectedArg { .. } | ArgItem::MissingArg { .. } => {
                    errors.push(value.clone())
                }
                _ => {}
            }
            last_positional = args.clone();
        }

        let mut forwarded = None;
        if let Some(fag) = self.forwarded_args_node() {
            forwarded = Some(ForwardedArgs {
                node: fag,
                params: Params {
                    positional: last_positional.positional_params.to_vec(),
                    keywords: self.params.keywords.clone(),
                },
            });
        } else {
            let mut args = self.keyword_args();
            while let Some((a, next)) = args.next_arg() {
                args = next;
                if matches!(
                    a,
                    ArgItem::MissingKeyword { .. } | ArgItem::UnexpectedKeyword { .. }
                ) {
                    errors.push(a.clone());
                }
                let a = yield_item(a, &mut f);
                if let ArgItem::KeywordSplat { node, ty } = &a {
                    match ty {
                        None => panic!("SendArgs#each: a keyword splat's type was not set"),
                        Some(Ty::Record(record)) => {
                            let keys: Vec<Lit> =
                                record.elements.iter().map(|(k, _)| k.clone()).collect();
                            let (ts, rest) = args.consume_keys(&keys, node);
                            args = rest;
                            match ts {
                                Err(e) => {
                                    yield_item(e.clone(), &mut f);
                                    errors.push(e);
                                }
                                Ok(ts) => {
                                    let record = Ty::Record(Box::new(Record {
                                        elements: keys.iter().cloned().zip(ts).collect(),
                                        required_keys: keys.clone(),
                                    }));
                                    yield_item(
                                        ArgItem::ArgTypePairs {
                                            pairs: vec![(node, record)],
                                        },
                                        &mut f,
                                    );
                                }
                            }
                        }
                        Some(_) => {
                            args = args.update(args.index + 1, args.consumed_keywords.clone());
                            if args.rest_type().is_some() {
                                let ty = HASH.instance_type(vec![
                                    SYMBOL.instance_type(vec![]),
                                    args.possible_value_type(),
                                ]);
                                yield_item(
                                    ArgItem::ArgTypePairs {
                                        pairs: vec![(node, ty)],
                                    },
                                    &mut f,
                                );
                            } else {
                                yield_item(
                                    ArgItem::UnexpectedKeyword {
                                        keyword: None,
                                        node,
                                    },
                                    &mut f,
                                );
                            }
                        }
                    }
                }
            }
        }

        let mut diagnostics = Vec::new();
        let mut missing_keywords: Vec<String> = Vec::new();
        for error in errors {
            match error {
                ArgItem::UnexpectedKeyword { node, .. } => {
                    diagnostics.push(RubyDiagnostic::new(node, Kind::UnexpectedKeywordArgument));
                }
                ArgItem::MissingKeyword { keywords } => missing_keywords.extend(keywords),
                ArgItem::UnexpectedArg { node } => {
                    if node.ty == "kwargs" {
                        for kwarg in node.children.iter().filter_map(Value::node) {
                            if kwarg.ty == "pair" {
                                diagnostics.push(RubyDiagnostic::new(
                                    kwarg,
                                    Kind::UnexpectedKeywordArgument,
                                ));
                            }
                        }
                    } else {
                        diagnostics.push(RubyDiagnostic::new(
                            node,
                            Kind::UnexpectedPositionalArgument,
                        ));
                    }
                }
                ArgItem::MissingArg { .. } => {
                    diagnostics.push(RubyDiagnostic::new(
                        self.node,
                        Kind::InsufficientPositionalArguments,
                    ));
                }
                _ => {}
            }
        }
        if !missing_keywords.is_empty() {
            diagnostics.push(RubyDiagnostic::new(
                self.node,
                Kind::InsufficientKeywordArguments { missing_keywords },
            ));
        }
        (forwarded, diagnostics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Factory;
    use crate::types::debug::{parse_method_type, parse_type};
    use crate::types::declared::Declared;

    /// Runs `each` on the call in `call` against `method_type`, giving each
    /// splat the type `splat`, and returns the items and diagnostics as text.
    fn run(call: &str, method_type: &str, splat: &str) -> (Vec<String>, Vec<String>) {
        let declared = Declared::new(&[]);
        let factory = Factory::new(&declared);
        let mt = factory.method_type(&parse_method_type(method_type, &[]).unwrap());
        let splat_type = factory.ty(&parse_type(splat, &[]).unwrap());
        let node = crate::ruby::translate::parse(call.as_bytes(), "a.rb")
            .unwrap()
            .unwrap();
        let args: Vec<&Node> = node.children[2..].iter().filter_map(Value::node).collect();
        let send_args = SendArgs::of_method(&node, args, &mt).unwrap();
        let mut items = Vec::new();
        let (_, diagnostics) = send_args.each(|item| {
            match item {
                ArgItem::PositionalSplat { ty, .. } | ArgItem::KeywordSplat { ty, .. } => {
                    *ty = Some(splat_type.clone())
                }
                _ => {}
            }
            items.push(describe(item));
        });
        (items, diagnostics.iter().map(|d| d.header_line()).collect())
    }

    fn src(n: &Node) -> String {
        let e = n.expression().unwrap();
        format!("{}@{}", n.ty, e.start)
    }

    fn describe(item: &ArgItem<'_>) -> String {
        match item {
            ArgItem::NodeParamPair { node, param } => format!("pair {} {}", src(node), param.ty()),
            ArgItem::NodeTypePair { node, ty } => format!("type {} {ty}", src(node)),
            ArgItem::PositionalSplat { node, .. } => format!("splat {}", src(node)),
            ArgItem::UnexpectedArg { node } => format!("unexpected {}", src(node)),
            ArgItem::MissingArg { params } => format!("missing {}", params.len()),
            ArgItem::ArgTypePairs { pairs } => format!(
                "kw {}",
                pairs
                    .iter()
                    .map(|(n, t)| format!("{}:{t}", src(n)))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            ArgItem::KeywordSplat { node, .. } => format!("kwsplat {}", src(node)),
            ArgItem::UnexpectedKeyword { keyword, node } => {
                format!("unexpected-kw {keyword:?} {}", src(node))
            }
            ArgItem::MissingKeyword { keywords } => format!("missing-kw {keywords:?}"),
        }
    }

    #[test]
    fn pairs_positional_and_keyword_arguments() {
        let (items, diags) = run(
            "f(1, 2, k: 3)",
            "(Integer, ?String, k: Symbol) -> void",
            "untyped",
        );
        assert_eq!(
            items,
            [
                "pair int@2 Integer",
                "pair int@5 String",
                "kw sym@8::k int@11:Symbol"
            ]
        );
        assert!(diags.is_empty());
    }

    #[test]
    fn reports_missing_and_unexpected_arguments() {
        let (_, diags) = run("f()", "(Integer, k: Symbol) -> void", "untyped");
        assert_eq!(
            diags,
            [
                "More positional arguments are required",
                "More keyword arguments are required: k"
            ]
        );
        let (items, diags) = run("f(1, 2, j: 3)", "(Integer) -> void", "untyped");
        assert_eq!(items[1], "unexpected int@5");
        assert_eq!(
            diags,
            [
                "Unexpected positional argument",
                "Unexpected keyword argument"
            ]
        );
    }

    #[test]
    fn a_tuple_splat_takes_one_parameter_per_element() {
        let (items, diags) = run("f(*a)", "(Integer, String) -> void", "[Integer, String]");
        assert_eq!(items, ["splat splat@2", "type splat@2 [Integer, String]"]);
        assert!(diags.is_empty());
        let (items, _) = run("f(*a)", "(*Integer) -> void", "Array[Integer]");
        assert_eq!(items, ["splat splat@2", "type splat@2 Integer"]);
    }

    #[test]
    fn a_record_splat_takes_its_keywords() {
        let (items, diags) = run(
            "f(**h)",
            "(a: Integer, ?b: String) -> void",
            "{ a: Integer }",
        );
        assert_eq!(
            items,
            ["kwsplat kwsplat@2", "kw kwsplat@2:{ :a => Integer }"]
        );
        assert!(diags.is_empty());
    }
}
