//! `Steep::Diagnostic::Ruby`: every diagnostic the type checker reports on Ruby code, its
//! message (`header_line`, `detail_lines`, `full_message`), its code, and the range Steep reports
//! it on, which for many is a named range of the node's location map (a call's selector, a
//! definition's name) rather than the whole expression.
//!
//! The boundary: values and text. Which diagnostic a program gets is the type checker's; the
//! severity a target gives it is `RubyConfig`'s.

use super::result_printer::{detail_lines, detail_lines2};
use crate::rbs::ast::TypeName;
use crate::ruby::ast::{MapKind, Node, Range};
use crate::types::subtyping::relation::Relation;
use crate::types::subtyping::result::Res;
use crate::types::{Lit, MethodType, Ty, TypeParam};

/// `MethodDefinitionMissing#kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodKind {
    Module,
    Instance,
}

/// `UnknownConstant#kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstantKind {
    Constant,
    Class,
    Module,
}

/// One diagnostic class of `Diagnostic::Ruby` and what its message reads. A field the message
/// does not read is not kept.
#[derive(Clone, Debug)]
pub enum Kind {
    IncompatibleAssignment {
        lhs_type: Ty,
        rhs_type: Ty,
        result: Res,
    },
    UnexpectedPositionalArgument,
    InsufficientPositionalArguments,
    UnexpectedKeywordArgument,
    InsufficientKeywordArguments {
        missing_keywords: Vec<String>,
    },
    UnresolvedOverloading {
        receiver_type: Ty,
        method_name: String,
        method_types: Vec<MethodType>,
    },
    ArgumentTypeMismatch {
        expected: Ty,
        actual: Ty,
        result: Res,
    },
    NoMethod {
        ty: Ty,
        method: String,
    },
    ReturnTypeMismatch {
        expected: Ty,
        actual: Ty,
        result: Res,
    },
    SetterReturnTypeMismatch {
        method_name: String,
        expected: Ty,
        actual: Ty,
        result: Res,
    },
    UnexpectedBlockGiven {
        method_type: MethodType,
    },
    RequiredBlockMissing {
        method_type: MethodType,
    },
    BlockTypeMismatch {
        expected: Ty,
        actual: Ty,
        result: Res,
    },
    BlockBodyTypeMismatch {
        expected: Ty,
        actual: Ty,
        result: Res,
    },
    BreakTypeMismatch {
        expected: Ty,
        actual: Ty,
        result: Res,
    },
    ImplicitBreakValueMismatch {
        jump_type: Ty,
        result: Res,
    },
    UnexpectedJump,
    UnexpectedJumpValue,
    ClassModuleMismatch {
        name: TypeName,
    },
    MethodArityMismatch {
        method_type: MethodType,
    },
    MethodParameterMismatch {
        method_type: MethodType,
    },
    DifferentMethodParameterKind {
        method_type: MethodType,
    },
    MethodReturnTypeAnnotationMismatch {
        method_type: Ty,
        annotation_type: Ty,
        result: Res,
    },
    MethodBodyTypeMismatch {
        expected: Ty,
        actual: Ty,
        result: Res,
    },
    SetterBodyTypeMismatch {
        expected: Ty,
        actual: Ty,
        result: Res,
        method_name: String,
    },
    UnexpectedYield,
    /// `None` when `super` is outside a method.
    UnexpectedSuper {
        method: Option<String>,
    },
    MethodDefinitionMissing {
        module_name: TypeName,
        kind: MethodKind,
        missing_method: String,
    },
    UnexpectedDynamicMethod {
        module_name: TypeName,
        method_name: String,
    },
    UnknownConstant {
        name: TypeName,
        kind: ConstantKind,
    },
    UnknownInstanceVariable {
        name: String,
    },
    UnknownGlobalVariable {
        name: String,
    },
    FallbackAny,
    UnsatisfiableConstraint {
        method_type: MethodType,
        var: String,
        sub_type: Ty,
        super_type: Ty,
        result: Res,
    },
    IncompatibleAnnotation {
        var_name: String,
        result: Res,
        relation: Relation<Ty>,
    },
    UnreachableBranch,
    UnreachableValueBranch {
        ty: Ty,
    },
    ProcTypeExpected {
        ty: Ty,
    },
    MultipleAssignmentConversionError {
        original_type: Ty,
        returned_type: Ty,
    },
    UnsupportedSyntax {
        message: Option<String>,
    },
    /// `UnexpectedError`: Ruby's exception message and class name, and its backtrace lines.
    UnexpectedError {
        message: String,
        class: String,
        backtrace: Option<Vec<String>>,
    },
    SyntaxError {
        message: String,
    },
    AnnotationSyntaxError {
        message: String,
    },
    FalseAssertion {
        assertion_type: Ty,
        node_type: Ty,
    },
    UnexpectedTypeArgument {
        type_arg: Ty,
        method_type: MethodType,
    },
    InsufficientTypeArgument {
        type_args: Vec<Ty>,
        method_type: MethodType,
    },
    TypeArgumentMismatchError {
        type_argument: Ty,
        type_parameter: TypeParam,
        result: Res,
    },
    /// Exactly one of `params_pair` and `block_pair` holds.
    IncompatibleArgumentForwarding {
        method_name: String,
        params_pair: bool,
        block_pair: bool,
        result: Res,
    },
    ProcHintIgnored {
        hint_type: Ty,
    },
    /// `RBSError`: the RBS diagnostic's own header line.
    RbsError {
        header_line: String,
    },
    /// `LibraryRBSError`: the RBS diagnostic's header, its `(path:line:column)` when it has a
    /// location, and its detail lines.
    LibraryRbsError {
        header_line: String,
        position: Option<String>,
        detail: Option<String>,
    },
    InvalidIgnoreComment,
    RedundantIgnoreComment,
    UnannotatedEmptyCollection,
    UnknownRecordKey {
        key: Lit,
    },
    UndeclaredMethodDefinition {
        method_name: String,
        type_name: TypeName,
    },
    MethodDefinitionInUndeclaredModule {
        method_name: String,
    },
    DeprecatedReference {
        message: Option<String>,
    },
}

#[derive(Clone, Debug)]
pub struct RubyDiagnostic {
    pub kind: Kind,
    /// The node's type, which some messages read.
    pub node_type: Option<&'static str>,
    /// The reported range; `None` where Steep's is `nil`.
    pub location: Option<Range>,
    /// The address of the node the diagnostic is on, as `Source` keys annotations: what
    /// `--format=json` looks the node up by, while the tree is alive, to read its call.
    pub node_id: Option<usize>,
    /// What `--format=json` reports of the diagnostic beyond its message: the call the node
    /// makes and the context at its start (`json_output::attach_facts`).
    pub facts: Option<Box<crate::json_output::DiagnosticFacts>>,
}

fn send_of(node: &Node) -> Option<&Node> {
    match node.ty {
        "send" | "csend" => Some(node),
        "block" | "numblock" | "itblock" => node.child_node(0),
        _ => None,
    }
}

/// The selector of the call through the end of the call: where a call lacks arguments.
fn selector_to_end(node: &Node) -> Option<Range> {
    match send_of(node) {
        Some(send) => match (send.loc.get("selector"), send.expression()) {
            (Some(sel), Some(e)) => Some(Range::new(sel.start, e.end)),
            _ => node.expression(),
        },
        None => node.expression(),
    }
}

fn begin_join_end(node: &Node) -> Option<Range> {
    match (node.loc.get("begin"), node.loc.get("end")) {
        (Some(b), Some(e)) => Some(b.join(e)),
        _ => node.expression(),
    }
}

/// Map classes that answer `operator`, which `NoMethod` asks a call's map.
fn has_operator(kind: MapKind) -> bool {
    matches!(
        kind,
        MapKind::Constant
            | MapKind::Definition
            | MapKind::Index
            | MapKind::MethodDefinition
            | MapKind::Operator
            | MapKind::Send
            | MapKind::Variable
    )
}

impl Kind {
    /// The location Steep's constructor computes from the node.
    ///
    /// # Panics
    /// Where Steep's constructor raises: an `UnexpectedKeywordArgument` on a node that is not a
    /// pair or a splat, a `ClassModuleMismatch` on one that is not a class or module.
    pub fn location(&self, node: &Node) -> Option<Range> {
        use Kind::*;
        match self {
            InsufficientPositionalArguments | InsufficientKeywordArguments { .. } => {
                selector_to_end(node)
            }
            UnexpectedKeywordArgument => match node.ty {
                "pair" => node.child_node(0).and_then(Node::expression),
                "kwsplat" => node.expression(),
                t => panic!("UnexpectedKeywordArgument on {t}"),
            },
            NoMethod { .. } => {
                let loc = match node.ty {
                    "send" => {
                        let op = if has_operator(node.loc.kind) {
                            node.loc.get("operator")
                        } else {
                            None
                        };
                        op.or_else(|| {
                            if node.loc.kind == MapKind::Send {
                                node.loc.get("selector")
                            } else {
                                None
                            }
                        })
                    }
                    "block" | "numblock" | "itblock" => {
                        node.child_node(0).and_then(|s| s.loc.get("selector"))
                    }
                    _ => None,
                };
                loc.or_else(|| node.expression())
            }
            UnexpectedBlockGiven { .. } | BlockBodyTypeMismatch { .. } => begin_join_end(node),
            RequiredBlockMissing { .. } => {
                if matches!(node.ty, "super" | "zsuper") {
                    node.loc.get("keyword")
                } else {
                    node.loc.get("selector")
                }
            }
            ClassModuleMismatch { .. } => match node.ty {
                "module" | "class" => node.loc.get("name"),
                t => panic!("Unexpected node: {t}"),
            },
            MethodArityMismatch { .. } => {
                let args = match node.ty {
                    "def" => node.child_node(1),
                    "defs" => node.child_node(2),
                    _ => None,
                };
                args.and_then(Node::expression)
                    .or_else(|| node.loc.get("name"))
            }
            MethodBodyTypeMismatch { .. }
            | SetterBodyTypeMismatch { .. }
            | UnknownConstant { .. }
            | UnknownInstanceVariable { .. }
            | UnknownGlobalVariable { .. }
            | UndeclaredMethodDefinition { .. }
            | MethodDefinitionInUndeclaredModule { .. } => node.loc.get("name"),
            MethodDefinitionMissing { .. } | UnexpectedDynamicMethod { .. } => {
                node.child_node(0).and_then(Node::expression)
            }
            _ => node.expression(),
        }
    }

    /// `error_name`: the class name.
    pub fn error_name(&self) -> &'static str {
        use Kind::*;
        match self {
            IncompatibleAssignment { .. } => "IncompatibleAssignment",
            UnexpectedPositionalArgument => "UnexpectedPositionalArgument",
            InsufficientPositionalArguments => "InsufficientPositionalArguments",
            UnexpectedKeywordArgument => "UnexpectedKeywordArgument",
            InsufficientKeywordArguments { .. } => "InsufficientKeywordArguments",
            UnresolvedOverloading { .. } => "UnresolvedOverloading",
            ArgumentTypeMismatch { .. } => "ArgumentTypeMismatch",
            NoMethod { .. } => "NoMethod",
            ReturnTypeMismatch { .. } => "ReturnTypeMismatch",
            SetterReturnTypeMismatch { .. } => "SetterReturnTypeMismatch",
            UnexpectedBlockGiven { .. } => "UnexpectedBlockGiven",
            RequiredBlockMissing { .. } => "RequiredBlockMissing",
            BlockTypeMismatch { .. } => "BlockTypeMismatch",
            BlockBodyTypeMismatch { .. } => "BlockBodyTypeMismatch",
            BreakTypeMismatch { .. } => "BreakTypeMismatch",
            ImplicitBreakValueMismatch { .. } => "ImplicitBreakValueMismatch",
            UnexpectedJump => "UnexpectedJump",
            UnexpectedJumpValue => "UnexpectedJumpValue",
            ClassModuleMismatch { .. } => "ClassModuleMismatch",
            MethodArityMismatch { .. } => "MethodArityMismatch",
            MethodParameterMismatch { .. } => "MethodParameterMismatch",
            DifferentMethodParameterKind { .. } => "DifferentMethodParameterKind",
            MethodReturnTypeAnnotationMismatch { .. } => "MethodReturnTypeAnnotationMismatch",
            MethodBodyTypeMismatch { .. } => "MethodBodyTypeMismatch",
            SetterBodyTypeMismatch { .. } => "SetterBodyTypeMismatch",
            UnexpectedYield => "UnexpectedYield",
            UnexpectedSuper { .. } => "UnexpectedSuper",
            MethodDefinitionMissing { .. } => "MethodDefinitionMissing",
            UnexpectedDynamicMethod { .. } => "UnexpectedDynamicMethod",
            UnknownConstant { .. } => "UnknownConstant",
            UnknownInstanceVariable { .. } => "UnknownInstanceVariable",
            UnknownGlobalVariable { .. } => "UnknownGlobalVariable",
            FallbackAny => "FallbackAny",
            UnsatisfiableConstraint { .. } => "UnsatisfiableConstraint",
            IncompatibleAnnotation { .. } => "IncompatibleAnnotation",
            UnreachableBranch => "UnreachableBranch",
            UnreachableValueBranch { .. } => "UnreachableValueBranch",
            ProcTypeExpected { .. } => "ProcTypeExpected",
            MultipleAssignmentConversionError { .. } => "MultipleAssignmentConversionError",
            UnsupportedSyntax { .. } => "UnsupportedSyntax",
            UnexpectedError { .. } => "UnexpectedError",
            SyntaxError { .. } => "SyntaxError",
            AnnotationSyntaxError { .. } => "AnnotationSyntaxError",
            FalseAssertion { .. } => "FalseAssertion",
            UnexpectedTypeArgument { .. } => "UnexpectedTypeArgument",
            InsufficientTypeArgument { .. } => "InsufficientTypeArgument",
            TypeArgumentMismatchError { .. } => "TypeArgumentMismatchError",
            IncompatibleArgumentForwarding { .. } => "IncompatibleArgumentForwarding",
            ProcHintIgnored { .. } => "ProcHintIgnored",
            RbsError { .. } => "RBSError",
            LibraryRbsError { .. } => "LibraryRBSError",
            InvalidIgnoreComment => "InvalidIgnoreComment",
            RedundantIgnoreComment => "RedundantIgnoreComment",
            UnannotatedEmptyCollection => "UnannotatedEmptyCollection",
            UnknownRecordKey { .. } => "UnknownRecordKey",
            UndeclaredMethodDefinition { .. } => "UndeclaredMethodDefinition",
            MethodDefinitionInUndeclaredModule { .. } => "MethodDefinitionInUndeclaredModule",
            DeprecatedReference { .. } => "DeprecatedReference",
        }
    }
}

impl RubyDiagnostic {
    /// A diagnostic on `node`, at the range Steep's constructor takes from it.
    pub fn new(node: &Node, kind: Kind) -> RubyDiagnostic {
        RubyDiagnostic {
            location: kind.location(node),
            node_type: Some(node.ty),
            node_id: Some(node as *const Node as usize),
            facts: None,
            kind,
        }
    }

    /// A diagnostic whose constructor takes its location (`location:`), with or without a node.
    pub fn at(node: Option<&Node>, location: Option<Range>, kind: Kind) -> RubyDiagnostic {
        RubyDiagnostic {
            kind,
            node_type: node.map(|n| n.ty),
            node_id: node.map(|n| n as *const Node as usize),
            facts: None,
            location,
        }
    }

    pub fn error_name(&self) -> &'static str {
        self.kind.error_name()
    }

    /// `diagnostic_code`: `Ruby::NoMethod` and so on.
    pub fn diagnostic_code(&self) -> String {
        format!("Ruby::{}", self.error_name())
    }

    /// `header_line`.
    ///
    /// # Panics
    /// Where Steep's `header_line` raises, on a node type the message has no words for.
    pub fn header_line(&self) -> String {
        use Kind::*;
        let node_type = || self.node_type.expect("the diagnostic has a node");
        match &self.kind {
            IncompatibleAssignment {
                lhs_type, rhs_type, ..
            } => {
                let element = match node_type() {
                    "ivasgn" | "lvasgn" | "gvasgn" | "cvasgn" => "a variable",
                    "casgn" => "a constant",
                    _ => "an expression",
                };
                format!(
                    "Cannot assign a value of type `{rhs_type}` to {element} of type `{lhs_type}`"
                )
            }
            UnexpectedPositionalArgument => "Unexpected positional argument".into(),
            InsufficientPositionalArguments => "More positional arguments are required".into(),
            UnexpectedKeywordArgument => "Unexpected keyword argument".into(),
            InsufficientKeywordArguments { missing_keywords } => {
                format!(
                    "More keyword arguments are required: {}",
                    missing_keywords.join(", ")
                )
            }
            UnresolvedOverloading {
                receiver_type,
                method_name,
                ..
            } => {
                format!(
                    "Cannot find compatible overloading of method `{method_name}` of type `{receiver_type}`"
                )
            }
            ArgumentTypeMismatch {
                expected, actual, ..
            } => {
                format!(
                    "Cannot pass a value of type `{actual}` as an argument of type `{expected}`"
                )
            }
            NoMethod { ty, method } => format!("Type `{ty}` does not have method `{method}`"),
            ReturnTypeMismatch {
                expected, actual, ..
            } => {
                format!(
                    "The method cannot return a value of type `{actual}` because declared as type `{expected}`"
                )
            }
            SetterReturnTypeMismatch {
                method_name,
                expected,
                actual,
                ..
            } => format!(
                "The setter method `{method_name}` cannot return a value of type `{actual}` because declared as type `{expected}`"
            ),
            UnexpectedBlockGiven { .. } => "The method cannot be called with a block".into(),
            RequiredBlockMissing { .. } => "The method cannot be called without a block".into(),
            BlockTypeMismatch {
                expected, actual, ..
            } => {
                format!(
                    "Cannot pass a value of type `{actual}` as a block-pass-argument of type `{expected}`"
                )
            }
            BlockBodyTypeMismatch {
                expected, actual, ..
            } => {
                format!(
                    "Cannot allow block body have type `{actual}` because declared as type `{expected}`"
                )
            }
            BreakTypeMismatch {
                expected, actual, ..
            } => {
                format!(
                    "Cannot break with a value of type `{actual}` because type `{expected}` is assumed"
                )
            }
            ImplicitBreakValueMismatch { jump_type, .. } => format!(
                "Breaking without a value may result an error because a value of type `{jump_type}` is expected"
            ),
            UnexpectedJump => "Cannot jump from here".into(),
            UnexpectedJumpValue => format!("The value given to {} will be ignored", node_type()),
            ClassModuleMismatch { name } => match node_type() {
                "module" => format!("{name} is declared as a class in RBS"),
                "class" => format!("{name} is declared as a module in RBS"),
                t => panic!("ClassModuleMismatch on {t}"),
            },
            MethodArityMismatch { method_type } => {
                format!("Method parameters are incompatible with declaration `{method_type}`")
            }
            MethodParameterMismatch { method_type } => {
                format!("The method parameter is incompatible with the declaration `{method_type}`")
            }
            DifferentMethodParameterKind { method_type } => {
                format!(
                    "The method parameter has different kind from the declaration `{method_type}`"
                )
            }
            MethodReturnTypeAnnotationMismatch {
                method_type,
                annotation_type,
                ..
            } => format!(
                "Annotation `@type return` specifies type `{annotation_type}` where declared as type `{method_type}`"
            ),
            MethodBodyTypeMismatch {
                expected, actual, ..
            } => {
                format!(
                    "Cannot allow method body have type `{actual}` because declared as type `{expected}`"
                )
            }
            SetterBodyTypeMismatch {
                expected,
                actual,
                method_name,
                ..
            } => format!(
                "Setter method `{method_name}` cannot have type `{actual}` because declared as type `{expected}`"
            ),
            UnexpectedYield => "No block given for `yield`".into(),
            UnexpectedSuper { method } => match method {
                Some(m) => format!("No superclass method `{m}` defined"),
                None => "`super` is not allowed from outside of method".into(),
            },
            MethodDefinitionMissing {
                module_name,
                kind,
                missing_method,
            } => {
                let m = match kind {
                    MethodKind::Module => format!(".{missing_method}"),
                    MethodKind::Instance => format!("#{missing_method}"),
                };
                format!("Cannot find implementation of method `{module_name}{m}`")
            }
            UnexpectedDynamicMethod { method_name, .. } => {
                format!("@dynamic annotation contains unknown method name `{method_name}`")
            }
            UnknownConstant { name, kind } => {
                let k = match kind {
                    ConstantKind::Constant => "constant",
                    ConstantKind::Class => "class",
                    ConstantKind::Module => "module",
                };
                format!("Cannot find the declaration of {k}: `{name}`")
            }
            UnknownInstanceVariable { name } => {
                format!("Cannot find the declaration of instance variable: `{name}`")
            }
            UnknownGlobalVariable { name } => {
                format!("Cannot find the declaration of global variable: `{name}`")
            }
            FallbackAny => "Cannot detect the type of the expression".into(),
            UnsatisfiableConstraint {
                method_type,
                var,
                sub_type,
                super_type,
                ..
            } => format!(
                "Unsatisfiable constraint `{sub_type} <: {var} <: {super_type}` is generated through {method_type}"
            ),
            IncompatibleAnnotation {
                var_name, relation, ..
            } => {
                format!(
                    "Type annotation about `{var_name}` is incompatible since {relation} doesn't hold"
                )
            }
            UnreachableBranch => "The branch is unreachable".into(),
            UnreachableValueBranch { ty } => {
                format!("The branch may evaluate to a value of `{ty}` but unreachable")
            }
            ProcTypeExpected { ty } => format!("Proc type is expected but `{ty}` is specified"),
            MultipleAssignmentConversionError {
                original_type,
                returned_type,
            } => format!(
                "Cannot convert `{original_type}` to Array or tuple (`#to_ary` returns `{returned_type}`)"
            ),
            UnsupportedSyntax { message } => match message {
                Some(m) => m.clone(),
                None => format!("Syntax `{}` is not supported in Steep", node_type()),
            },
            UnexpectedError { message, class, .. } => {
                format!("UnexpectedError: {message}({class})")
            }
            SyntaxError { message } => format!("SyntaxError: {message}"),
            AnnotationSyntaxError { message } => {
                format!("Type annotation has a syntax error: {message}")
            }
            FalseAssertion {
                assertion_type,
                node_type,
            } => format!(
                "Assertion cannot hold: no relationship between inferred type (`{node_type}`) and asserted type (`{assertion_type}`)"
            ),
            UnexpectedTypeArgument { method_type, .. } => {
                format!("Unexpected type arg is given to method type `{method_type}`")
            }
            InsufficientTypeArgument {
                type_args,
                method_type,
            } => format!(
                "Requires {} types, but {} given: `{method_type}`",
                method_type.type_params.len(),
                type_args.len()
            ),
            TypeArgumentMismatchError {
                type_argument,
                type_parameter,
                ..
            } => {
                format!(
                    "Cannot pass a type `{type_argument}` as a type parameter `{type_parameter}`"
                )
            }
            IncompatibleArgumentForwarding {
                method_name,
                params_pair,
                block_pair,
                ..
            } => {
                if *params_pair {
                    format!("Cannot forward arguments to `{method_name}`:")
                } else if *block_pair {
                    format!("Cannot forward block to `{method_name}`:")
                } else {
                    panic!("IncompatibleArgumentForwarding with no pair")
                }
            }
            ProcHintIgnored { hint_type } => {
                format!("The type hint given to the block is ignored: `{hint_type}`")
            }
            RbsError { header_line } => header_line.clone(),
            LibraryRbsError { .. } => {
                "Type checking failed due to error in library RBS file".into()
            }
            InvalidIgnoreComment => "Invalid ignore comment".into(),
            RedundantIgnoreComment => "Redundant ignore comment".into(),
            UnannotatedEmptyCollection => {
                format!("Empty {} doesn't have type annotation", node_type())
            }
            UnknownRecordKey { key } => {
                format!("Unknown key `{}` is given to a record type", key.inspect())
            }
            UndeclaredMethodDefinition {
                method_name,
                type_name,
            } => {
                let name = match node_type() {
                    "def" => format!("{type_name}#{method_name}"),
                    "defs" => format!("{type_name}.{method_name}"),
                    t => panic!("UndeclaredMethodDefinition on {t}"),
                };
                format!("Method `{name}` is not declared in RBS")
            }
            MethodDefinitionInUndeclaredModule { method_name } => {
                format!("Method `{method_name}` is defined in undeclared module")
            }
            DeprecatedReference { message } => {
                let header = match self.node_type {
                    Some("send" | "csend" | "block" | "numblock" | "itblock") => {
                        "The method is deprecated"
                    }
                    Some("const" | "casgn") => "The constant is deprecated",
                    Some("gvar" | "gvasgn") => "The global variable is deprecated",
                    t => panic!("Unexpected node: {t:?}"),
                };
                match message {
                    Some(m) => format!("{header}: {m}"),
                    None => header.to_string(),
                }
            }
        }
    }

    /// `detail_lines`.
    pub fn detail_lines(&self) -> Option<String> {
        use Kind::*;
        match &self.kind {
            IncompatibleAssignment { result, .. }
            | ArgumentTypeMismatch { result, .. }
            | ReturnTypeMismatch { result, .. }
            | SetterReturnTypeMismatch { result, .. }
            | BlockTypeMismatch { result, .. }
            | BlockBodyTypeMismatch { result, .. }
            | BreakTypeMismatch { result, .. }
            | ImplicitBreakValueMismatch { result, .. }
            | MethodReturnTypeAnnotationMismatch { result, .. }
            | MethodBodyTypeMismatch { result, .. }
            | SetterBodyTypeMismatch { result, .. }
            | UnsatisfiableConstraint { result, .. }
            | IncompatibleAnnotation { result, .. }
            | TypeArgumentMismatchError { result, .. } => detail_lines(result),
            IncompatibleArgumentForwarding { result, .. } => detail_lines2(result),
            UnresolvedOverloading {
                method_name,
                method_types,
                ..
            } => {
                let mut lines = vec!["Method types:".to_string()];
                let defn = format!("  def {method_name}");
                for (i, m) in method_types.iter().enumerate() {
                    if i == 0 {
                        lines.push(format!("{defn}: {m}"));
                    } else {
                        lines.push(format!("{}| {m}", " ".repeat(defn.chars().count())));
                    }
                }
                if method_types.is_empty() {
                    // `"#{defn}: #{nil}"`.
                    lines.push(format!("{defn}: "));
                }
                Some(lines.join("\n"))
            }
            UnexpectedError { backtrace, .. } => backtrace.as_ref().map(|trace| {
                let total = trace.len();
                let shown = if total > 30 { &trace[..15] } else { &trace[..] };
                let mut out = String::new();
                for (i, l) in shown.iter().enumerate() {
                    out.push_str(&format!("{}. {l}\n", i + 1));
                }
                if shown.len() != total {
                    out.push_str(&format!("  ({} more backtrace)\n", total - shown.len()));
                }
                out
            }),
            LibraryRbsError {
                header_line,
                position,
                detail,
            } => {
                let mut lines = vec![header_line.clone()];
                if let Some(p) = position {
                    lines.push(format!("({p})"));
                }
                if let Some(d) = detail {
                    lines.push(String::new());
                    lines.push(d.clone());
                }
                Some(lines.join("\n"))
            }
            _ => None,
        }
    }

    /// `full_message`: the header, then the detail lines.
    pub fn full_message(&self) -> String {
        match self.detail_lines() {
            Some(d) => format!("{}\n{d}", self.header_line()),
            None => self.header_line(),
        }
    }
}
