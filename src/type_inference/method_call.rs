//! Steep's `TypeInference::MethodCall` (`method_call.rb`): the record of
//! how one method call was typed, which `Typing` keeps by node and which
//! `TypeEnv` keeps for pure calls.
//!
//! The boundary: records only. Typing the call is TypeConstruction's
//! business.

use std::fmt;
use std::sync::Arc;

use crate::diagnostic::ruby::RubyDiagnostic;
use crate::method_name::MethodName;
use crate::rbs::ast::{Member, TypeName};
use crate::rbs::definition::TypeDef;
use crate::rbs::types::method_type_to_s;
use crate::ruby::ast::Node;
use crate::types::{MethodType, Ty};

/// `MethodDecl`: a method's name and the one overload of it that a call
/// used.
#[derive(Clone, Debug)]
pub struct MethodDecl {
    pub method_name: MethodName,
    pub method_def: Arc<TypeDef>,
}

impl MethodDecl {
    /// `method_type`: the overload's RBS method type.
    pub fn method_type(&self) -> &crate::rbs::ast::MethodType {
        &self.method_def.ty
    }
}

impl PartialEq for MethodDecl {
    /// `RBS::Definition::Method::TypeDef#==` compares the type, the member,
    /// `defined_in` and `implemented_in`. RBS types compare without their
    /// locations, which the derived equality of scarp's RBS types reads, so
    /// the type is compared by its text.
    fn eq(&self, other: &MethodDecl) -> bool {
        self.method_name == other.method_name
            && self.method_def.member.same(&other.method_def.member)
            && self.method_def.defined_in == other.method_def.defined_in
            && self.method_def.implemented_in == other.method_def.implemented_in
            && method_type_to_s(&self.method_def.ty) == method_type_to_s(&other.method_def.ty)
    }
}

/// Where a call is made: `MethodContext`, `ModuleContext`,
/// `TopLevelContext`, or `UnknownContext`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CallContext {
    Method(MethodName),
    Module(TypeName),
    TopLevel,
    Unknown,
}

impl fmt::Display for CallContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallContext::Method(m) => write!(f, "@{m}"),
            CallContext::Module(t) => write!(f, "@{}@", t.to_s()),
            CallContext::TopLevel => f.write_str("@<main>"),
            CallContext::Unknown => f.write_str("@<unknown>"),
        }
    }
}

/// The kind of a call record and what that kind adds to `Base`.
#[derive(Clone, Debug)]
pub enum CallKind {
    /// `Typed`.
    Typed {
        actual_method_type: MethodType,
        method_decls: Vec<MethodDecl>,
    },
    /// `Special`, a `Typed` TypeConstruction typed by its own rule.
    Special {
        actual_method_type: MethodType,
        method_decls: Vec<MethodDecl>,
    },
    /// `Untyped`: the receiver is `untyped`.
    Untyped,
    /// `NoMethodError`.
    NoMethod { error: Box<RubyDiagnostic> },
    /// `Error`.
    Error {
        errors: Vec<RubyDiagnostic>,
        method_decls: Vec<MethodDecl>,
    },
}

/// `MethodCall::Base` and its subclasses.
#[derive(Clone, Debug)]
pub struct MethodCall<'a> {
    pub node: &'a Node,
    pub context: CallContext,
    pub method_name: String,
    pub receiver_type: Ty,
    pub return_type: Ty,
    pub kind: CallKind,
}

impl<'a> MethodCall<'a> {
    pub fn typed(
        node: &'a Node,
        context: CallContext,
        method_name: &str,
        receiver_type: Ty,
        actual_method_type: MethodType,
        method_decls: Vec<MethodDecl>,
        return_type: Ty,
    ) -> MethodCall<'a> {
        MethodCall {
            node,
            context,
            method_name: method_name.to_string(),
            receiver_type,
            return_type,
            kind: CallKind::Typed {
                actual_method_type,
                method_decls,
            },
        }
    }

    pub fn special(
        node: &'a Node,
        context: CallContext,
        method_name: &str,
        receiver_type: Ty,
        actual_method_type: MethodType,
        method_decls: Vec<MethodDecl>,
        return_type: Ty,
    ) -> MethodCall<'a> {
        MethodCall {
            node,
            context,
            method_name: method_name.to_string(),
            receiver_type,
            return_type,
            kind: CallKind::Special {
                actual_method_type,
                method_decls,
            },
        }
    }

    /// `Untyped.new`: receiver and return are `untyped`.
    pub fn untyped(node: &'a Node, context: CallContext, method_name: &str) -> MethodCall<'a> {
        MethodCall {
            node,
            context,
            method_name: method_name.to_string(),
            receiver_type: Ty::Any,
            return_type: Ty::Any,
            kind: CallKind::Untyped,
        }
    }

    /// `NoMethodError.new`: the return is `untyped`.
    pub fn no_method(
        node: &'a Node,
        context: CallContext,
        method_name: &str,
        receiver_type: Ty,
        error: RubyDiagnostic,
    ) -> MethodCall<'a> {
        MethodCall {
            node,
            context,
            method_name: method_name.to_string(),
            receiver_type,
            return_type: Ty::Any,
            kind: CallKind::NoMethod {
                error: Box::new(error),
            },
        }
    }

    /// `Error.new`.
    pub fn error(
        node: &'a Node,
        context: CallContext,
        method_name: &str,
        receiver_type: Ty,
        errors: Vec<RubyDiagnostic>,
        method_decls: Vec<MethodDecl>,
        return_type: Ty,
    ) -> MethodCall<'a> {
        MethodCall {
            node,
            context,
            method_name: method_name.to_string(),
            receiver_type,
            return_type,
            kind: CallKind::Error {
                errors,
                method_decls,
            },
        }
    }

    /// `is_a?(Typed)`: true for `Special` too, its subclass.
    pub fn is_typed(&self) -> bool {
        matches!(self.kind, CallKind::Typed { .. } | CallKind::Special { .. })
    }

    pub fn is_special(&self) -> bool {
        matches!(self.kind, CallKind::Special { .. })
    }

    pub fn method_decls(&self) -> &[MethodDecl] {
        match &self.kind {
            CallKind::Typed { method_decls, .. }
            | CallKind::Special { method_decls, .. }
            | CallKind::Error { method_decls, .. } => method_decls,
            _ => &[],
        }
    }

    pub fn actual_method_type(&self) -> Option<&MethodType> {
        match &self.kind {
            CallKind::Typed {
                actual_method_type, ..
            }
            | CallKind::Special {
                actual_method_type, ..
            } => Some(actual_method_type),
            _ => None,
        }
    }

    /// `Base#with_return_type`.
    pub fn with_return_type(&self, ty: Ty) -> MethodCall<'a> {
        MethodCall {
            return_type: ty,
            node: self.node,
            context: self.context.clone(),
            method_name: self.method_name.clone(),
            receiver_type: self.receiver_type.clone(),
            kind: self.kind.clone(),
        }
    }

    /// `Typed#update`.
    pub fn update(&self, node: &'a Node, return_type: Ty) -> MethodCall<'a> {
        MethodCall {
            node,
            return_type,
            context: self.context.clone(),
            method_name: self.method_name.clone(),
            receiver_type: self.receiver_type.clone(),
            kind: self.kind.clone(),
        }
    }

    /// `Typed#pure?`: every overload used is an attribute reader, or
    /// carries `%a{pure}`.
    pub fn is_pure(&self) -> bool {
        self.method_decls()
            .iter()
            .all(|d| match d.method_def.member.member() {
                Member::Attribute { .. } => !d.method_name.method_name().ends_with('='),
                _ => d.method_def.annotations().any(|a| a.string == "pure"),
            })
    }
}

impl PartialEq for MethodCall<'_> {
    /// `Base#==` compares the node with `Parser::AST::Node#==`, which
    /// ignores location; `Typed#==` adds the method type and declarations.
    fn eq(&self, other: &MethodCall<'_>) -> bool {
        let base = super::node_key::same(self.node, other.node)
            && self.context == other.context
            && self.method_name == other.method_name
            && self.return_type == other.return_type
            && self.receiver_type == other.receiver_type;
        if !base {
            return false;
        }
        match (self.is_typed(), other.is_typed()) {
            (true, true) => {
                self.actual_method_type() == other.actual_method_type()
                    && self.method_decls() == other.method_decls()
            }
            (false, false) => true,
            // `Typed#==` with a non-Typed argument is false; `Base#==` with a
            // Typed argument is true.
            (true, false) => false,
            (false, true) => true,
        }
    }
}
