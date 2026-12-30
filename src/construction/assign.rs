//! Assignments and constants: `lvasgn`, `ivasgn`, `gvasgn`,
//! `type_masgn_type`, `type_masgn`, `synthesize_constant_decl`, and
//! `synthesize_constant`.
//!
//! The boundary: it writes variables into the type environment and reads
//! constants through it; right-hand sides are typed through `synthesize`.

use super::{Pair, TypeConstruction};
use crate::diagnostic::ruby::{ConstantKind, Kind, RubyDiagnostic};
use crate::every_overload::ELEMENT;
use crate::rbs::ast::TypeName;
use crate::ruby::ast::{Node, Value};
use crate::ruby::node_helper::{each_descendant_node, module_name_from_node};
use crate::type_inference::multiple_assignment;
use crate::type_inference::type_env::SPECIAL_LVAR_NAMES;
use crate::types::builtin::ARRAY;
use crate::types::{Lit, Ty};

fn sym(node: &Node, i: usize) -> &str {
    node.children.get(i).and_then(Value::sym).unwrap_or("")
}

/// A constant read: its type, the construction after it, and its name
/// when it resolved to a declaration.
pub type ConstantRead<'c, 'a> = (Ty, TypeConstruction<'c, 'a>, Option<TypeName>);

impl<'c, 'a> TypeConstruction<'c, 'a> {
    /// `lvasgn(node, type)`.
    pub fn lvasgn(&self, node: &'a Node, ty: Ty) -> Pair<'c, 'a> {
        let name = sym(node, 0);
        if SPECIAL_LVAR_NAMES.contains(&name) {
            return self.add_typing(node, Ty::Any);
        }
        let mut ty = ty;
        let enforced_type = self.type_env().enforced_type(name);
        if let Some(enforced) = &enforced_type
            && let Some(result) = self.no_subtyping(&ty, enforced)
        {
            self.add_error(RubyDiagnostic::new(
                node,
                Kind::IncompatibleAssignment {
                    lhs_type: enforced.clone(),
                    rhs_type: ty.clone(),
                    result,
                },
            ));
            ty = enforced.clone();
        }
        let env = self
            .type_env()
            .assign_local_variable(name, ty.clone(), enforced_type);
        self.update_type_env(env).add_typing(node, ty)
    }

    /// `ivasgn(node, rhs_type)`.
    pub fn ivasgn(&self, node: &'a Node, rhs_type: Ty) -> Pair<'c, 'a> {
        crate::json_results::write(self, node, sym(node, 0), &rhs_type);
        let name = sym(node, 0);
        match self.type_env().var(name) {
            Some(lhs_type) => {
                let result = self.check_relation0(&rhs_type, &lhs_type);
                if result.failure() {
                    self.add_error(RubyDiagnostic::new(
                        node,
                        Kind::IncompatibleAssignment {
                            lhs_type,
                            rhs_type: rhs_type.clone(),
                            result,
                        },
                    ));
                }
            }
            None => self.add_error(RubyDiagnostic::new(
                node,
                Kind::UnknownInstanceVariable {
                    name: name.to_string(),
                },
            )),
        }
        self.wrote_ivar(node, &rhs_type).add_typing(node, rhs_type)
    }

    /// `gvasgn(node, rhs_type)`.
    pub fn gvasgn(&self, node: &'a Node, rhs_type: Ty) -> Pair<'c, 'a> {
        let name = sym(node, 0);
        match self.type_env().var(name) {
            Some(lhs_type) => {
                if let Some(result) = self.no_subtyping(&rhs_type, &lhs_type) {
                    self.add_error(RubyDiagnostic::new(
                        node,
                        Kind::IncompatibleAssignment {
                            lhs_type,
                            rhs_type: rhs_type.clone(),
                            result,
                        },
                    ));
                }
            }
            None => self.add_error(RubyDiagnostic::new(
                node,
                Kind::UnknownGlobalVariable {
                    name: name.to_string(),
                },
            )),
        }
        self.add_typing(node, rhs_type)
    }

    /// `type_masgn_type(mlhs_node, rhs_type, masgn:, optional:)`: `None`
    /// when a level of the left side cannot take its right side.
    pub fn type_masgn_type(
        &self,
        mlhs_node: &'a Node,
        rhs_type: Option<&Ty>,
        optional: bool,
    ) -> Option<TypeConstruction<'c, 'a>> {
        let mut constr = self.clone();
        let rhs = rhs_type.cloned().unwrap_or(Ty::Any);
        let assignments = multiple_assignment::expand(mlhs_node, &rhs, optional)?;
        for (node, ty) in assignments.each() {
            let node: &'a Node = node;
            let ty = if assignments.optional {
                Ty::optional(ty.clone())
            } else {
                ty.clone()
            };
            let asgn_node = if node.ty == "splat" {
                match node.child_node(0) {
                    Some(n) => n,
                    None => continue,
                }
            } else {
                node
            };
            match asgn_node.ty {
                "lvasgn" => constr = constr.lvasgn(asgn_node, ty.clone()).constr,
                "ivasgn" => constr = constr.ivasgn(asgn_node, ty.clone()).constr,
                "gvasgn" => constr = constr.gvasgn(asgn_node, ty.clone()).constr,
                "mlhs" => constr = constr.type_masgn_type(asgn_node, Some(&ty), optional)?,
                "send" if crate::every_overload::in_reading() => {
                    // Steep does not ask whether the writer is there. A reading that makes a
                    // refusal go has to: `one.nmae, other = 1, 2` is right for no value.
                    let value: &'a Node =
                        self.alloc(Node::new(ELEMENT, vec![], asgn_node.loc.clone()));
                    let mut children = asgn_node.children.clone();
                    children.push(Value::Node(value.clone().into()));
                    let call: &'a Node =
                        self.alloc(Node::new("send", children, asgn_node.loc.clone()));
                    constr = constr.synthesize(call, None, false).constr;
                    constr = constr.add_typing(asgn_node, Ty::Any).constr;
                }
                _ => {
                    constr = constr
                        .synthesize_children(asgn_node, &[])
                        .add_typing(asgn_node, Ty::Any)
                        .constr
                }
            }
            if node.ty == "splat" {
                constr = constr.add_typing(node, ty).constr;
            }
        }
        Some(constr)
    }

    /// `type_masgn(node)`.
    pub fn type_masgn(&self, node: &'a Node) -> Pair<'c, 'a> {
        let lhs = node.child_node(0).expect("masgn lhs");
        let rhs = node.child_node(1).expect("masgn rhs");
        let hint = multiple_assignment::hint_for_mlhs(lhs, self.type_env());
        let pair = self.try_tuple_type_bang(rhs, hint.as_ref());
        let rhs_type = pair.ty();
        let lhs_constr = pair.constr;
        let rhs_type = self.deep_expand_alias(&rhs_type).unwrap_or(rhs_type);

        let (falsys, truthys): (Vec<Ty>, Vec<Ty>) = self
            .flatten_types(&rhs_type)
            .into_iter()
            .partition(|t| matches!(t, Ty::Nil | Ty::Literal(Lit::Bool(false))));
        let mut truthy_rhs_type = self.union_type_unify(truthys);
        if let Ty::Union(types) = &truthy_rhs_type
            && let Some(tup) = self.union_of_tuple_to_tuple_of_union(types)
        {
            truthy_rhs_type = tup;
        }
        let optional = !falsys.is_empty();

        let mut ary_type = None;
        let constr = if matches!(truthy_rhs_type, Ty::Tuple(_) | Ty::Any)
            || ARRAY.instance_type_of(&truthy_rhs_type).is_some()
        {
            lhs_constr.type_masgn_type(lhs, Some(&truthy_rhs_type), optional)
        } else {
            let t = self
                .try_convert(&truthy_rhs_type, "to_ary")
                .or_else(|| self.try_convert(&truthy_rhs_type, "to_a"))
                .unwrap_or_else(|| Ty::Tuple(vec![truthy_rhs_type.clone()].into()));
            ary_type = Some(t.clone());
            lhs_constr.type_masgn_type(lhs, Some(&t), optional)
        };

        let constr = match constr {
            Some(c) => c,
            None => {
                self.add_error(RubyDiagnostic::new(
                    rhs,
                    Kind::MultipleAssignmentConversionError {
                        original_type: rhs_type.clone(),
                        returned_type: ary_type.unwrap_or(Ty::Bot),
                    },
                ));
                let mut constr = lhs_constr;
                for n in each_descendant_node(lhs) {
                    constr = match n.ty {
                        "lvasgn" => constr.lvasgn(n, Ty::Any).constr,
                        "ivasgn" => constr.ivasgn(n, Ty::Any).constr,
                        "gvasgn" => constr.gvasgn(n, Ty::Any).constr,
                        _ => constr.add_typing(n, Ty::Any).constr,
                    };
                }
                constr
            }
        };
        constr.add_typing(node, truthy_rhs_type)
    }

    fn unknown_constant(&self, node: &'a Node, name: &str) -> RubyDiagnostic {
        RubyDiagnostic::new(
            node,
            Kind::UnknownConstant {
                name: crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
                    absolute: false,
                    path: Vec::new(),
                    name: name.to_string(),
                }),
                kind: ConstantKind::Constant,
            },
        )
    }

    /// The annotated type of a constant, which wins over its declaration.
    fn annotated_constant_read(
        &self,
        node: Option<&'a Node>,
        parent_node: Option<&'a Node>,
        name: &str,
    ) -> Option<ConstantRead<'c, 'a>> {
        let const_name = module_name_from_node(parent_node, name)?;
        let ty = self.type_env().annotated_constant(&const_name)?;
        Some(match node {
            Some(node) => {
                let constr = self.synthesize_children(node, &[]);
                let pair = constr.add_typing(node, ty);
                (pair.ty(), pair.constr, None)
            }
            None => (ty, self.clone(), None),
        })
    }

    /// `synthesize_constant_decl(node, parent_node, constant_name) { }`: a
    /// constant being declared, which a module's own scope may hold.
    pub fn synthesize_constant_decl(
        &self,
        node: Option<&'a Node>,
        parent_node: Option<&'a Node>,
        constant_name: &str,
        on_unknown: Option<&dyn Fn()>,
    ) -> ConstantRead<'c, 'a> {
        if let Some(read) = self.annotated_constant_read(node, parent_node, constant_name) {
            return read;
        }
        if parent_node.is_some() {
            return self.synthesize_constant(node, parent_node, constant_name, on_unknown);
        }
        match self.nesting() {
            Some(nesting) => {
                if let Some(parent_nesting) = &nesting.inner
                    && let Some(table) = self
                        .type_env()
                        .constant_env
                        .resolver
                        .table_children(parent_nesting)
                    && let Some(constant) = table.get(constant_name)
                {
                    return (
                        self.factory().ty(&constant.ty),
                        self.clone(),
                        Some(constant.name.clone()),
                    );
                }
                match on_unknown {
                    Some(f) => f(),
                    None => {
                        if let Some(node) = node {
                            self.add_error(self.unknown_constant(node, constant_name));
                        }
                    }
                }
                let constr = match node {
                    Some(node) => self.add_typing(node, Ty::Any).constr,
                    None => self.clone(),
                };
                (Ty::Any, constr, None)
            }
            None => self.synthesize_constant(node, None, constant_name, on_unknown),
        }
    }

    /// `synthesize_constant(node, parent_node, constant_name) { }`.
    /// A resolver error, where Steep would raise, reads as no constant.
    pub fn synthesize_constant(
        &self,
        node: Option<&'a Node>,
        parent_node: Option<&'a Node>,
        constant_name: &str,
        on_unknown: Option<&dyn Fn()>,
    ) -> ConstantRead<'c, 'a> {
        if let Some(read) = self.annotated_constant_read(node, parent_node, constant_name) {
            return read;
        }
        let mut constr = self.clone();
        match parent_node {
            None => {
                if let Ok(Some((ty, name, _))) = self.type_env().constant(constant_name, false) {
                    if let Some(node) = node {
                        constr = self.add_typing(node, ty.clone()).constr;
                    }
                    return (ty, constr, Some(name));
                }
            }
            Some(parent) if parent.ty == "cbase" => {
                constr = self.add_typing(parent, Ty::Nil).constr;
                if let Ok(Some((ty, name, _))) = constr.type_env().constant(constant_name, true) {
                    if let Some(node) = node {
                        constr = constr.add_typing(node, ty.clone()).constr;
                    }
                    return (ty, constr, Some(name));
                }
            }
            Some(parent) => {
                let pair = self.synthesize(parent, None, false);
                constr = pair.constr.clone();
                let parent_type = self.expand_self(pair.ty());
                let parent_type = self.deep_expand_alias(&parent_type).unwrap_or(parent_type);
                match &parent_type {
                    Ty::Name {
                        kind: crate::types::NameKind::Singleton,
                        name: parent_name,
                        ..
                    } => {
                        if let Ok(Some((ty, name, _))) =
                            constr.type_env().constant_child(parent_name, constant_name)
                        {
                            if let Some(node) = node {
                                constr = self.add_typing(node, ty.clone()).constr;
                            }
                            return (ty, constr, Some(name));
                        }
                    }
                    Ty::Any => {
                        if let Some(node) = node {
                            constr = self.add_typing(node, parent_type.clone()).constr;
                        }
                        return (parent_type, constr, None);
                    }
                    _ => {}
                }
            }
        }

        match on_unknown {
            Some(f) => f(),
            None => {
                if let Some(node) = node {
                    constr.add_error(self.unknown_constant(node, constant_name));
                }
            }
        }
        if let Some(node) = node {
            constr = self.add_typing(node, Ty::Any).constr;
        }
        (Ty::Any, constr, None)
    }
}
