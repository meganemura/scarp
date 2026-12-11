//! Steep's `TypeInference::BlockParams` (`block_params.rb`): the
//! parameters of a block, the params type they describe, and the type each
//! parameter variable gets from the block type a call passes.
//!
//! The boundary: it reads an `args` node and the annotations on the block,
//! and pairs parameters with types; it types no node.

use crate::annotation::collection::Collection;
use crate::ruby::ast::{Node, Value};
use crate::types::builtin::ARRAY;
use crate::types::{Block, Factory, Params, Proc, Ty};

use super::node_key;

/// `BlockParams::Param`.
#[derive(Clone, Debug)]
pub struct Param<'a> {
    pub var: Option<String>,
    pub ty: Option<Ty>,
    pub value: Option<&'a Node>,
    pub node: &'a Node,
}

impl PartialEq for Param<'_> {
    /// Steep compares nodes with `Parser::AST::Node#==`.
    fn eq(&self, o: &Param<'_>) -> bool {
        self.var == o.var
            && self.ty == o.ty
            && match (self.value, o.value) {
                (Some(a), Some(b)) => node_key::same(a, b),
                (None, None) => true,
                _ => false,
            }
            && node_key::same(self.node, o.node)
    }
}

/// `BlockParams::MultipleParam`: a destructuring parameter, `(a, b)`.
#[derive(Clone, Debug)]
pub struct MultipleParam<'a> {
    pub node: &'a Node,
    pub params: Vec<AnyParam<'a>>,
}

impl PartialEq for MultipleParam<'_> {
    fn eq(&self, o: &MultipleParam<'_>) -> bool {
        node_key::same(self.node, o.node) && self.params == o.params
    }
}

/// `Param | MultipleParam`.
#[derive(Clone, Debug, PartialEq)]
pub enum AnyParam<'a> {
    Single(Param<'a>),
    Multiple(MultipleParam<'a>),
}

impl<'a> AnyParam<'a> {
    pub fn node(&self) -> &'a Node {
        match self {
            AnyParam::Single(p) => p.node,
            AnyParam::Multiple(m) => m.node,
        }
    }

    /// `type`: a multiple parameter's type is the tuple of its parts, or
    /// `None` when a part has none.
    pub fn ty(&self) -> Option<Ty> {
        match self {
            AnyParam::Single(p) => p.ty.clone(),
            AnyParam::Multiple(m) => m.ty(),
        }
    }

    /// `each_param`: the single parameters, depth first.
    pub fn each_param(&self) -> Vec<&Param<'a>> {
        match self {
            AnyParam::Single(p) => vec![p],
            AnyParam::Multiple(m) => m.each_param(),
        }
    }
}

impl<'a> MultipleParam<'a> {
    pub fn each_param(&self) -> Vec<&Param<'a>> {
        self.params.iter().flat_map(AnyParam::each_param).collect()
    }

    /// `variable_types`: each named variable and its annotated type.
    pub fn variable_types(&self) -> Vec<(String, Option<Ty>)> {
        let mut out: Vec<(String, Option<Ty>)> = Vec::new();
        for p in self.each_param() {
            let Some(v) = &p.var else { continue };
            match out.iter_mut().find(|(n, _)| n == v) {
                Some(e) => e.1 = p.ty.clone(),
                None => out.push((v.clone(), p.ty.clone())),
            }
        }
        out
    }

    pub fn ty(&self) -> Option<Ty> {
        let types: Option<Vec<Ty>> = self.params.iter().map(AnyParam::ty).collect();
        types.map(|ts| Ty::Tuple(ts.into()))
    }
}

/// `BlockParams`.
#[derive(Clone, Debug)]
pub struct BlockParams<'a> {
    pub leading_params: Vec<AnyParam<'a>>,
    pub optional_params: Vec<AnyParam<'a>>,
    pub rest_param: Option<AnyParam<'a>>,
    pub trailing_params: Vec<AnyParam<'a>>,
    pub block_param: Option<AnyParam<'a>>,
}

fn first_sym(n: &Node) -> Option<String> {
    n.children.first().and_then(Value::sym).map(str::to_string)
}

impl<'a> BlockParams<'a> {
    /// `params`: every parameter, in order.
    pub fn params(&self) -> Vec<&AnyParam<'a>> {
        let mut out: Vec<&AnyParam<'a>> = Vec::new();
        out.extend(&self.leading_params);
        out.extend(&self.optional_params);
        out.extend(&self.rest_param);
        out.extend(&self.trailing_params);
        out.extend(&self.block_param);
        out
    }

    /// `each_single_param`.
    pub fn each_single_param(&self) -> Vec<&Param<'a>> {
        self.params()
            .into_iter()
            .flat_map(AnyParam::each_param)
            .collect()
    }

    /// `BlockParams.from_node(node, annotations:)`.
    pub fn from_node(node: &'a Node, annotations: &Collection<'_>) -> BlockParams<'a> {
        let mut leading = Vec::new();
        let mut optional = Vec::new();
        let mut rest = None;
        let mut trailing = Vec::new();
        let mut block = None;
        // Which list a plain parameter joins: leading until an optional or
        // rest parameter is seen, trailing after.
        let mut to_trailing = false;
        for arg in node.children.iter().filter_map(Value::node) {
            let push = |p: AnyParam<'a>,
                        leading: &mut Vec<AnyParam<'a>>,
                        trailing: &mut Vec<AnyParam<'a>>,
                        to_trailing: bool| {
                if to_trailing {
                    trailing.push(p)
                } else {
                    leading.push(p)
                }
            };
            if arg.ty == "mlhs" || (arg.ty == "procarg0" && arg.children.len() > 1) {
                push(
                    AnyParam::Multiple(from_multiple(arg, annotations)),
                    &mut leading,
                    &mut trailing,
                    to_trailing,
                );
                continue;
            }
            let var = first_sym(arg);
            let ty = var.as_deref().and_then(|v| annotations.lvar_type(v));
            let single = |var: Option<String>, ty: Option<Ty>, value: Option<&'a Node>| {
                AnyParam::Single(Param {
                    var,
                    ty,
                    value,
                    node: arg,
                })
            };
            match arg.ty {
                "arg" => push(
                    single(var, ty, None),
                    &mut leading,
                    &mut trailing,
                    to_trailing,
                ),
                "procarg0" => {
                    // The parser gem's procarg0 holds a symbol, or an arg
                    // node that holds it.
                    let var = var.or_else(|| arg.child_node(0).and_then(first_sym));
                    let ty = var.as_deref().and_then(|v| annotations.lvar_type(v));
                    push(
                        single(var, ty, None),
                        &mut leading,
                        &mut trailing,
                        to_trailing,
                    );
                }
                "optarg" => {
                    to_trailing = true;
                    let value = arg.children.last().and_then(Value::node);
                    optional.push(single(var, ty, value));
                }
                "restarg" => {
                    to_trailing = true;
                    rest = Some(single(var, ty, None));
                }
                "blockarg" => {
                    block = Some(single(var, ty, None));
                    break;
                }
                _ => {}
            }
        }
        BlockParams {
            leading_params: leading,
            optional_params: optional,
            rest_param: rest,
            trailing_params: trailing,
            block_param: block,
        }
    }

    /// `params_type(hint:)`.
    pub fn params_type(&self, hint: Option<&Params>) -> Params {
        self.params_type0(hint)
            .or_else(|| self.params_type0(None))
            .expect("params_type without a hint always answers")
    }

    fn params_type0(&self, hint: Option<&Params>) -> Option<Params> {
        let types =
            |ps: &[AnyParam<'a>]| -> Vec<Option<Ty>> { ps.iter().map(AnyParam::ty).collect() };
        let fill = |own: Vec<Option<Ty>>, h: &[&Ty]| -> Vec<Ty> {
            own.into_iter()
                .enumerate()
                .map(|(i, t)| t.unwrap_or_else(|| h[i].clone()))
                .collect()
        };
        let array_arg = |t: &Ty| -> Option<Ty> {
            ARRAY.instance_type_of(t).and_then(|t| match t {
                Ty::Name { args, .. } => args.first().cloned(),
                _ => None,
            })
        };
        let (leadings, optionals, rest);
        match hint {
            Some(hint) => {
                let hreq = hint.required();
                let hopt = hint.optional();
                let hrest = hint.rest();
                let lp = types(&self.leading_params);
                leadings = if lp.len() == hreq.len() {
                    fill(lp, &hreq)
                } else if hrest.is_none() && hopt.is_empty() && lp.len() > hreq.len() {
                    fill(lp.into_iter().take(hreq.len()).collect(), &hreq)
                } else if hrest.is_none() && hopt.is_empty() && lp.len() < hreq.len() {
                    let n = lp.len();
                    let mut v = fill(lp, &hreq);
                    v.extend(hreq[n..].iter().map(|t| (*t).clone()));
                    v
                } else {
                    return None;
                };
                let op = types(&self.optional_params);
                optionals = if op.len() == hopt.len() {
                    fill(op, &hopt)
                } else if hrest.is_none() && op.len() > hopt.len() {
                    fill(op.into_iter().take(hopt.len()).collect(), &hopt)
                } else if hrest.is_none() && op.len() < hopt.len() {
                    let n = op.len();
                    let mut v = fill(op, &hopt);
                    v.extend(hopt[n..].iter().map(|t| (*t).clone()));
                    v
                } else {
                    return None;
                };
                rest = match (&self.rest_param, hrest) {
                    (Some(r), Some(hr)) => Some(
                        r.ty()
                            .as_ref()
                            .and_then(array_arg)
                            .unwrap_or_else(|| hr.clone()),
                    ),
                    _ => None,
                };
            }
            None => {
                leadings = types(&self.leading_params)
                    .into_iter()
                    .map(|t| t.unwrap_or(Ty::Any))
                    .collect();
                optionals = types(&self.optional_params)
                    .into_iter()
                    .map(|t| t.unwrap_or(Ty::Any))
                    .collect();
                rest = self
                    .rest_param
                    .as_ref()
                    .map(|r| r.ty().as_ref().and_then(array_arg).unwrap_or(Ty::Any));
            }
        }
        Some(Params::build(
            leadings,
            optionals,
            rest,
            Vec::new(),
            Vec::new(),
            None,
        ))
    }

    /// `zip(params_type, block, factory:)`: each parameter and the type its
    /// variable gets. Steep logs an error for trailing parameters and goes
    /// on without them in the typed branches; so does this, without the log.
    pub fn zip(
        &self,
        params_type: Option<&Params>,
        block: Option<&Block>,
        factory: &Factory<'_>,
    ) -> Vec<(AnyParam<'a>, Ty)> {
        let mut zip: Vec<(AnyParam<'a>, Ty)> = Vec::new();
        let is_rest = |p: &AnyParam<'a>| self.rest_param.as_ref() == Some(p);

        let params_type = match params_type {
            Some(pt) if !untyped_args(pt) => pt,
            _ => {
                for p in self.params() {
                    let t = if is_rest(p) {
                        ARRAY.instance_type(vec![Ty::Any])
                    } else {
                        Ty::Any
                    };
                    zip.push((p.clone(), t));
                }
                return zip;
            }
        };

        let lead_opt: Vec<&AnyParam<'a>> = self
            .leading_params
            .iter()
            .chain(&self.optional_params)
            .collect();
        let expanded = if self.expandable() {
            expandable_params(params_type, factory)
        } else {
            None
        };
        match expanded {
            Some(ty) => {
                if let Some(Ty::Name { args, .. }) = ARRAY.instance_type_of(&ty) {
                    let type_arg = args[0].clone();
                    for p in self.params() {
                        let t = if is_rest(p) {
                            ARRAY.instance_type(vec![type_arg.clone()])
                        } else {
                            Ty::union(vec![type_arg.clone(), Ty::Nil])
                        };
                        zip.push((p.clone(), t));
                    }
                } else if let Ty::Tuple(types) = &ty {
                    let mut types = types.iter().cloned();
                    for p in &lead_opt {
                        zip.push(((*p).clone(), types.next().unwrap_or(Ty::Nil)));
                    }
                    if let Some(r) = &self.rest_param {
                        let left: Vec<Ty> = types.collect();
                        if left.is_empty() {
                            zip.push((r.clone(), Ty::Nil));
                        } else {
                            zip.push((r.clone(), ARRAY.instance_type(vec![Ty::union(left)])));
                        }
                    }
                }
            }
            None => {
                let mut types = params_type
                    .flat_unnamed_params()
                    .into_iter()
                    .map(|(_, t)| t.clone());
                let rest = params_type.rest().cloned();
                for p in &lead_opt {
                    let t = types.next().or_else(|| rest.clone()).unwrap_or(Ty::Nil);
                    zip.push(((*p).clone(), t));
                }
                if let Some(r) = &self.rest_param {
                    let mut members: Vec<Ty> = types.collect();
                    if members.is_empty() {
                        zip.push((
                            r.clone(),
                            ARRAY.instance_type(vec![rest.unwrap_or(Ty::Any)]),
                        ));
                    } else {
                        members.extend(rest);
                        zip.push((r.clone(), ARRAY.instance_type(vec![Ty::union(members)])));
                    }
                }
            }
        }

        if let Some(bp) = &self.block_param {
            let t = match block {
                Some(b) => {
                    let proc_type = Ty::Proc(Box::new(Proc {
                        ty: b.ty.clone(),
                        block: None,
                        self_type: b.self_type.clone(),
                    }));
                    if b.optional {
                        Ty::union(vec![proc_type, Ty::Nil])
                    } else {
                        proc_type
                    }
                }
                None => Ty::Nil,
            };
            zip.push((bp.clone(), t));
        }
        zip
    }

    /// `expandable?`: whether a single array or tuple argument spreads over
    /// the parameters.
    pub fn expandable(&self) -> bool {
        let lt = self.leading_params.len() + self.trailing_params.len();
        let params = self.params();
        lt > 1
            || (lt > 0 && self.rest_param.is_some())
            || (params.len() == 1 && params[0].node().ty == "arg")
    }
}

/// `expandable_params?(params_type, factory)`.
fn expandable_params(params_type: &Params, factory: &Factory<'_>) -> Option<Ty> {
    if params_type.flat_unnamed_params().len() != 1 {
        return None;
    }
    let t = params_type.required().first().copied()?.clone();
    let t = factory.deep_expand_alias(&t).unwrap_or(t);
    match &t {
        Ty::Tuple(_) => Some(t),
        Ty::Name { .. } => ARRAY.instance_type_of(&t).cloned(),
        _ => None,
    }
}

/// `untyped_args?(params)`: one positional parameter, `untyped`.
fn untyped_args(params: &Params) -> bool {
    let flat = params.flat_unnamed_params();
    flat.len() == 1 && matches!(flat[0].1, Ty::Any)
}

/// `BlockParams.from_multiple(node, annotations)`.
fn from_multiple<'a>(node: &'a Node, annotations: &Collection<'_>) -> MultipleParam<'a> {
    let mut params = Vec::new();
    for child in node.children.iter().filter_map(Value::node) {
        if child.ty == "mlhs" {
            params.push(AnyParam::Multiple(from_multiple(child, annotations)));
        } else {
            let var = first_sym(child);
            let ty = var.as_deref().and_then(|v| annotations.lvar_type(v));
            params.push(AnyParam::Single(Param {
                var,
                ty,
                value: None,
                node: child,
            }));
        }
    }
    MultipleParam { node, params }
}
