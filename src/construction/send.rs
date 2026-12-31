//! Method calls: `synthesize_sendish`, `type_send`, `type_send_interface`,
//! `try_special_method`, `type_method_call`, `try_method_type`, and the
//! argument checks `type_check_untyped_args`, `type_check_args`, and
//! `type_check_argument`.
//!
//! The boundary: it reads shapes through the interface builder and
//! solves type variables through the subtyping check; blocks are typed by
//! `block.rs`. Each overload is tried in a child typing, and only the one
//! Steep keeps is saved.

use std::rc::Rc;

use super::helpers::literal_of;
use super::{Pair, TypeConstruction};
use crate::diagnostic::ruby::{Kind, RubyDiagnostic};
use crate::method_name::MethodName;
use crate::narrow_values::Class;
use crate::rbs::ast::{Member, MethodKind};
use crate::ruby::ast::Map;
use crate::ruby::ast::{Node, TypeComment, Value};
use crate::ruby::node_helper::{deconstruct_send_node, value_node};
use crate::type_inference::block_params::{AnyParam, BlockParams};
use crate::type_inference::context::{ForwardArgType, TypeVariableContext};
use crate::type_inference::method_call::{CallKind, MethodCall, MethodDecl};
use crate::type_inference::send_args::{ArgItem, SendArgs};
use crate::types::builtin::{ARRAY, HASH, INTEGER, STRING, SYMBOL};
use crate::types::subtyping::relation::Relation;
use crate::types::subtyping::{Constraints, VariableVariance};
use crate::types::{
    Entry, FreeVar, FreeVars, Lit, MethodOverload, MethodType, Params, Substitution, Ty, TypeParam,
};

/// `KNOWN_PURE_METHODS`.
const KNOWN_PURE_METHODS: [&str; 2] = ["::Array#[]", "::Hash#[]"];
/// The most combinations of a union's overloads that are joined before the call is looked at,
/// as Steep joins them. A join draws fresh type variables, whose numbers a diagnostic can
/// print, so a union that Steep handles in a moment is joined as Steep joins it.
const JOINED_AT_ONCE: usize = 1000;

/// `KERNEL_BLOCK_GIVEN`.
const KERNEL_BLOCK_GIVEN: &str = "::Kernel#block_given?";

/// `MethodOverload#method_decls(name)`: the declaration each definition of
/// the overload makes. `new` names the class's singleton method when the
/// definition is `initialize`.
pub fn method_decls(overload: &MethodOverload, name: &str) -> Vec<MethodDecl> {
    overload
        .method_defs
        .iter()
        .map(|defn| {
            let type_name = defn
                .implemented_in
                .clone()
                .unwrap_or_else(|| defn.defined_in.clone());
            let member = defn.member.member();
            let initialize =
                matches!(member, Member::MethodDefinition { name: n, .. } if n == "initialize");
            let method_name = if name == "new" && initialize {
                MethodName::Singleton {
                    type_name,
                    method_name: name.to_string(),
                }
            } else {
                let kind = match member {
                    Member::MethodDefinition { kind, .. }
                    | Member::Attribute { kind, .. }
                    | Member::Alias { kind, .. } => Some(*kind),
                    _ => None,
                };
                if kind == Some(MethodKind::Singleton) {
                    MethodName::Singleton {
                        type_name: defn.defined_in.clone(),
                        method_name: name.to_string(),
                    }
                } else {
                    MethodName::Instance {
                        type_name: defn.defined_in.clone(),
                        method_name: name.to_string(),
                    }
                }
            };
            MethodDecl {
                method_name,
                method_def: defn.clone(),
            }
        })
        .collect()
}

/// `method_decls(...).to_set`: the declarations without repeats.
fn decl_set(overload: &MethodOverload, name: &str) -> Vec<MethodDecl> {
    let mut out: Vec<MethodDecl> = Vec::new();
    for d in method_decls(overload, name) {
        if !out.iter().any(|o| {
            o.method_name == d.method_name && std::sync::Arc::ptr_eq(&o.method_def, &d.method_def)
        }) {
            out.push(d);
        }
    }
    out
}

fn sym(node: &Node, i: usize) -> &str {
    node.children.get(i).and_then(Value::sym).unwrap_or("")
}

/// A synthetic parameter node of a numbered or `it` block; it has no
/// location, as Steep's `Parser::AST::Node.new` has none.
fn param_node(ty: &'static str, name: &str) -> Node {
    Node::new(ty, vec![Value::Sym(name.to_string())], Map::none())
}

/// The variables of a free variable set that are type variables.
fn var_names(fvs: impl IntoIterator<Item = FreeVar>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in fvs {
        if let FreeVar::Var(n) = v
            && !out.contains(&n)
        {
            out.push(n);
        }
    }
    out
}

/// `param_variable?(method_type, var)`: whether the parameters, the block's parameters, or the
/// block's `self` hold the variable, so that it is solved before the block's body.
fn param_variable(method_type: &MethodType, var: &str) -> bool {
    let holds = |fvs: FreeVars| fvs.contains(&FreeVar::Var(var.to_string()));
    let params = |p: &Option<Params>| p.as_ref().is_some_and(|p| holds(p.free_variables()));
    params(&method_type.ty.params)
        || method_type.block.as_ref().is_some_and(|b| {
            params(&b.ty.params)
                || b.self_type
                    .as_ref()
                    .is_some_and(|t| holds(t.free_variables()))
        })
}

/// The class alone, where the type is a union that names it.
fn only(ty: &Ty, class: Class) -> Option<Ty> {
    let class = match class {
        Class::Integer => &INTEGER,
        Class::String => &STRING,
        Class::Symbol => &SYMBOL,
    };
    match ty {
        Ty::Union(all) => all
            .iter()
            .find(|one| class.instance_type_of(one).is_some())
            .cloned(),
        _ => None,
    }
}

/// Whether every value of the type is an Integer.
fn integer(ty: &Ty) -> bool {
    match ty {
        Ty::Literal(Lit::Integer(_)) => true,
        _ => INTEGER.instance_type_of(ty).is_some(),
    }
}

impl<'c, 'a> TypeConstruction<'c, 'a> {
    /// `synthesize_sendish(node, hint:, tapp:)`, and what `narrow_values` knows of the call.
    pub fn synthesize_sendish(
        &self,
        node: &'a Node,
        hint: Option<&Ty>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
    ) -> Pair<'c, 'a> {
        let pair = self.steeps_sendish(node, hint, tapp);
        if crate::narrow_values::divides_by_zero(node)
            && node
                .child_node(0)
                .is_some_and(|receiver| self.typing.type_of(receiver).is_ok_and(|ty| integer(&ty)))
        {
            let method = node.children[1].sym().unwrap_or("").to_owned();
            self.add_error(RubyDiagnostic::new(node, Kind::ZeroDivision { method }));
        }
        if crate::narrow_values::gives_nil(node) {
            return pair.constr.add_typing(node, Ty::Nil);
        }
        if let Some(class) = crate::narrow_values::gives(node)
            && let Ok(now) = self.typing.type_of(node)
            && let Some(ty) = only(&now, class)
        {
            return pair.constr.add_typing(node, ty);
        }
        pair
    }

    fn steeps_sendish(
        &self,
        node: &'a Node,
        hint: Option<&Ty>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
    ) -> Pair<'c, 'a> {
        match node.ty {
            "send" => self.type_send(node, node, None, None, false, tapp, hint),
            "csend" => {
                let pair = self.type_send(node, node, None, None, true, tapp, hint);
                let send_type = pair.ty();
                let constr = pair.constr;
                let env = self
                    .type_env()
                    .join(&[constr.type_env().clone(), self.type_env().clone()]);
                constr
                    .update_type_env(env)
                    .add_typing(node, Self::union_type(vec![send_type, Ty::Nil]))
            }
            "block" => {
                let send_node = node.child_node(0).expect("block call");
                let params = node.child_node(1);
                let body = node.child_node(2);
                if send_node.ty == "lambda" {
                    self.type_lambda(node, params.expect("block params"), body, hint)
                } else {
                    self.type_send(
                        node,
                        send_node,
                        params,
                        body,
                        send_node.ty == "csend",
                        tapp,
                        hint,
                    )
                }
            }
            "numblock" | "itblock" => {
                let send_node = node.child_node(0).expect("block call");
                let body = node.child_node(2);
                let arg_nodes: Vec<Value> = if node.ty == "itblock" {
                    vec![param_node("procarg0", "it").into()]
                } else {
                    let max_num = match node.children.get(1) {
                        Some(Value::Int(n)) => n.parse::<usize>().unwrap_or(1),
                        _ => 1,
                    };
                    if max_num == 1 {
                        vec![param_node("procarg0", "_1").into()]
                    } else {
                        (1..=max_num)
                            .map(|i| param_node("arg", &format!("_{i}")).into())
                            .collect()
                    }
                };
                let params = self.alloc(Node::new("args", arg_nodes, Map::none()));
                if send_node.ty == "lambda" {
                    self.type_lambda(node, params, body, hint)
                } else {
                    self.type_send(
                        node,
                        send_node,
                        Some(params),
                        body,
                        send_node.ty == "csend",
                        tapp,
                        hint,
                    )
                }
            }
            // Steep raises on any other node; `synthesize` gives none.
            _ => self.type_any_rec(node, false),
        }
    }

    /// `pure_send?(call, receiver, arguments)`.
    fn pure_send(
        &self,
        call: &MethodCall<'a>,
        receiver: Option<&'a Node>,
        arguments: &[&'a Node],
    ) -> bool {
        if !matches!(call.node.ty, "send" | "csend") {
            return false;
        }
        let known = call
            .method_decls()
            .iter()
            .all(|d| KNOWN_PURE_METHODS.contains(&d.method_name.to_string().as_str()));
        if !(call.is_pure() || known) {
            return false;
        }
        arguments
            .iter()
            .copied()
            .chain(receiver)
            .all(|n| value_node(n) || self.type_env().node(n).is_some())
    }

    /// `deprecated_send?(call)`: the message of the first deprecated
    /// declaration the call used.
    fn deprecated_send(call: &MethodCall<'a>) -> Option<Option<String>> {
        if !matches!(call.node.ty, "send" | "csend") {
            return None;
        }
        call.method_decls().iter().find_map(|d| {
            let annotations: Vec<_> = d.method_def.annotations().cloned().collect();
            crate::signature::validator::deprecated_annotation(&annotations)
        })
    }

    /// `type_send(node, send_node:, block_params:, block_body:, unwrap:,
    /// tapp:, hint:)`.
    #[allow(clippy::too_many_arguments)]
    pub fn type_send(
        &self,
        node: &'a Node,
        send_node: &'a Node,
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        unwrap: bool,
        tapp: Option<(&'a TypeComment, &'a Node)>,
        hint: Option<&Ty>,
    ) -> Pair<'c, 'a> {
        let (receiver, method_name, arguments, recv_type, constr): (
            Option<&'a Node>,
            String,
            Vec<&'a Node>,
            Ty,
            TypeConstruction<'c, 'a>,
        ) = match send_node.ty {
            "super" | "zsuper" => {
                // `method_context!.name`: a `super` outside any method
                // raises, as in `synthesize`.
                let mc = self.method_context_or_raise();
                let name = mc.name.as_ref().map(|n| n.method_name().to_string());
                match (name, mc.super_method.as_ref()) {
                    (Some(name), Some(_)) => {
                        let args = send_node.children.iter().filter_map(Value::node).collect();
                        (None, name, args, Ty::SelfType, self.clone())
                    }
                    (name, _) => {
                        return self.fallback_to_any(
                            send_node,
                            Some(RubyDiagnostic::new(
                                send_node,
                                Kind::UnexpectedSuper { method: name },
                            )),
                        );
                    }
                }
            }
            _ => {
                let receiver = send_node.child_node(0);
                let name = sym(send_node, 1).to_string();
                let args = send_node
                    .children
                    .iter()
                    .skip(2)
                    .filter_map(Value::node)
                    .collect();
                match receiver {
                    Some(r) => {
                        let pair = self.synthesize(r, None, false);
                        (receiver, name, args, pair.ty(), pair.constr)
                    }
                    None => (None, name, args, Ty::SelfType, self.clone()),
                }
            }
        };

        let recv_type = if unwrap {
            self.unwrap(&recv_type)
        } else {
            recv_type
        };
        let receiver_type = self
            .factory()
            .deep_expand_alias(&recv_type)
            .unwrap_or_else(|| panic!("the receiver type is a recursive alias: {recv_type}"));
        let private = receiver.is_none_or(|r| r.ty == "self");

        let nowhere = matches!(receiver_type, Ty::Bot) && crate::every_overload::in_reading();
        if nowhere || matches!(receiver_type, Ty::Any) {
            crate::every_overload::ran(node, !nowhere, self.type_env().dead);
            let constr = match node.ty {
                "block" | "numblock" | "itblock" => {
                    let block_annotations = self.annotations_of(Some(node), self.nesting());
                    let block_params = block_params.expect("block params");
                    let constr = constr
                        .synthesize_children(node.child_node(0).expect("block call"), &[receiver]);
                    let params = BlockParams::from_node(block_params, &block_annotations);
                    let mut errors = Vec::new();
                    crate::every_overload::block_of(!nowhere, || {
                        constr.type_block_without_hint(
                            node,
                            &block_annotations,
                            Some(&params),
                            block_body,
                            Some(&mut errors),
                        );
                    });
                    for e in errors {
                        constr.add_error(e);
                    }
                    constr
                }
                _ => constr.synthesize_children(node, &[receiver]),
            };
            let answer = if nowhere {
                Some(Ty::Bot)
            } else {
                crate::untyped_answers::of(&method_name, node)
            };
            let mut call =
                MethodCall::untyped(node, self.context.call_context.clone(), &method_name);
            if let Some(ty) = &answer {
                call.return_type = ty.clone();
            }
            let pair = constr.add_call(call, None);
            return match answer {
                Some(ty) => pair.constr.add_typing(node, ty),
                None => pair,
            };
        }

        let receiver_type = match constr.without_nil(&receiver_type, &method_name) {
            Some(rest) => {
                let kind = Kind::NoMethod {
                    ty: receiver_type,
                    method: method_name.clone(),
                };
                crate::every_overload::pass_nil(RubyDiagnostic::new(node, kind).location);
                rest
            }
            None => receiver_type,
        };
        match constr.calculate_interface(&receiver_type, private) {
            Some(interface) => {
                let pair = constr.type_send_interface(
                    node,
                    &interface,
                    receiver,
                    &receiver_type,
                    &method_name,
                    &arguments,
                    block_params,
                    block_body,
                    tapp,
                    hint,
                );
                if crate::every_overload::in_reading() {
                    let untyped =
                        |a: &&Node| crate::json_results::untyped_argument(&pair.constr.typing, a);
                    let known = arguments.iter().map(|a| !untyped(a)).collect();
                    crate::every_overload::met(node, known);
                    // No value of the choice gets to a call that is given a `bot`.
                    let bot = |a: &&Node| matches!(pair.constr.typing.type_of(a), Ok(Ty::Bot));
                    crate::every_overload::ran(
                        node,
                        !arguments.iter().any(bot),
                        self.type_env().dead,
                    );
                }
                pair
            }
            None => {
                let constr = constr.synthesize_children(node, &[receiver]);
                constr.add_call(
                    MethodCall::no_method(
                        node,
                        self.context.call_context.clone(),
                        &method_name,
                        receiver_type.clone(),
                        RubyDiagnostic::new(
                            node,
                            Kind::NoMethod {
                                ty: receiver_type,
                                method: method_name.clone(),
                            },
                        ),
                    ),
                    None,
                )
            }
        }
    }

    /// The call on the classes of the receiver beside nil, where nil alone lacks the method. The
    /// refusal is reported and recorded as it is without `past_nil`.
    #[allow(clippy::too_many_arguments)]
    fn past_nil(
        &self,
        node: &'a Node,
        interface: &crate::types::shape::Shape,
        receiver: Option<&'a Node>,
        receiver_type: &Ty,
        method_name: &str,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
        hint: Option<&Ty>,
    ) -> Option<Pair<'c, 'a>> {
        let Ty::Union(members) = receiver_type else {
            return None;
        };
        if !crate::past_nil::enabled() || !members.contains(&Ty::Nil) {
            return None;
        }
        let rest = self.factory().unwrap_optional(receiver_type)?;
        let private = receiver.is_none_or(|r| r.ty == "self");
        let known = self.calculate_interface(&rest, private)?;
        known.methods.get(method_name, self.hierarchy())?;
        let pair = self.type_send_interface(
            node,
            &known,
            receiver,
            &rest,
            method_name,
            arguments,
            block_params,
            block_body,
            tapp,
            hint,
        );
        let error = RubyDiagnostic::new(
            node,
            Kind::NoMethod {
                ty: interface.ty.clone(),
                method: method_name.to_string(),
            },
        );
        self.add_error(error.clone());
        let mut call = MethodCall::no_method(
            node,
            self.context.call_context.clone(),
            method_name,
            receiver_type.clone(),
            error,
        );
        call.return_type = pair.ty();
        self.typing.add_call(node, call);
        Some(pair)
    }

    /// The call on the members of a union receiver that answer the method, where some do not and
    /// `every_overload` leaves the refusal out as unsure. Without this, the rest of the chain has
    /// no type and a mistake behind it goes unread.
    #[allow(clippy::too_many_arguments)]
    fn past_unsure(
        &self,
        node: &'a Node,
        interface: &crate::types::shape::Shape,
        receiver: Option<&'a Node>,
        receiver_type: &Ty,
        method_name: &str,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
        hint: Option<&Ty>,
    ) -> Option<Pair<'c, 'a>> {
        if !crate::every_overload::in_reading() {
            return None;
        }
        let Ty::Union(members) = receiver_type else {
            return None;
        };
        let private = receiver.is_none_or(|r| r.ty == "self");
        let answering: Vec<Ty> = members
            .iter()
            .filter(|m| {
                self.calculate_interface(m, private)
                    .is_some_and(|i| i.methods.get(method_name, self.hierarchy()).is_some())
            })
            .cloned()
            .collect();
        if answering.is_empty() || answering.len() == members.len() {
            return None;
        }
        let rest = Self::union_type(answering);
        let known = self.calculate_interface(&rest, private)?;
        known.methods.get(method_name, self.hierarchy())?;
        let pair = crate::every_overload::passing_unsure(|| {
            self.type_send_interface(
                node,
                &known,
                receiver,
                &rest,
                method_name,
                arguments,
                block_params,
                block_body,
                tapp,
                hint,
            )
        });
        let error = RubyDiagnostic::new(
            node,
            Kind::NoMethod {
                ty: interface.ty.clone(),
                method: method_name.to_string(),
            },
        );
        self.add_error(error.clone());
        let mut call = MethodCall::no_method(
            node,
            self.context.call_context.clone(),
            method_name,
            receiver_type.clone(),
            error,
        );
        call.return_type = pair.ty();
        self.typing.add_call(node, call);
        Some(pair)
    }

    /// `type_send_interface(node, interface:, receiver:, receiver_type:,
    /// method_name:, arguments:, block_params:, block_body:, tapp:, hint:)`.
    #[allow(clippy::too_many_arguments)]
    fn type_send_interface(
        &self,
        node: &'a Node,
        interface: &crate::types::shape::Shape,
        receiver: Option<&'a Node>,
        receiver_type: &Ty,
        method_name: &str,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
        hint: Option<&Ty>,
    ) -> Pair<'c, 'a> {
        let chosen = interface
            .methods
            .large_join(method_name, JOINED_AT_ONCE, self.hierarchy())
            .and_then(|members| {
                self.first_joined(
                    node,
                    method_name,
                    receiver_type,
                    members,
                    arguments,
                    block_params,
                    block_body,
                    tapp,
                    hint,
                )
            })
            .map(|overload| Entry {
                method_name: method_name.to_string(),
                overloads: Some(Rc::new(vec![overload])),
                private_method: false,
            });
        let Some(method) = chosen.or_else(|| interface.methods.get(method_name, self.hierarchy()))
        else {
            if let Some(pair) = self.past_nil(
                node,
                interface,
                receiver,
                receiver_type,
                method_name,
                arguments,
                block_params,
                block_body,
                tapp,
                hint,
            ) {
                return pair;
            }
            if let Some(pair) = self.past_unsure(
                node,
                interface,
                receiver,
                receiver_type,
                method_name,
                arguments,
                block_params,
                block_body,
                tapp,
                hint,
            ) {
                return pair;
            }
            let mut skips = vec![receiver];
            if node.ty == "block" {
                skips.push(node.child_node(0));
            }
            skips.push(block_params);
            skips.push(block_body);
            let constr = self.synthesize_children(node, &skips);
            if let Some(bp) = block_params {
                let block_annotations = self.annotations_of(Some(node), self.nesting());
                let params = BlockParams::from_node(bp, &block_annotations);
                constr.type_block_without_hint(
                    node,
                    &block_annotations,
                    Some(&params),
                    block_body,
                    None,
                );
            }
            if node.ty == "block" {
                let send_node = node.child_node(0).expect("block call");
                if matches!(send_node.ty, "super" | "zsuper") {
                    // `method_context!.name or raise`.
                    let method = self
                        .method_context_or_raise()
                        .name
                        .as_ref()
                        .map(|n| n.method_name().to_string())
                        .unwrap_or_else(|| Self::raise_runtime_error(""));
                    return self.fallback_to_any(
                        send_node,
                        Some(RubyDiagnostic::new(
                            send_node,
                            Kind::UnexpectedSuper {
                                method: Some(method),
                            },
                        )),
                    );
                }
            }
            let error = RubyDiagnostic::new(
                node,
                Kind::NoMethod {
                    ty: interface.ty.clone(),
                    method: method_name.to_string(),
                },
            );
            self.note_lacking(receiver_type, method_name, error.location);
            return constr.add_call(
                MethodCall::no_method(
                    node,
                    self.context.call_context.clone(),
                    method_name,
                    receiver_type.clone(),
                    error,
                ),
                None,
            );
        };

        let (call, constr) = match self.type_method_call(
            node,
            method_name,
            receiver_type,
            &method,
            arguments,
            block_params,
            block_body,
            tapp,
            hint,
        ) {
            Some((mut call, mut constr)) => {
                if method_name == "[]=" {
                    let no_dot = deconstruct_send_node(node)
                        .is_some_and(|(_, _, _, loc)| loc.get("dot").is_none());
                    if no_dot {
                        let last_arg = arguments.last().expect("[]= takes an argument");
                        if self.typing.has_type(last_arg) {
                            call = call
                                .with_return_type(self.typing.type_of(last_arg).expect("typed"));
                        }
                    }
                } else if setter_name(method_name) {
                    let last_arg = arguments.last().expect("a setter takes an argument");
                    if self.typing.has_type(last_arg) {
                        call = call.with_return_type(self.typing.type_of(last_arg).expect("typed"));
                    }
                }

                if call.is_typed() {
                    let pure = constr.type_env().pure_method_calls.get(node).cloned();
                    match pure {
                        Some((pure_call, ty)) => {
                            // The type of this call stands where a narrowed receiver made it
                            // narrower; `untyped`, a subtype of everything, does not.
                            if let Some(ty) = ty
                                && (matches!(call.return_type, Ty::Any)
                                    || constr.no_subtyping(&call.return_type, &ty).is_some())
                            {
                                call = pure_call.update(node, ty);
                                constr.add_typing(node, call.return_type.clone());
                            }
                        }
                        None => {
                            if self.pure_send(&call, receiver, arguments) {
                                let env = constr.type_env().add_pure_call(
                                    node,
                                    call.clone(),
                                    Some(call.return_type.clone()),
                                );
                                constr = constr.update_type_env(env);
                            } else if let Some(r) = receiver {
                                let env = constr.type_env().invalidate_pure_node(r);
                                constr = constr.update_type_env(env);
                            }
                        }
                    }

                    if let Some(message) = Self::deprecated_send(&call) {
                        // Steep raises for a deprecated method called with
                        // a block; the call's own selector is the nearest
                        // place to report it.
                        let send = if matches!(node.ty, "send" | "csend") {
                            node
                        } else {
                            node.child_node(0).expect("block call")
                        };
                        let selector = send.loc.get("selector");
                        constr.add_error(RubyDiagnostic::at(
                            Some(node),
                            selector,
                            Kind::DeprecatedReference { message },
                        ));
                    }
                }

                let csend = node.ty == "csend"
                    || (matches!(node.ty, "block" | "numblock" | "itblock")
                        && node.child_node(0).is_some_and(|c| c.ty == "csend"));
                if csend {
                    let optional_type = Ty::union(vec![call.return_type.clone(), Ty::Nil]);
                    call = call.with_return_type(optional_type);
                }
                (call, constr)
            }
            None => {
                let mut errors: Vec<RubyDiagnostic> = Vec::new();
                let mut skips = vec![receiver];
                if node.ty == "block" {
                    skips.push(node.child_node(0));
                }
                let constr = self.synthesize_children(node, &skips);
                if let Some(bp) = block_params {
                    let block_annotations = self.annotations_of(Some(node), self.nesting());
                    let params = BlockParams::from_node(bp, &block_annotations);
                    constr.type_block_without_hint(
                        node,
                        &block_annotations,
                        Some(&params),
                        block_body,
                        Some(&mut errors),
                    );
                }
                errors.push(RubyDiagnostic::new(
                    node,
                    Kind::UnresolvedOverloading {
                        receiver_type: interface.ty.clone(),
                        method_name: method_name.to_string(),
                        method_types: method.method_types(),
                    },
                ));
                let mut decls: Vec<MethodDecl> = Vec::new();
                for o in method.overloads.iter().flat_map(|os| os.iter()) {
                    for d in decl_set(o, method_name) {
                        if !decls.iter().any(|x| {
                            x.method_name == d.method_name
                                && std::sync::Arc::ptr_eq(&x.method_def, &d.method_def)
                        }) {
                            decls.push(d);
                        }
                    }
                }
                let call = MethodCall::error(
                    node,
                    self.context.call_context.clone(),
                    method_name,
                    receiver_type.clone(),
                    errors,
                    decls,
                    Ty::Any,
                );
                (call, constr)
            }
        };

        let mut env = None;
        if method_name == "block_given?"
            && call.is_typed()
            && call
                .method_decls()
                .iter()
                .all(|d| d.method_name.to_string() == KERNEL_BLOCK_GIVEN)
            && let Some(block_var) = constr
                .method_context()
                .and_then(|m| m.block_param_name.clone())
            && let Some(var_type) = constr.type_env().var(&block_var)
            && let Some(unwrapped) = constr.factory().unwrap_optional(&var_type)
        {
            let truthy = constr
                .type_env()
                .refine_types(&[(block_var.clone(), unwrapped)], &[]);
            let falsy = constr.type_env().refine_types(&[(block_var, Ty::Nil)], &[]);
            env = Some((truthy, falsy));
        }
        constr.add_call(call, env)
    }

    /// `try_special_method(node, receiver_type:, method_name:,
    /// method_overload:, arguments:, block_params:, block_body:, hint:)`.
    #[allow(clippy::too_many_arguments)]
    fn try_special_method(
        &self,
        node: &'a Node,
        receiver_type: &Ty,
        method_name: &str,
        method_overload: &MethodOverload,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        hint: Option<&Ty>,
    ) -> Option<(MethodCall<'a>, TypeConstruction<'c, 'a>)> {
        let method_type = &method_overload.method_type;
        let decls = decl_set(method_overload, method_name);
        let find = |names: &[&str]| {
            decls
                .iter()
                .find(|d| names.contains(&d.method_name.to_string().as_str()))
                .cloned()
        };
        let with_return = |ty: &Ty| {
            let mut mt = method_type.clone();
            mt.ty.return_type = ty.clone();
            mt
        };

        if let Some(decl) = find(&["::Array#compact", "::Enumerable#compact"]) {
            if arguments.is_empty() && block_params.is_none() {
                let return_type = &method_type.ty.return_type;
                if let Some(Ty::Name { args, .. }) = ARRAY.instance_type_of(return_type) {
                    let elem = args[0].clone();
                    let ty = ARRAY.instance_type(vec![self.unwrap(&elem)]);
                    let constr = self.add_typing(node, ty.clone()).constr;
                    let call = MethodCall::special(
                        node,
                        constr.context.call_context.clone(),
                        decl.method_name.method_name(),
                        receiver_type.clone(),
                        with_return(&ty),
                        decls.clone(),
                        ty,
                    );
                    return Some((call, constr));
                }
            }
        } else if let Some(decl) = find(&["::Hash#compact"]) {
            if arguments.is_empty() && block_params.is_none() {
                let return_type = &method_type.ty.return_type;
                if let Some(Ty::Name { args, .. }) = HASH.instance_type_of(return_type) {
                    let ty = HASH.instance_type(vec![args[0].clone(), self.unwrap(&args[1])]);
                    let constr = self.add_typing(node, ty.clone()).constr;
                    let call = MethodCall::special(
                        node,
                        constr.context.call_context.clone(),
                        decl.method_name.method_name(),
                        receiver_type.clone(),
                        with_return(&ty),
                        decls.clone(),
                        ty,
                    );
                    return Some((call, constr));
                }
            }
        } else if let Some(decl) = find(&["::Kernel#lambda", "::Kernel.lambda"])
            && let Some(bp) = block_params
        {
            let pair = self.type_lambda(node, bp, block_body, hint);
            let ty = pair.ty();
            let call = MethodCall::special(
                node,
                self.context.call_context.clone(),
                decl.method_name.method_name(),
                receiver_type.clone(),
                with_return(&ty),
                decls.clone(),
                ty,
            );
            return Some((call, pair.constr));
        }
        None
    }

    /// `type_method_call(node, method_name:, receiver_type:, method:,
    /// arguments:, block_params:, block_body:, tapp:, hint:)`: the call of
    /// the first overload that types, or of the one overload that fails
    /// for a reason other than arity; `None` when no one overload is left.
    #[allow(clippy::too_many_arguments)]
    pub fn type_method_call(
        &self,
        node: &'a Node,
        method_name: &str,
        receiver_type: &Ty,
        method: &Entry,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
        hint: Option<&Ty>,
    ) -> Option<(MethodCall<'a>, TypeConstruction<'c, 'a>)> {
        let typed = || {
            self.type_method_call_once(
                node,
                method_name,
                receiver_type,
                method,
                arguments,
                block_params,
                block_body,
                tapp,
                hint,
            )
        };
        let found = typed();
        if !crate::every_overload::in_reading()
            || crate::every_overload::passes_nil()
            || found.as_ref().is_some_and(|(call, _)| call.is_typed())
        {
            return found;
        }
        crate::every_overload::passing_nil(typed)
            .filter(|(call, _)| call.is_typed())
            .or(found)
    }

    #[allow(clippy::too_many_arguments)]
    fn type_method_call_once(
        &self,
        node: &'a Node,
        method_name: &str,
        receiver_type: &Ty,
        method: &Entry,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
        hint: Option<&Ty>,
    ) -> Option<(MethodCall<'a>, TypeConstruction<'c, 'a>)> {
        let mut fails: Vec<(MethodCall<'a>, TypeConstruction<'c, 'a>)> = Vec::new();
        let passed = crate::every_overload::forced(node, method, &self.source().text);
        let mut passed_over = false;
        for (index, overload) in method.overloads.iter().flat_map(|os| os.iter()).enumerate() {
            let typed = || {
                self.try_overload(
                    node,
                    method_name,
                    receiver_type,
                    overload,
                    arguments,
                    block_params,
                    block_body,
                    tapp,
                    hint,
                )
            };
            // A choice says nothing of a call with the same text whose arguments have a type there,
            // as `at(x)` behind `x.is_a?(String)`.
            let (call, constr) = if index < passed {
                let given = crate::every_overload::aside(|| {
                    let (call, constr) = typed();
                    let open = call.is_typed() && constr.open(arguments);
                    passed_over |= open;
                    ((call, constr), !open)
                });
                match given {
                    Some(given) => given,
                    None => continue,
                }
            } else {
                typed()
            };
            if call.is_typed() {
                if crate::every_overload::in_reading() {
                    constr.note_choice(node, method, arguments, index);
                }
                constr.save();
                let env = constr.type_env().clone();
                return Some((call, self.update_type_env(env)));
            }
            fails.push((call, constr));
        }
        if passed_over {
            crate::every_overload::exhausted();
        }
        if crate::every_overload::splits()
            && let Some(found) = self.type_by_parts(
                node,
                method_name,
                receiver_type,
                method,
                arguments,
                block_params,
                block_body,
                tapp,
                hint,
            )
        {
            return Some(found);
        }

        let arity = |e: &RubyDiagnostic| {
            matches!(
                e.kind,
                Kind::UnexpectedBlockGiven { .. }
                    | Kind::RequiredBlockMissing { .. }
                    | Kind::UnexpectedPositionalArgument
                    | Kind::InsufficientPositionalArguments
                    | Kind::UnexpectedKeywordArgument
                    | Kind::InsufficientKeywordArguments { .. }
            )
        };
        let non_arity: Vec<usize> = fails
            .iter()
            .enumerate()
            .filter(|(_, (call, _))| match &call.kind {
                crate::type_inference::method_call::CallKind::Error { errors, .. } => {
                    !errors.iter().any(arity)
                }
                _ => true,
            })
            .map(|(i, _)| i)
            .collect();
        if !non_arity.is_empty() {
            let mut kept = Vec::new();
            for (i, f) in fails.into_iter().enumerate() {
                if non_arity.contains(&i) {
                    kept.push(f);
                }
            }
            fails = kept;
        }
        if fails.len() == 1 {
            let (call, constr) = fails.pop().expect("one");
            constr.save();
            let env = constr.type_env().clone();
            Some((call, self.update_type_env(env)))
        } else {
            None
        }
    }

    /// The receiver without its nil, where that alone does not answer a method and
    /// `every_overload` asks what is behind the call.
    fn without_nil(&self, ty: &Ty, method_name: &str) -> Option<Ty> {
        if !crate::every_overload::in_reading() || !crate::every_overload::nil_among(ty) {
            return None;
        }
        let answers = |ty: &Ty| {
            self.calculate_interface(ty, false)
                .is_some_and(|i| i.methods.get(method_name, self.hierarchy()).is_some())
        };
        let rest = self.unwrap(ty);
        (!answers(ty) && answers(&rest)).then_some(rest)
    }

    /// Tells `every_overload` of a refusal of a method that nothing the value may be answers. A
    /// tuple stands for its places too: a block with one parameter may get the first one alone.
    fn note_lacking(&self, ty: &Ty, method_name: &str, place: Option<crate::ruby::ast::Range>) {
        fn answers(c: &TypeConstruction, ty: &Ty, method_name: &str) -> bool {
            match ty {
                Ty::Union(arms) => arms.iter().any(|a| answers(c, a, method_name)),
                Ty::Tuple(places) if places.iter().any(|p| answers(c, p, method_name)) => true,
                Ty::Any => true,
                _ => c
                    .calculate_interface(ty, false)
                    .is_some_and(|i| i.methods.get(method_name, c.hierarchy()).is_some()),
            }
        }
        if crate::every_overload::in_reading() && !answers(self, ty, method_name) {
            crate::every_overload::lacking(place);
        }
    }

    /// A symbol sends the remaining yielded arguments to the first value.
    /// With each_with_index, &:id takes no index but &:mark may have an
    /// overload that takes one. Only rule it out if every arity is too small.
    fn too_many_for_symbol(&self, ty: &Ty, name: &str, expected: &Ty) -> bool {
        let Ty::Proc(proc) = expected else {
            return false;
        };
        let Some(params) = &proc.ty.params else {
            return false;
        };
        let forwarded = params.required().len().saturating_sub(1);
        forwarded > 0
            && self
                .calculate_method(ty, name, false)
                .is_some_and(|method| {
                    let types = method.method_types();
                    !types.is_empty()
                        && types.iter().all(|mt| {
                            mt.ty.params.as_ref().is_some_and(|p| {
                                p.rest().is_none() && p.positional.len() < forwarded
                            })
                        })
                })
    }

    /// Whether an argument is untyped.
    fn open(&self, arguments: &[&'a Node]) -> bool {
        arguments.iter().any(|a| {
            // A splat element exists only while trying a length. Its type
            // comes from the list, not from an entry in the file's typing.
            if a.ty == crate::every_overload::ELEMENT {
                matches!(crate::every_overload::assumed(a), Some(Ty::Any))
            } else {
                crate::json_results::untyped_argument(&self.typing, a)
            }
        })
    }

    /// Tells `every_overload` of a call whose overload an untyped argument chose.
    fn note_choice(&self, node: &'a Node, method: &Entry, arguments: &[&'a Node], index: usize) {
        let several = method.overloads.as_ref().is_some_and(|os| os.len() > 1);
        if several && self.open(arguments) {
            crate::every_overload::took(node, method, &self.source().text, index);
        }
    }

    /// The call where no overload takes the arguments as they are, but some overload takes each
    /// member of an argument of a union type, or a list of some length in place of a splat. Its
    /// type is the union of what those overloads return.
    #[allow(clippy::too_many_arguments)]
    fn type_by_parts(
        &self,
        node: &'a Node,
        method_name: &str,
        receiver_type: &Ty,
        method: &Entry,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
        hint: Option<&Ty>,
    ) -> Option<(MethodCall<'a>, TypeConstruction<'c, 'a>)> {
        use crate::every_overload::{ELEMENT, MOST_PARTS, assumed, assuming, in_reading};
        // Each member hands a block other values, and one typing keeps what the block does with
        // the values of one member alone. Where only the refusals are asked about, those of every
        // member are put together below. A type would need more, so none is given then.
        let several = in_reading()
            || block_params.is_none()
                && block_body.is_none()
                && !arguments.iter().any(|a| holds_block(a));
        // The union members of each value that the call passes, and the elements of a splat.
        let read = self.with_child_typing();
        let mut parts: Vec<(&'a Node, Vec<Ty>)> = Vec::new();
        let mut list: Option<(usize, Ty)> = None;
        // The typing of the list of a splat, which holds what is refused in it.
        let mut listed = self.clone();
        for (i, argument) in arguments.iter().copied().enumerate() {
            let values: Vec<&'a Node> = match argument.ty {
                "kwargs" => argument
                    .children
                    .iter()
                    .filter_map(Value::node)
                    .filter(|p| p.ty == "pair")
                    .filter_map(|p| p.child_node(1))
                    .collect(),
                "splat" if in_reading() && list.is_none() => {
                    let value = argument.child_node(0)?;
                    // A list written there has the length that it shows.
                    if value.ty == "array" {
                        let elements: Vec<&'a Node> =
                            value.children.iter().filter_map(Value::node).collect();
                        if elements.iter().any(|e| e.ty == "splat") {
                            return None;
                        }
                        let mut whole = arguments[..i].to_vec();
                        whole.extend(elements);
                        whole.extend(&arguments[i + 1..]);
                        return self
                            .with_child_typing()
                            .type_method_call(
                                node,
                                method_name,
                                receiver_type,
                                method,
                                &whole,
                                block_params,
                                block_body,
                                tapp,
                                hint,
                            )
                            .filter(|(call, _)| call.is_typed())
                            .map(|(call, typed)| {
                                typed.save();
                                let env = typed.type_env().clone();
                                (call, self.update_type_env(env))
                            });
                    }
                    let pair = self.with_child_typing().synthesize(value, None, false);
                    let ty = self.expand_alias(&pair.ty());
                    listed = pair.constr;
                    list = match &ty {
                        Ty::Any => Some((i, Ty::Any)),
                        _ => ARRAY.instance_type_of(&ty).and_then(|t| match t {
                            Ty::Name { args, .. } => Some((i, args[0].clone())),
                            _ => None,
                        }),
                    };
                    continue;
                }
                "splat"
                | "kwsplat"
                | "block_pass"
                | "forwarded_args"
                | "forwarded_restarg"
                | "forwarded_kwrestarg" => continue,
                _ => vec![argument],
            };
            for value in values {
                if assumed(value).is_some() {
                    continue;
                }
                let members: Vec<Ty> = self
                    .flatten_types(&read.synthesize(value, None, false).ty())
                    .into_iter()
                    .flat_map(|ty| match ty {
                        Ty::Boolean => {
                            vec![Ty::Literal(Lit::Bool(true)), Ty::Literal(Lit::Bool(false))]
                        }
                        ty => vec![ty],
                    })
                    .collect();
                if members.len() > 1 {
                    parts.push((value, members));
                }
            }
        }

        if let Some((at, element)) = list {
            let most = method
                .overloads
                .iter()
                .flat_map(|os| os.iter())
                .filter_map(|o| o.method_type.ty.params.as_ref())
                .map(|p| p.positional.len())
                .max()?;
            for length in 1..=most {
                let made: Vec<&'a Node> = (0..length)
                    .map(|_| self.alloc(Node::new(ELEMENT, vec![], arguments[at].loc.clone())))
                    .collect();
                let mut whole = arguments[..at].to_vec();
                whole.extend(&made);
                whole.extend(&arguments[at + 1..]);
                let types: Vec<(&Node, Ty)> = made.iter().map(|n| (*n, element.clone())).collect();
                let constr = listed.with_child_typing();
                let found = assuming(&types, || {
                    constr.type_method_call(
                        node,
                        method_name,
                        receiver_type,
                        method,
                        &whole,
                        block_params,
                        block_body,
                        tapp,
                        hint,
                    )
                });
                if let Some((call, typed)) = found
                    && call.is_typed()
                {
                    typed.save();
                    listed.save();
                    let env = typed.type_env().clone();
                    return Some((call, self.update_type_env(env)));
                }
            }
            return None;
        }

        let ways = parts.iter().map(|(_, m)| m.len()).product::<usize>();
        if !several || parts.is_empty() || ways > MOST_PARTS {
            return None;
        }
        let mut found: Vec<(MethodCall<'a>, TypeConstruction<'c, 'a>)> = Vec::new();
        for way in 0..ways {
            let mut rest = way;
            let types: Vec<(&Node, Ty)> = parts
                .iter()
                .map(|(n, members)| {
                    let ty = members[rest % members.len()].clone();
                    rest /= members.len();
                    (*n, ty)
                })
                .collect();
            let constr = self.with_child_typing();
            let taken = assuming(&types, || {
                constr.type_method_call(
                    node,
                    method_name,
                    receiver_type,
                    method,
                    arguments,
                    block_params,
                    block_body,
                    tapp,
                    hint,
                )
            })
            .filter(|(call, _)| call.is_typed());
            let Some((call, typed)) = taken else {
                if crate::every_overload::passes_nil()
                    && types.iter().any(|(_, ty)| matches!(ty, Ty::Nil))
                {
                    crate::every_overload::pass_nil(node.loc.expression);
                    continue;
                }
                return None;
            };
            found.push((call, typed));
        }
        let returns: Vec<Ty> = found.iter().map(|(c, _)| c.return_type.clone()).collect();
        // One value of one member comes back. Where only a refusal is asked about, a type that
        // one member alone gives brings no refusal of its own, unless the typing is to say what
        // the code does with that very result.
        let mut results: Vec<Ty> = Vec::new();
        for ty in &returns {
            if !results.contains(ty) {
                results.push(ty.clone());
            }
        }
        let ty = if returns.iter().any(|t| matches!(t, Ty::Any)) {
            Ty::Any
        } else if in_reading() && results.len() > 1 {
            crate::every_overload::member(node, method, &self.source().text, results.len())
                .map_or(Ty::Any, |n| results[n].clone())
        } else {
            Self::union_type(returns)
        };
        let mut decls: Vec<MethodDecl> = Vec::new();
        for (call, _) in &found {
            for d in call.method_decls() {
                if !decls.contains(d) {
                    decls.push(d.clone());
                }
            }
        }
        // The keywords as one value have the types of every member.
        let keywords: Vec<(&'a Node, Ty)> = arguments
            .iter()
            .filter(|a| a.ty == "kwargs")
            .filter_map(|a| {
                let types: Option<Vec<Ty>> = found
                    .iter()
                    .map(|(_, t)| t.typing.type_of(a).ok())
                    .collect();
                Some((*a, Self::union_type(types?)))
            })
            .collect();
        let (mut call, mut typed) = found.swap_remove(0);
        if in_reading() && !found.is_empty() {
            for (_, other) in &found {
                for error in other.typing.errors().iter() {
                    let held = typed.typing.errors().iter().any(|e| {
                        e.location == error.location
                            && e.diagnostic_code() == error.diagnostic_code()
                    });
                    if !held {
                        typed.typing.add_error(error.clone());
                    }
                }
            }
            // A local that the block writes holds what one of the members gave.
            let envs: Vec<_> = std::iter::once(&typed)
                .chain(found.iter().map(|(_, t)| t))
                .map(|t| t.type_env().clone())
                .collect();
            typed = typed.update_type_env(self.type_env().join(&envs));
        }
        for (node, ty) in keywords {
            typed = typed.add_typing(node, ty).constr;
        }
        if let CallKind::Typed { method_decls, .. } | CallKind::Special { method_decls, .. } =
            &mut call.kind
        {
            *method_decls = decls;
        }
        typed.save();
        let env = typed.type_env().clone();
        Some((call.with_return_type(ty), self.update_type_env(env)))
    }

    /// One step of the loop in `type_method_call`: the call typed with one overload, in a
    /// typing of its own that the caller saves or drops.
    #[allow(clippy::too_many_arguments)]
    fn try_overload(
        &self,
        node: &'a Node,
        method_name: &str,
        receiver_type: &Ty,
        overload: &MethodOverload,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
        hint: Option<&Ty>,
    ) -> (MethodCall<'a>, TypeConstruction<'c, 'a>) {
        let constr = self.with_child_typing();
        constr
            .try_special_method(
                node,
                receiver_type,
                method_name,
                overload,
                arguments,
                block_params,
                block_body,
                hint,
            )
            .unwrap_or_else(|| {
                constr.try_method_type(
                    node,
                    receiver_type,
                    method_name,
                    overload,
                    arguments,
                    block_params,
                    block_body,
                    tapp,
                    hint,
                )
            })
    }

    /// Whether neither this method type nor any combination with it can take the arguments, by
    /// their number, their keywords, or the type of one that is the same whatever parameter it
    /// meets. A combination takes only what each of its members takes, so an argument that one
    /// member refuses is refused by all of them.
    ///
    /// A splat, a block pass, and a forwarded argument need the whole call to tell. Where a
    /// method has positional and keyword parameters, a combination may keep the positional ones
    /// alone, and `f(k: 1)` then passes a hash, so its keywords say nothing.
    fn refuses(&self, node: &'a Node, arguments: &[&'a Node], method_type: &MethodType) -> bool {
        let plain = arguments.iter().all(|a| {
            !matches!(
                a.ty,
                "splat"
                    | "block_pass"
                    | "forwarded_args"
                    | "forwarded_restarg"
                    | "forwarded_kwrestarg"
            ) && (a.ty != "kwargs"
                || a.children
                    .iter()
                    .filter_map(Value::node)
                    .all(|p| p.ty == "pair"))
        });
        let Some(params) = &method_type.ty.params else {
            return false;
        };
        let keywords = arguments.iter().any(|a| a.ty == "kwargs");
        if !plain || (keywords && params.has_positional() && params.has_keywords()) {
            return false;
        }
        let Some(args) = SendArgs::of_method(node, arguments.to_vec(), method_type) else {
            return false;
        };
        let mut refused = false;
        let mut settled = true;
        let (_, errors) = args.each(|item| {
            let ArgItem::NodeParamPair { node, param } = item else {
                return;
            };
            let ty = self.type_without_hint(node, settled);
            settled &= ty.is_some();
            let param = param.ty();
            let free = param.free_variables();
            if let Some(ty) = ty
                && !method_type
                    .type_params
                    .iter()
                    .any(|p| free.contains(&FreeVar::Var(p.name.clone())))
            {
                refused |= !self.check_relation0(&ty, param).success();
            }
        });
        refused || !errors.is_empty()
    }

    /// The narrowest type that an argument can get from any parameter: a literal, and a local
    /// where nothing before it in the call could have written it (`settled`).
    fn type_without_hint(&self, node: &Node, settled: bool) -> Option<Ty> {
        match node.ty {
            "int" | "sym" | "str" => node.children.first().and_then(literal_of).map(Ty::Literal),
            "nil" => Some(Ty::Nil),
            "lvar" if settled => match &node.children.first()? {
                Value::Sym(name) => self.type_env().var(name),
                _ => None,
            },
            _ => None,
        }
    }

    /// The overload that `type_method_call` would take from the joined overloads of a union
    /// with many members, found without joining all of them.
    ///
    /// Steep joins the overloads of the members in every combination before it looks at the
    /// call, `k^n` of them for `n` members with `k` overloads, and takes the first that types.
    /// This walks the combinations in the same order and joins each when it is its turn. An
    /// overload whose parameters cannot take the arguments, by their number and their
    /// keywords, is left out first, since no combination with it can take them either.
    ///
    /// `None` where no combination types within `JOINED_AT_ONCE` tries: the diagnostic of
    /// a refused call lists every combination, so the caller joins them all, as Steep does.
    #[allow(clippy::too_many_arguments)]
    fn first_joined(
        &self,
        node: &'a Node,
        method_name: &str,
        receiver_type: &Ty,
        members: Vec<Vec<MethodOverload>>,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
        hint: Option<&Ty>,
    ) -> Option<MethodOverload> {
        let members: Vec<Vec<MethodOverload>> = members
            .into_iter()
            .map(|overloads| {
                overloads
                    .into_iter()
                    .filter(|o| !self.refuses(node, arguments, &o.method_type))
                    .collect()
            })
            .collect();
        let mut tries = 0;
        // Each entry is a joined prefix and the number of members it joins. The next
        // combination in Steep's order is on top.
        let mut stack: Vec<(MethodOverload, usize)> = members
            .first()?
            .iter()
            .rev()
            .map(|o| (o.clone(), 1))
            .collect();
        while let Some((joined, depth)) = stack.pop() {
            tries += 1;
            if tries > JOINED_AT_ONCE {
                return None;
            }
            let Some(next) = members.get(depth) else {
                let (call, _) = self.try_overload(
                    node,
                    method_name,
                    receiver_type,
                    &joined,
                    arguments,
                    block_params,
                    block_body,
                    tapp,
                    hint,
                );
                if call.is_typed() {
                    return Some(joined);
                }
                continue;
            };
            for o in next.iter().rev() {
                let pair = vec![vec![joined.clone()], vec![o.clone()]];
                if let Some(mut one) = self
                    .hierarchy()
                    .builder()
                    .join_lazily(self.hierarchy(), pair)
                {
                    stack.push((one.pop().expect("one combination"), depth + 1));
                }
            }
        }
        None
    }

    /// `type_check_untyped_args(arguments)`.
    pub fn type_check_untyped_args(&self, arguments: &[&'a Node]) -> TypeConstruction<'c, 'a> {
        let mut constr = self.clone();
        for arg in arguments {
            match arg.ty {
                "splat" => {
                    let pair =
                        constr.synthesize(arg.child_node(0).expect("splat value"), None, false);
                    let ty = pair.ty();
                    constr = pair.constr.add_typing(arg, ty).constr;
                }
                "kwargs" => {
                    constr = match constr.type_hash_record(arg, None) {
                        Some(p) => p.constr,
                        None => constr.type_hash(arg, None).constr,
                    };
                }
                _ => constr = constr.synthesize(arg, None, false).constr,
            }
        }
        constr
    }

    /// `type_check_argument(node, type:, constraints:, report_node:,
    /// errors:)`.
    fn type_check_argument(
        &self,
        node: &'a Node,
        ty: &Ty,
        constraints: &mut Constraints,
        report_node: &'a Node,
        errors: &mut Vec<RubyDiagnostic>,
    ) -> Pair<'c, 'a> {
        let before = crate::every_overload::passes_nil().then(|| constraints.clone());
        let pair = self.check_node(node, ty, constraints, |expected, actual, result| {
            let error = RubyDiagnostic::new(
                report_node,
                Kind::ArgumentTypeMismatch {
                    expected: expected.clone(),
                    actual: actual.clone(),
                    result,
                },
            );
            if let Some(before) = &before
                && crate::every_overload::nil_among(actual)
                && self
                    .check_relation(&self.unwrap(actual), expected, &mut before.clone())
                    .success()
            {
                crate::every_overload::pass_nil(error.location);
                return;
            }
            errors.push(error);
        });
        if matches!(pair.ty.ty(), Ty::Any) && ty.free_variables().is_empty() {
            crate::every_overload::wanted(node, ty);
        }
        pair
    }

    /// `type_check_args(method_name, args, constraints, errors)`.
    pub fn type_check_args(
        &self,
        method_name: Option<&str>,
        args: &SendArgs<'a>,
        constraints: &mut Constraints,
        errors: &mut Vec<RubyDiagnostic>,
    ) -> TypeConstruction<'c, 'a> {
        let mut constr = self.clone();
        let (forwarded_args, es) = args.each(|arg| match arg {
            ArgItem::NodeParamPair { node, param } => {
                constr = constr
                    .type_check_argument(node, param.ty(), constraints, node, errors)
                    .constr;
            }
            ArgItem::NodeTypePair { .. } => {
                let ty = arg.node_type().expect("node type");
                let ArgItem::NodeTypePair { node, .. } = arg else {
                    unreachable!()
                };
                let node: &'a Node = node;
                let c = constr.clone();
                constr = c
                    .bypass_splat(node, |n| {
                        c.type_check_argument(n, &ty, constraints, node, errors)
                    })
                    .constr;
            }
            ArgItem::UnexpectedArg { node } => {
                let c = constr.clone();
                constr = c
                    .bypass_splat(node, |n| c.synthesize(n, None, false))
                    .constr;
            }
            ArgItem::PositionalSplat { node, ty } => {
                let value = node.child_node(0).expect("splat value");
                let pair = constr.with_child_typing().try_tuple_type_bang(value, None);
                *ty = Some(pair.ty());
            }
            ArgItem::MissingArg { .. } => {}
            ArgItem::ArgTypePairs { pairs } => {
                for (node, ty) in pairs.iter() {
                    let node: &'a Node = node;
                    let c = constr.clone();
                    constr = c
                        .bypass_splat(node, |n| {
                            c.type_check_argument(n, ty, constraints, n, errors)
                        })
                        .constr;
                }
            }
            ArgItem::UnexpectedKeyword { node, .. } => {
                if node.ty == "pair" {
                    for nn in node.children.iter().filter_map(Value::node) {
                        constr = constr.synthesize(nn, None, false).constr;
                    }
                } else {
                    let c = constr.clone();
                    constr = c
                        .bypass_splat(node, |n| c.synthesize(n, None, false))
                        .constr;
                }
            }
            ArgItem::KeywordSplat { node, ty } => {
                // Steep keeps the construction from before the splat.
                let pair = constr.bypass_splat(node, |sp_node| {
                    if sp_node.ty == "hash"
                        && let Some(p) = constr.type_hash_record(sp_node, None)
                    {
                        return p;
                    }
                    constr.synthesize(sp_node, None, false)
                });
                *ty = Some(pair.ty());
            }
            ArgItem::MissingKeyword { .. } => {}
        });
        errors.extend(es);

        if let Some(forwarded) = forwarded_args {
            let method_name = method_name.expect("`...` is not passed to a block");
            let mc = self.method_context_or_raise();
            match &mc.forward_arg_type {
                // Steep raises when the method has a type but no forward
                // type; the method params always give one.
                None => {}
                Some(ForwardArgType::Untyped) => {}
                Some(ForwardArgType::Typed(params, _)) => {
                    let result = {
                        let mut check = self.shared.check.borrow_mut();
                        check.push_bounds(self.upper_bounds());
                        let r = check.with_context(
                            self.self_type().clone(),
                            Some(self.context.instance_type.clone()),
                            Some(self.context.class_type.clone()),
                            constraints,
                            |c| {
                                c.check_method_params(
                                    "... (argument forwarding)",
                                    &Relation::new(forwarded.params.clone(), params.clone()),
                                )
                            },
                        );
                        check.pop_bounds();
                        r
                    };
                    if result.failure() {
                        errors.push(RubyDiagnostic::new(
                            forwarded.node,
                            Kind::IncompatibleArgumentForwarding {
                                method_name: method_name.to_string(),
                                params_pair: true,
                                block_pair: false,
                                result,
                            },
                        ));
                    }
                }
            }
        }
        constr
    }

    /// `tapp.types?(module_context.nesting, checker, [])`: the type
    /// arguments of a type application, each with its location, or `None`
    /// when one does not parse or does not validate.
    fn tapp_types(&self, comment: &TypeComment) -> Option<Vec<(Ty, crate::ruby::ast::Range)>> {
        self.comment_types(comment, true)?.ok()
    }

    /// `try_method_type(node, receiver_type:, method_name:,
    /// method_overload:, arguments:, block_params:, block_body:, tapp:,
    /// hint:)`.
    #[allow(clippy::too_many_arguments)]
    fn try_method_type(
        &self,
        node: &'a Node,
        receiver_type: &Ty,
        method_name: &str,
        method_overload: &MethodOverload,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        tapp: Option<(&'a TypeComment, &'a Node)>,
        hint: Option<&Ty>,
    ) -> (MethodCall<'a>, TypeConstruction<'c, 'a>) {
        let mut constr = self.clone();
        let mut method_type = method_overload.method_type.clone();
        let decls = decl_set(method_overload, method_name);

        let tapp_types = tapp.and_then(|(c, n)| self.tapp_types(c).map(|ts| (ts, n)));
        let (type_params, type_param_names): (Vec<TypeParam>, Vec<String>) = match tapp_types {
            Some((type_args, tapp_node)) => {
                let type_arity = method_type.type_params.len();
                let names: Vec<String> = method_type
                    .type_params
                    .iter()
                    .map(|p| p.name.clone())
                    .collect();
                if type_args.len() == type_arity {
                    let mut args_ = Vec::new();
                    for (index, (ty, loc)) in type_args.iter().enumerate() {
                        let param = &method_type.type_params[index];
                        match &param.upper_bound {
                            Some(ub) => match self.no_subtyping(ty, ub) {
                                Some(result) => {
                                    args_.push(Ty::Any);
                                    constr.add_error(RubyDiagnostic::at(
                                        None,
                                        Some(*loc),
                                        Kind::TypeArgumentMismatchError {
                                            type_argument: ty.clone(),
                                            type_parameter: param.clone(),
                                            result,
                                        },
                                    ));
                                }
                                None => args_.push(ty.clone()),
                            },
                            None => args_.push(ty.clone()),
                        }
                    }
                    method_type = method_type.instantiate(&Substitution::build(
                        &names,
                        Some(args_),
                        None,
                        None,
                        None,
                    ));
                } else {
                    if type_args.len() > type_arity {
                        for (ty, loc) in type_args.iter().skip(type_arity) {
                            constr.add_error(RubyDiagnostic::at(
                                None,
                                Some(*loc),
                                Kind::UnexpectedTypeArgument {
                                    type_arg: ty.clone(),
                                    method_type: method_type.clone(),
                                },
                            ));
                        }
                    }
                    if type_args.len() < type_arity {
                        constr.add_error(RubyDiagnostic::new(
                            tapp_node,
                            Kind::InsufficientTypeArgument {
                                type_args: type_args.iter().map(|(t, _)| t.clone()).collect(),
                                method_type: method_type.clone(),
                            },
                        ));
                    }
                    method_type = method_type.instantiate(&Substitution::build(
                        &names,
                        Some(vec![Ty::Any; names.len()]),
                        None,
                        None,
                        None,
                    ));
                }
                (Vec::new(), Vec::new())
            }
            None => {
                let (type_params, instantiation) =
                    TypeParam::rename(&method_type.type_params, None, None);
                let names = type_params.iter().map(|p| p.name.clone()).collect();
                method_type = method_type.instantiate(&instantiation);
                (type_params, names)
            }
        };

        constr = constr.with_context(constr.context.with_variable_context(Rc::new(
            TypeVariableContext::new(type_params.clone(), Some(&self.context.variable_context)),
        )));

        let variance = VariableVariance::from_method_type(&method_type);
        let mut constraints = Constraints::new(&type_param_names);
        let mut upper_bounds: Vec<(String, Option<Ty>)> = Vec::new();
        for param in &type_params {
            if let Some(ub) = &param.upper_bound {
                constraints.add(&param.name, None, Some(ub), true);
                upper_bounds.push((param.name.clone(), Some(ub.clone())));
            }
        }

        let _bounds = super::BoundsGuard::push(&self.shared.check, upper_bounds.clone());
        self.try_method_type_body(
            constr,
            node,
            receiver_type,
            method_name,
            method_type,
            decls,
            arguments,
            block_params,
            block_body,
            hint,
            &variance,
            &mut constraints,
            &type_param_names,
            &upper_bounds,
        )
    }

    /// The variables that a block's value gives an untyped part where the arguments, which are
    /// solved first, gave none: `[1].inject(0) { x }` with an untyped `x` gives `x` back, and
    /// hands it to the block. Each with what the value gives.
    fn left_out(
        &self,
        declared: &Ty,
        value: &Ty,
        solved: &Substitution,
        type_param_names: &[String],
    ) -> Vec<(String, Ty)> {
        let mut names = var_names(declared.free_variables());
        names.retain(|v| type_param_names.contains(v));
        let mut given = Constraints::new(&names);
        self.check_relation(value, declared, &mut given);
        names
            .into_iter()
            .filter_map(|var| {
                let ty = given.lower_bound(&var, false);
                let left = solved
                    .get(&var)
                    .is_some_and(|held| crate::exact_joins::leaves_out(held, &ty));
                left.then_some((var, ty))
            })
            .collect()
    }

    /// The part of `try_method_type` inside `push_variable_bounds`.
    #[allow(clippy::too_many_arguments)]
    fn try_method_type_body(
        &self,
        mut constr: TypeConstruction<'c, 'a>,
        node: &'a Node,
        receiver_type: &Ty,
        method_name: &str,
        mut method_type: MethodType,
        decls: Vec<MethodDecl>,
        arguments: &[&'a Node],
        block_params: Option<&'a Node>,
        block_body: Option<&'a Node>,
        hint: Option<&Ty>,
        variance: &VariableVariance,
        constraints: &mut Constraints,
        type_param_names: &[String],
        upper_bounds: &[(String, Option<Ty>)],
    ) -> (MethodCall<'a>, TypeConstruction<'c, 'a>) {
        let mut errors: Vec<RubyDiagnostic> = Vec::new();
        let mut return_type: Option<Ty> = None;

        let args = if method_type.ty.params.is_some() {
            let args =
                SendArgs::of_method(node, arguments.to_vec(), &method_type).expect("typed params");
            constr = constr.type_check_args(Some(method_name), &args, constraints, &mut errors);
            Some(args)
        } else {
            constr = constr.type_check_untyped_args(arguments);
            None
        };

        let solve =
            |constraints: &Constraints, vars: &[String]| self.solve(constraints, variance, vars);
        let all_vars = |mt: &MethodType| var_names(mt.free_variables());

        if let Some(block_params) = block_params {
            let block_annotations = self.annotations_of(Some(node), self.nesting());
            let block_params_ = BlockParams::from_node(block_params, &block_annotations);

            if method_type.block.is_some() {
                // With `exact_joins::FLAG` the block is typed again where its value gives an
                // untyped part to a variable that the arguments solved without one.
                let (declared, held, reported) =
                    (method_type.clone(), constraints.clone(), errors.len());
                let mut opened: Vec<(String, Ty)> = Vec::new();
                let mut passes = 0;
                loop {
                    method_type = declared.clone();
                    *constraints = held.clone();
                    errors.truncate(reported);
                    for (var, ty) in &opened {
                        constraints.add(var, Some(ty), None, false);
                    }
                    let mut hinted = Substitution::empty();
                    // What the hint gives the variables that occur in the return types alone. It
                    // types the body; the value of the block solves them, and the hint after.
                    let mut hint_subst: Option<Substitution> = None;
                    let fvs = var_names(method_type.ty.return_type.free_variables());
                    if let Some(hint) = hint
                        && !fvs.is_empty()
                        && hint
                            .free_variables()
                            .is_subset(&self.self_type().free_variables())
                    {
                        if !fvs.iter().any(|v| param_variable(&method_type, v)) {
                            let mut hint_constraints = Constraints::new(type_param_names);
                            for (name, upper_bound) in upper_bounds {
                                hint_constraints.add(name, None, upper_bound.as_ref(), true);
                            }
                            if self
                                .check_relation(
                                    &method_type.ty.return_type,
                                    hint,
                                    &mut hint_constraints,
                                )
                                .success()
                            {
                                hint_subst = solve(&hint_constraints, &fvs).ok();
                            }
                        } else if self
                            .check_relation(&method_type.ty.return_type, hint, constraints)
                            .success()
                        {
                            let (mt, _, s) = Self::apply_solution(
                                &mut errors,
                                node,
                                method_type.clone(),
                                solve(constraints, &fvs),
                            );
                            method_type = mt;
                            hinted = s;
                        }
                    }

                    let block = method_type.block.clone().expect("block");
                    let pairs = block_params_.zip(block.ty.params.as_ref(), None, self.factory());

                    let block_constr = constr.for_block(
                        block_body,
                        &block_params_,
                        block.ty.params.as_ref(),
                        Some(block.ty.return_type.clone()),
                        None,
                        &block_annotations,
                        Some(
                            hint.cloned()
                                .unwrap_or_else(|| method_type.ty.return_type.clone()),
                        ),
                        block.self_type.clone(),
                    );
                    let mut block_constr = block_constr.with_child_typing();
                    block_constr.set_cursor_body_context(node);

                    for (param, ty) in &pairs {
                        match param {
                            AnyParam::Single(p) => {
                                block_constr = block_constr
                                    .synthesize(p.node, Some(p.ty.as_ref().unwrap_or(ty)), false)
                                    .constr;
                                if let Some(pt) = &p.ty {
                                    let result = self.check_relation(ty, pt, constraints);
                                    if result.failure() {
                                        errors.push(RubyDiagnostic::new(
                                            p.node,
                                            Kind::IncompatibleAssignment {
                                                lhs_type: pt.clone(),
                                                rhs_type: ty.clone(),
                                                result,
                                            },
                                        ));
                                    }
                                }
                            }
                            AnyParam::Multiple(m) => {
                                for p in m.each_param() {
                                    block_constr = block_constr
                                        .synthesize(
                                            p.node,
                                            Some(p.ty.as_ref().unwrap_or(ty)),
                                            false,
                                        )
                                        .constr;
                                    if let Some(pt) = &p.ty {
                                        let result = self.check_relation(ty, pt, constraints);
                                        if result.failure() {
                                            errors.push(RubyDiagnostic::new(
                                                p.node,
                                                Kind::IncompatibleAssignment {
                                                    lhs_type: pt.clone(),
                                                    rhs_type: ty.clone(),
                                                    result,
                                                },
                                            ));
                                        }
                                    }
                                }
                                block_constr = block_constr.add_typing(m.node, ty.clone()).constr;
                            }
                        }
                    }

                    let mut fvs_: Vec<String> = Vec::new();
                    if let Some(p) = &method_type.ty.params {
                        fvs_.extend(var_names(p.free_variables()));
                    }
                    if let Some(p) = &block.ty.params {
                        fvs_.extend(var_names(p.free_variables()));
                    }
                    let mut ret_fvs = method_type.ty.return_type.free_variables();
                    ret_fvs.extend(block.ty.return_type.free_variables());
                    for v in var_names(ret_fvs) {
                        if constraints.unknown(&v) && !constraints.has_constraint(&v) {
                            fvs_.retain(|x| *x != v);
                        }
                    }
                    let mut seen = Vec::new();
                    fvs_.retain(|v| {
                        if seen.contains(v) {
                            false
                        } else {
                            seen.push(v.clone());
                            true
                        }
                    });
                    let (mt, solved, s) = Self::apply_solution(
                        &mut errors,
                        node,
                        method_type.clone(),
                        solve(constraints, &fvs_),
                    );
                    method_type = mt;
                    let block = method_type.block.clone().expect("block");

                    if solved {
                        let block_subst = match &hint_subst {
                            Some(h) => s.merge(h),
                            None => s.clone(),
                        };
                        let env = block_constr.type_env().subst(&block_subst);
                        block_constr = block_constr.update_type_env(env);
                        let ctx = &block_constr.context;
                        let new_context = crate::type_inference::context::Context {
                            self_type: ctx.self_type.subst(&block_subst),
                            type_env: ctx.type_env.subst(&block_subst),
                            block_context: ctx
                                .block_context
                                .as_ref()
                                .map(|b| b.subst(&block_subst)),
                            break_context: ctx
                                .break_context
                                .as_ref()
                                .map(|b| b.subst(&block_subst)),
                            ..(**ctx).clone()
                        };
                        block_constr = block_constr.with_context(new_context);

                        let block_type_hint = match &hint_subst {
                            Some(h) => block.ty.return_type.subst(h),
                            None => block.ty.return_type.clone(),
                        };
                        let mut block_body_type = block_constr.synthesize_block(
                            node,
                            Some(&block_type_hint),
                            block_body,
                            Some(&block.ty.return_type),
                            constraints,
                        );

                        if let Some(bst) = &block.self_type {
                            let subst = Substitution::build(
                                &[],
                                Some(vec![]),
                                Some(self.instance_type_of(bst).unwrap_or(Ty::Top)),
                                Some(self.singleton_type(bst).unwrap_or(Ty::Top)),
                                Some(bst.clone()),
                            );
                            block_body_type = block_body_type.subst(&subst);
                        }

                        if crate::exact_joins::enabled() && passes < 2 {
                            hinted.merge_in(&s, true);
                            let left = self.left_out(
                                &declared.block.as_ref().expect("block").ty.return_type,
                                &block_body_type,
                                &hinted,
                                type_param_names,
                            );
                            if !left.is_empty() {
                                opened = if passes == 0 {
                                    left
                                } else {
                                    left.into_iter().map(|(var, _)| (var, Ty::Any)).collect()
                                };
                                passes += 1;
                                continue;
                            }
                        }

                        let result = self.check_relation(
                            &block_body_type,
                            &block.ty.return_type,
                            constraints,
                        );
                        let mut solution = None;
                        if result.success() {
                            // Solved without the hint first, because the relation to the hint
                            // stays in `constraints`. There is a solution without it where there
                            // is one with it.
                            let mut subst = solve(constraints, type_param_names);
                            if subst.is_ok()
                                && hint_subst.is_some()
                                && let Some(hint) = hint
                                && self
                                    .check_relation(&method_type.ty.return_type, hint, constraints)
                                    .success()
                                && let Ok(with_hint) = solve(constraints, type_param_names)
                            {
                                subst = Ok(with_hint);
                            }
                            let (mt, solved, s) =
                                Self::apply_solution(&mut errors, node, method_type.clone(), subst);
                            solution = Some(s);
                            method_type = if solved {
                                mt
                            } else {
                                Self::eliminate_vars(mt, type_param_names)
                            };
                        } else {
                            errors.push(RubyDiagnostic::new(
                                node,
                                Kind::BlockBodyTypeMismatch {
                                    expected: block.ty.return_type.clone(),
                                    actual: block_body_type,
                                    result,
                                },
                            ));
                            method_type = Self::eliminate_vars(method_type, type_param_names);
                        }
                        // A `break` gives the call its value: the annotated type, or the type of
                        // each value with the variables solved.
                        // When a filter immediately breaks with a list, the
                        // only normal return is the empty list (no yield).
                        // Retrying with unknown input must not let an unknown
                        // element hide a refusal on the list from the break.
                        let normal = if crate::every_overload::in_reading()
                            && block_body.is_some_and(|body| {
                                body.ty == "break"
                                    && body.child_node(0).is_some_and(|value| {
                                        value.ty == "array"
                                            && crate::ruby::node_helper::value_node(value)
                                    })
                            })
                            && !decls.is_empty()
                            && decls.iter().all(|d| {
                                matches!(
                                    d.method_name.to_string().as_str(),
                                    "::Array#select"
                                        | "::Array#filter"
                                        | "::Array#reject"
                                        | "::Array#take_while"
                                        | "::Array#drop_while"
                                )
                            })
                        {
                            ARRAY.instance_type(vec![Ty::Bot])
                        } else {
                            method_type.ty.return_type.clone()
                        };
                        let mut types = vec![normal];
                        match block_annotations.break_type() {
                            Some(break_type) => types.push(break_type),
                            None => {
                                for (_, ty) in block_constr.jump_values(block_body, "break") {
                                    let ty = match &solution {
                                        Some(s) => ty.subst(s),
                                        None => ty,
                                    };
                                    types.push(Self::eliminate_vars_in(ty, type_param_names));
                                }
                            }
                        }
                        return_type = Some(Self::union_type(types));
                        block_constr.save();
                    } else {
                        constr.type_block_without_hint(
                            node,
                            &block_annotations,
                            Some(&block_params_),
                            block_body,
                            Some(&mut errors),
                        );
                        method_type = Self::eliminate_vars(method_type, type_param_names);
                        return_type = Some(method_type.ty.return_type.clone());
                    }
                    break;
                }
            } else if args.is_some() {
                constr.type_block_without_hint(
                    node,
                    &block_annotations,
                    Some(&block_params_),
                    block_body,
                    Some(&mut errors),
                );
                let send = node.child_node(0).expect("block call");
                if matches!(send.ty, "super" | "zsuper") {
                    if self.method_context_or_raise().super_method.is_none() {
                        errors.push(RubyDiagnostic::new(
                            send,
                            Kind::UnexpectedSuper {
                                method: Some(method_name.to_string()),
                            },
                        ));
                    }
                } else {
                    errors.push(RubyDiagnostic::new(
                        node,
                        Kind::UnexpectedBlockGiven {
                            method_type: method_type.clone(),
                        },
                    ));
                }
                method_type = Self::eliminate_vars(method_type, type_param_names);
                return_type = Some(method_type.ty.return_type.clone());
            } else if block_body.is_some() {
                let params = BlockParams::from_node(block_params, &block_annotations);
                self.type_block_without_hint(
                    node,
                    &block_annotations,
                    Some(&params),
                    block_body,
                    None,
                );
            }
        } else if let Some(args) = &args {
            let arg = args.block_pass_arg();
            if let Some(forwarded_args_node) = args.forwarded_args_node() {
                let mc = self.method_context_or_raise();
                if let Some(ForwardArgType::Typed(_, block)) = &mc.forward_arg_type {
                    let method_block_type = method_type
                        .block
                        .as_ref()
                        .map_or(Ty::Nil, |b| b.to_proc_type());
                    let forwarded_block_type = block.as_ref().map_or(Ty::Nil, |b| b.to_proc_type());
                    if let Some(result) =
                        constr.no_subtyping(&forwarded_block_type, &method_block_type)
                    {
                        errors.push(RubyDiagnostic::new(
                            forwarded_args_node,
                            Kind::IncompatibleArgumentForwarding {
                                method_name: method_name.to_string(),
                                params_pair: false,
                                block_pair: true,
                                result,
                            },
                        ));
                    }
                }
            } else if arg.compatible() {
                if let Some(arg_node) = arg.node {
                    let pair = constr.synthesize(arg_node, Some(&arg.proc_type()), false);
                    let node_type = pair.ty();
                    constr = pair.constr;
                    let nil_given = constr.check_relation0(&node_type, &Ty::Nil).success()
                        && !matches!(node_type, Ty::Any);
                    if nil_given {
                        let vars = all_vars(&method_type);
                        let (mt, solved, _) = Self::apply_solution(
                            &mut errors,
                            node,
                            method_type.clone(),
                            solve(constraints, &vars),
                        );
                        method_type = if solved {
                            mt
                        } else {
                            Self::eliminate_vars(mt, type_param_names)
                        };
                        errors.push(RubyDiagnostic::new(
                            node,
                            Kind::RequiredBlockMissing {
                                method_type: method_type.clone(),
                            },
                        ));
                    } else {
                        let expected = arg.node_type();
                        let result = constr.check_relation(&node_type, &expected, constraints);
                        if result.failure() {
                            // `rows.map(&:upcase)` for rows that may hold a nil.
                            let refused = match (&expected, arg_node.child_node(0)) {
                                (Ty::Proc(proc), Some(name)) if name.ty == "sym" => {
                                    let first =
                                        proc.ty.params.as_ref().and_then(|p| p.positional.first());
                                    match (first, name.children.first()) {
                                        (Some(p), Some(Value::Sym(name))) => {
                                            Some((p.ty().clone(), name))
                                        }
                                        _ => None,
                                    }
                                }
                                _ => None,
                            };
                            let too_many = crate::every_overload::in_reading()
                                && refused.as_ref().is_some_and(|(ty, name)| {
                                    constr.too_many_for_symbol(ty, name, &expected)
                                });
                            let error = RubyDiagnostic::new(
                                arg_node,
                                Kind::BlockTypeMismatch {
                                    expected,
                                    actual: node_type,
                                    result,
                                },
                            );
                            if let Some((ty, name)) = &refused {
                                constr.note_lacking(ty, name, error.location);
                                if too_many {
                                    crate::every_overload::lacking(error.location);
                                }
                            } else if crate::every_overload::in_reading() {
                                // A block pass that is not a symbol names no method to
                                // look up. The mismatch stays: the value is not a block
                                // any overload takes.
                                crate::every_overload::lacking(error.location);
                            }
                            if refused
                                .is_some_and(|(ty, name)| constr.without_nil(&ty, name).is_some())
                            {
                                crate::every_overload::pass_nil(error.location);
                            } else {
                                errors.push(error);
                            }
                        }
                        let vars = all_vars(&method_type);
                        let (mt, solved, _) = Self::apply_solution(
                            &mut errors,
                            node,
                            method_type.clone(),
                            solve(constraints, &vars),
                        );
                        method_type = if solved {
                            mt
                        } else {
                            Self::eliminate_vars(mt, type_param_names)
                        };
                    }
                } else {
                    let vars = all_vars(&method_type);
                    let (mt, solved, _) = Self::apply_solution(
                        &mut errors,
                        node,
                        method_type.clone(),
                        solve(constraints, &vars),
                    );
                    method_type = if solved {
                        mt
                    } else {
                        Self::eliminate_vars(mt, type_param_names)
                    };
                }
                return_type = Some(method_type.ty.return_type.clone());
            } else if arg.block_missing() {
                let vars = all_vars(&method_type);
                let (mt, solved, _) = Self::apply_solution(
                    &mut errors,
                    node,
                    method_type.clone(),
                    solve(constraints, &vars),
                );
                method_type = if solved {
                    mt
                } else {
                    Self::eliminate_vars(mt, type_param_names)
                };
                return_type = Some(method_type.ty.return_type.clone());
                errors.push(RubyDiagnostic::new(
                    node,
                    Kind::RequiredBlockMissing {
                        method_type: method_type.clone(),
                    },
                ));
            } else if arg.unexpected_block() {
                let arg_node = arg.node.expect("block pass");
                let vars = all_vars(&method_type);
                let (mt, solved, _) = Self::apply_solution(
                    &mut errors,
                    node,
                    method_type.clone(),
                    solve(constraints, &vars),
                );
                method_type = if solved {
                    mt
                } else {
                    Self::eliminate_vars(mt, type_param_names)
                };
                return_type = Some(method_type.ty.return_type.clone());
                let pair = constr.synthesize(arg_node, None, false);
                let node_type = pair.ty();
                constr = pair.constr;
                if !constr.check_relation0(&node_type, &Ty::Nil).success() {
                    errors.push(RubyDiagnostic::new(
                        node,
                        Kind::UnexpectedBlockGiven {
                            method_type: method_type.clone(),
                        },
                    ));
                }
            }
        }

        let return_type = return_type.unwrap_or_else(|| method_type.ty.return_type.clone());
        let call = if errors.is_empty() {
            MethodCall::typed(
                node,
                self.context.call_context.clone(),
                method_name,
                receiver_type.clone(),
                method_type,
                decls,
                return_type,
            )
        } else {
            MethodCall::error(
                node,
                self.context.call_context.clone(),
                method_name,
                receiver_type.clone(),
                errors,
                decls,
                return_type,
            )
        };
        let constr = constr.with_context(
            constr
                .context
                .with_variable_context(self.context.variable_context.clone()),
        );
        (call, constr)
    }
}

/// `/\w=\Z/`: an attribute writer's name.
fn setter_name(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() >= 2 && b[b.len() - 1] == b'=' && {
        let c = b[b.len() - 2];
        c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
    }
}

/// Whether a block, or a method in the place of one, stands in an argument.
fn holds_block(node: &Node) -> bool {
    matches!(
        node.ty,
        "block" | "numblock" | "itblock" | "block_pass" | "forwarded_args"
    ) || node
        .children
        .iter()
        .filter_map(Value::node)
        .any(holds_block)
}
