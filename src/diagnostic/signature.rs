//! `Steep::Diagnostic::Signature`: the `RBS::*` diagnostics, each with the
//! message Steep writes for it, and `from_rbs_error`, which turns an error
//! of the rbs gem into one.
//!
//! The boundary: a diagnostic holds its texts already written. The parts
//! that print Steep types (an argument, a relation, a failure trace) are
//! written by the validator, which has the factory; this module turns a
//! location into an LSP range and knows nothing of how one is found.

use super::{Diagnostic, Level, Position};
use crate::rbs::ast::{Loc, TypeName, Variance};
use crate::rbs::definition::Ancestor;
use crate::rbs::env::FileId;
use crate::rbs::errors::{MixinKind, RbsError};
use crate::rbs::types;
use crate::types::subtyping::Operand;
use crate::types::subtyping::result::{CheckResult, FailureError, Res, failure_path};

/// One diagnostic class of `Steep::Diagnostic::Signature`, with what its
/// message reads.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// The exception's message, written whole.
    SyntaxError {
        message: String,
    },
    DuplicatedDeclaration {
        type_name: String,
    },
    UnknownTypeName {
        name: TypeName,
    },
    InvalidTypeApplication {
        name: TypeName,
        args: usize,
        params: usize,
    },
    UnsatisfiableTypeApplication {
        type_name: TypeName,
        type_arg: String,
        upper_bound: String,
        detail: Option<String>,
    },
    InvalidMethodOverload {
        class_name: TypeName,
        method_name: String,
    },
    UnknownMethodAlias {
        class_name: TypeName,
        method_name: String,
    },
    DuplicatedMethodDefinition {
        class_name: TypeName,
        method_name: String,
    },
    RecursiveAlias {
        class_name: TypeName,
        names: Vec<String>,
    },
    /// Each ancestor as `header_line` writes it.
    RecursiveAncestor {
        ancestors: Vec<String>,
    },
    SuperclassMismatch {
        name: TypeName,
    },
    GenericParameterMismatch {
        name: TypeName,
    },
    InvalidVarianceAnnotation {
        param_name: String,
        variance: Variance,
    },
    ModuleSelfTypeError {
        name: TypeName,
        relation: String,
        detail: Option<String>,
    },
    InstanceVariableDuplicationError {
        type_name: TypeName,
        variable_name: String,
    },
    ClassInstanceVariableDuplicationError {
        type_name: TypeName,
        variable_name: String,
    },
    ClassVariableDuplicationError {
        class_name: TypeName,
        other_class_name: TypeName,
        variable_name: String,
    },
    InstanceVariableTypeError {
        var_type: String,
        parent_type: String,
    },
    MixinClassError {
        kind: MixinKind,
        member_name: TypeName,
        type_name: TypeName,
    },
    InheritModuleError {
        super_name: TypeName,
    },
    UnexpectedError {
        message: String,
    },
    RecursiveTypeAlias {
        alias_names: Vec<TypeName>,
    },
    NonregularTypeAlias {
        type_name: TypeName,
        nonregular_type: String,
    },
    InconsistentClassModuleAliasError {
        module_alias: bool,
        new_name: TypeName,
        old_name: TypeName,
    },
    CyclicClassAliasDefinitionError {
        new_name: TypeName,
    },
    TypeParamDefaultReferenceError {
        param_name: String,
    },
    UnsatisfiableGenericsDefaultType {
        param_name: String,
        relation: String,
        detail: Option<String>,
    },
    DeprecatedTypeName {
        type_name: TypeName,
        message: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct SignatureDiagnostic {
    pub kind: Kind,
    /// `None` where Steep's diagnostic has no location; Steep raises on one
    /// when it reports it, so it is never reported.
    pub location: Option<Loc>,
    /// `related_locations`: the other places the same error is about.
    pub related_locations: Vec<Loc>,
}

impl SignatureDiagnostic {
    pub fn new(kind: Kind, location: Option<Loc>) -> SignatureDiagnostic {
        SignatureDiagnostic {
            kind,
            location,
            related_locations: Vec::new(),
        }
    }

    /// The diagnostic at each of its places in `file`: a duplicated method may be found from
    /// a file that does not hold the first definition.
    pub fn in_file(&self, file: FileId) -> impl Iterator<Item = SignatureDiagnostic> + '_ {
        self.location
            .iter()
            .chain(&self.related_locations)
            .filter(move |l| l.file as FileId == file)
            .map(|l| SignatureDiagnostic {
                kind: self.kind.clone(),
                location: Some(*l),
                related_locations: Vec::new(),
            })
    }

    /// `error_name`: the class name, which `diagnostic_code` prefixes with `RBS::`.
    pub fn error_name(&self) -> &'static str {
        use Kind::*;
        match &self.kind {
            SyntaxError { .. } => "SyntaxError",
            DuplicatedDeclaration { .. } => "DuplicatedDeclaration",
            UnknownTypeName { .. } => "UnknownTypeName",
            InvalidTypeApplication { .. } => "InvalidTypeApplication",
            UnsatisfiableTypeApplication { .. } => "UnsatisfiableTypeApplication",
            InvalidMethodOverload { .. } => "InvalidMethodOverload",
            UnknownMethodAlias { .. } => "UnknownMethodAlias",
            DuplicatedMethodDefinition { .. } => "DuplicatedMethodDefinition",
            RecursiveAlias { .. } => "RecursiveAlias",
            RecursiveAncestor { .. } => "RecursiveAncestor",
            SuperclassMismatch { .. } => "SuperclassMismatch",
            GenericParameterMismatch { .. } => "GenericParameterMismatch",
            InvalidVarianceAnnotation { .. } => "InvalidVarianceAnnotation",
            ModuleSelfTypeError { .. } => "ModuleSelfTypeError",
            InstanceVariableDuplicationError { .. } => "InstanceVariableDuplicationError",
            ClassInstanceVariableDuplicationError { .. } => "ClassInstanceVariableDuplicationError",
            ClassVariableDuplicationError { .. } => "ClassVariableDuplicationError",
            InstanceVariableTypeError { .. } => "InstanceVariableTypeError",
            MixinClassError { .. } => "MixinClassError",
            InheritModuleError { .. } => "InheritModuleError",
            UnexpectedError { .. } => "UnexpectedError",
            RecursiveTypeAlias { .. } => "RecursiveTypeAlias",
            NonregularTypeAlias { .. } => "NonregularTypeAlias",
            InconsistentClassModuleAliasError { .. } => "InconsistentClassModuleAliasError",
            CyclicClassAliasDefinitionError { .. } => "CyclicClassAliasDefinitionError",
            TypeParamDefaultReferenceError { .. } => "TypeParamDefaultReferenceError",
            UnsatisfiableGenericsDefaultType { .. } => "UnsatisfiableGenericsDefaultType",
            DeprecatedTypeName { .. } => "DeprecatedTypeName",
        }
    }

    pub fn diagnostic_code(&self) -> String {
        format!("RBS::{}", self.error_name())
    }

    pub fn header_line(&self) -> String {
        use Kind::*;
        match &self.kind {
            SyntaxError { message } => message.clone(),
            DuplicatedDeclaration { type_name } => {
                format!("Declaration of `{type_name}` is duplicated")
            }
            UnknownTypeName { name } => format!("Cannot find type `{name}`"),
            InvalidTypeApplication { name, args, params } => {
                if *params == 0 {
                    format!(
                        "Type `{name}` is not generic but used as a generic type with {args} arguments"
                    )
                } else if *args == 0 {
                    format!("Type `{name}` is generic but used as a non generic type")
                } else {
                    format!(
                        "Type `{name}` expects {params} arguments, but {args} arguments are given"
                    )
                }
            }
            UnsatisfiableTypeApplication {
                type_name,
                type_arg,
                upper_bound,
                ..
            } => format!(
                "Type application of `{type_name}` doesn't satisfy the constraints: {type_arg} <: {upper_bound}"
            ),
            InvalidMethodOverload {
                class_name,
                method_name,
            } => format!(
                "Cannot find a non-overloading definition of `{method_name}` in `{class_name}`"
            ),
            UnknownMethodAlias {
                class_name,
                method_name,
            } => format!("Cannot find the original method `{method_name}` in `{class_name}`"),
            DuplicatedMethodDefinition {
                class_name,
                method_name,
            } => format!(
                "Non-overloading method definition of `{method_name}` in `{class_name}` cannot be duplicated"
            ),
            RecursiveAlias { class_name, names } => format!(
                "Circular method alias is detected in `{class_name}`: {}",
                names.join(" -> ")
            ),
            RecursiveAncestor { ancestors } => format!(
                "Circular inheritance/mix-in is detected: {}",
                ancestors.join(" <: ")
            ),
            SuperclassMismatch { name } => {
                format!("Different superclasses are specified for `{name}`")
            }
            GenericParameterMismatch { name } => {
                format!("Different generic parameters are specified across definitions of `{name}`")
            }
            InvalidVarianceAnnotation {
                param_name,
                variance,
            } => format!(
                "The variance of type parameter `{param_name}` is {}, but used in incompatible position here",
                match variance {
                    Variance::Invariant => "invariant",
                    Variance::Covariant => "covariant",
                    Variance::Contravariant => "contravariant",
                }
            ),
            ModuleSelfTypeError { name, relation, .. } => format!(
                "Module self type constraint in type `{name}` doesn't satisfy: `{relation}`"
            ),
            InstanceVariableDuplicationError {
                type_name,
                variable_name,
            } => format!("Duplicated instance variable name `{variable_name}` in `{type_name}`"),
            ClassInstanceVariableDuplicationError {
                type_name,
                variable_name,
            } => format!(
                "Duplicated class instance variable name `{variable_name}` in `{type_name}`"
            ),
            ClassVariableDuplicationError {
                class_name,
                other_class_name,
                variable_name,
            } => format!(
                "Class variable definition `{variable_name}` in `{class_name}` may be overtaken by `{other_class_name}`"
            ),
            InstanceVariableTypeError {
                var_type,
                parent_type,
            } => format!(
                "Instance variable cannot have different type with parents: {var_type} <=> {parent_type}"
            ),
            MixinClassError {
                kind,
                member_name,
                type_name,
            } => format!(
                "Cannot {} a class `{member_name}` in the definition of `{type_name}`",
                match kind {
                    MixinKind::Include => "include",
                    MixinKind::Extend => "extend",
                    MixinKind::Prepend => "prepend",
                }
            ),
            InheritModuleError { super_name } => {
                format!("Cannot inherit from a module `{super_name}`")
            }
            UnexpectedError { message } => format!("Unexpected error: {message}"),
            RecursiveTypeAlias { alias_names } => format!(
                "Type aliases cannot be *directly recursive*: {}",
                alias_names
                    .iter()
                    .map(|n| n.to_s())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            NonregularTypeAlias {
                type_name,
                nonregular_type,
            } => format!("Type alias {type_name} is defined *non-regular*: {nonregular_type}"),
            InconsistentClassModuleAliasError {
                module_alias,
                new_name,
                old_name,
            } => format!(
                "A {} `{new_name}` cannot be an alias of `{old_name}`",
                if *module_alias { "module" } else { "class" }
            ),
            CyclicClassAliasDefinitionError { new_name } => {
                format!("{new_name} is a cyclic definition")
            }
            TypeParamDefaultReferenceError { param_name } => format!(
                "The default type of `{param_name}` cannot depend on optional type parameters"
            ),
            UnsatisfiableGenericsDefaultType {
                param_name,
                relation,
                ..
            } => format!(
                "The default type of `{param_name}` doesn't satisfy upper bound constraint: {relation}"
            ),
            DeprecatedTypeName { type_name, message } => match message {
                Some(m) => format!("Type `{type_name}` is deprecated: {m}"),
                None => format!("Type `{type_name}` is deprecated"),
            },
        }
    }

    pub fn detail_lines(&self) -> Option<&str> {
        match &self.kind {
            Kind::UnsatisfiableTypeApplication { detail, .. }
            | Kind::ModuleSelfTypeError { detail, .. }
            | Kind::UnsatisfiableGenericsDefaultType { detail, .. } => detail.as_deref(),
            _ => None,
        }
    }

    /// `Helper#full_message`.
    pub fn full_message(&self) -> String {
        match self.detail_lines() {
            Some(d) => format!("{}\n{d}", self.header_line()),
            None => self.header_line(),
        }
    }

    /// The file the diagnostic is in, which decides whose diagnostic it is.
    pub fn file(&self) -> Option<FileId> {
        self.location.map(|l| l.file as FileId)
    }

    /// `LSPFormatter#format` with the configuration a signature file gets:
    /// no per-class severities, so every diagnostic is an error, except a
    /// deprecated name, which the formatter always makes a warning.
    /// `index` is of the file the location is in.
    pub fn to_lsp(&self, index: &crate::source::LineIndex) -> Option<Diagnostic> {
        let loc = self.location?;
        let position = |byte: usize| {
            let (line, character) = index.line_col(byte);
            Position {
                line: line - 1,
                character,
            }
        };
        Some(Diagnostic {
            start: position(loc.start),
            end: position(loc.end),
            severity: match self.kind {
                Kind::DeprecatedTypeName { .. } => Level::Warning,
                _ => Level::Error,
            },
            message: self.full_message(),
            code: self.diagnostic_code(),
            facts: None,
        })
    }
}

/// `ResultPrinter2#detail_lines`: the failure trace, innermost relation
/// last, each line indented one step deeper.
pub fn result_detail_lines(result: &Res) -> Option<String> {
    let path = failure_path(result).unwrap_or_default();
    let lines: Vec<String> = path
        .iter()
        .rev()
        .filter_map(result_line)
        .enumerate()
        .map(|(i, m)| format!("{}{m}", "  ".repeat(i + 1)))
        .collect();
    let s = lines.join("\n");
    (!s.is_empty()).then_some(s)
}

fn result_line(result: &Res) -> Option<String> {
    match &**result {
        CheckResult::Failure { relation, error } => match error.as_ref() {
            FailureError::UnknownPair { .. } => None,
            FailureError::UnsatisfiedConstraints(_) => {
                Some(format!("Unsatisfied constraints: {relation}"))
            }
            FailureError::MethodMissing { name } => Some(format!("Method `{name}` is missing")),
            FailureError::BlockMismatch { .. } => Some(format!("Incomaptible block: {relation}")),
            FailureError::ParameterMismatch { .. } => {
                if matches!(relation.sub_type, Operand::Params(_)) {
                    Some(format!(
                        "Incompatible arity: {} and {}",
                        relation.super_type, relation.sub_type
                    ))
                } else {
                    Some(format!("Incompatible arity: {relation}"))
                }
            }
            FailureError::PolyMethodSubtyping { .. } => Some(format!(
                "Unsupported polymorphic method comparison: {relation}"
            )),
            FailureError::SelfBindingMismatch => {
                Some(format!("Incompatible block self type: {relation}"))
            }
            // Steep's `case` has no branch for a loop abort and answers nil.
            FailureError::LoopAbort => None,
        },
        r => Some(r.relation().to_string()),
    }
}

/// `Signature::SyntaxError` for a parse error, with the `RBS::ParsingError`
/// message: the file as Steep names it (`path`), the token, and its type.
pub fn syntax_error(
    path: &str,
    text: &str,
    index: &crate::source::LineIndex,
    error: &crate::rbs::ParseError,
) -> SignatureDiagnostic {
    let (sl, sc) = index.line_col(error.token.start);
    let (el, ec) = index.line_col(error.token.end);
    let source = text.get(error.token.start..error.token.end).unwrap_or("");
    SignatureDiagnostic::new(
        Kind::SyntaxError {
            message: format!(
                "{path}:{sl}:{sc}...{el}:{ec}: Syntax error: {}, token=`{source}` ({})",
                error.message, error.token_type
            ),
        },
        Some(error.token),
    )
}

/// `Diagnostic::Signature.from_rbs_error`. `None` for an error Steep does
/// not turn into a diagnostic, which Steep raises again: a check of such a
/// project does not finish there, so scarp reports nothing for it.
pub fn from_rbs_error(error: &RbsError) -> Option<SignatureDiagnostic> {
    use RbsError as E;
    let d = |kind: Kind, location: Option<Loc>| Some(SignatureDiagnostic::new(kind, location));
    match error {
        E::DuplicatedDeclaration { name, decls } => d(
            Kind::DuplicatedDeclaration {
                type_name: name.clone(),
            },
            decls.first().copied(),
        ),
        E::GenericParameterMismatch { name, location } => d(
            Kind::GenericParameterMismatch { name: name.clone() },
            Some(*location),
        ),
        E::InvalidTypeApplication {
            type_name,
            args,
            params,
            location,
        } => d(
            Kind::InvalidTypeApplication {
                name: type_name.clone(),
                args: args.len(),
                params: params.len(),
            },
            *location,
        ),
        E::NoTypeFound {
            type_name,
            location,
        } => d(
            Kind::UnknownTypeName {
                name: type_name.clone(),
            },
            *location,
        ),
        E::NoSuperclassFound {
            type_name,
            location,
        }
        | E::NoMixinFound {
            type_name,
            location,
        }
        | E::NoSelfTypeFound {
            type_name,
            location,
        } => d(
            Kind::UnknownTypeName {
                name: type_name.clone(),
            },
            Some(*location),
        ),
        E::InvalidOverloadMethod {
            type_name,
            method_name,
            members,
            ..
        } => d(
            Kind::InvalidMethodOverload {
                class_name: type_name.clone(),
                method_name: method_name.clone(),
            },
            members.first().copied(),
        ),
        E::DuplicatedMethodDefinition {
            self_type,
            method_name,
            members,
        } => Some(SignatureDiagnostic {
            related_locations: members.iter().skip(1).copied().collect(),
            ..SignatureDiagnostic::new(
                Kind::DuplicatedMethodDefinition {
                    class_name: self_type_name(self_type)?,
                    method_name: method_name.clone(),
                },
                members.first().copied(),
            )
        }),
        E::DuplicatedInterfaceMethodDefinition {
            self_type,
            method_name,
            location,
        } => d(
            Kind::DuplicatedMethodDefinition {
                class_name: self_type_name(self_type)?,
                method_name: method_name.clone(),
            },
            Some(*location),
        ),
        E::UnknownMethodAlias {
            type_name,
            original_name,
            location,
            ..
        } => d(
            Kind::UnknownMethodAlias {
                class_name: type_name.clone(),
                method_name: original_name.clone(),
            },
            Some(*location),
        ),
        E::RecursiveAliasDefinition { self_type, defs } => d(
            Kind::RecursiveAlias {
                class_name: self_type_name(self_type)?,
                names: defs.iter().map(|(n, _)| n.clone()).collect(),
            },
            defs.first().and_then(|(_, l)| *l),
        ),
        E::RecursiveAncestor {
            ancestors,
            location,
        } => d(
            Kind::RecursiveAncestor {
                ancestors: ancestors.iter().map(ancestor_to_s).collect(),
            },
            Some(*location),
        ),
        E::SuperclassMismatch { name, location } => d(
            Kind::SuperclassMismatch { name: name.clone() },
            Some(*location),
        ),
        E::InvalidVarianceAnnotation {
            param, location, ..
        } => d(
            Kind::InvalidVarianceAnnotation {
                param_name: param.name.clone(),
                variance: param.variance,
            },
            *location,
        ),
        E::MixinClass {
            type_name,
            kind,
            member_name,
            location,
        } => d(
            Kind::MixinClassError {
                kind: *kind,
                member_name: member_name.clone(),
                type_name: type_name.clone(),
            },
            Some(*location),
        ),
        E::RecursiveTypeAlias {
            alias_names,
            location,
        } => d(
            Kind::RecursiveTypeAlias {
                alias_names: alias_names.clone(),
            },
            Some(*location),
        ),
        // The nonregular type prints as a Steep type; the validator, which
        // has the factory, builds this one itself.
        E::NonregularTypeAlias { .. } => None,
        E::InheritModule {
            super_name,
            location,
            ..
        } => d(
            Kind::InheritModuleError {
                super_name: super_name.clone(),
            },
            Some(*location),
        ),
        E::InconsistentClassModuleAlias {
            new_name,
            old_name,
            module_alias,
            old_name_loc,
            ..
        } => d(
            Kind::InconsistentClassModuleAliasError {
                module_alias: *module_alias,
                new_name: new_name.clone(),
                old_name: old_name.clone(),
            },
            Some(*old_name_loc),
        ),
        E::CyclicClassAliasDefinition {
            new_name,
            new_name_loc,
            ..
        } => d(
            Kind::CyclicClassAliasDefinitionError {
                new_name: new_name.clone(),
            },
            Some(*new_name_loc),
        ),
        E::InstanceVariableDuplication {
            type_name,
            variable_name,
            location,
        } => d(
            Kind::InstanceVariableDuplicationError {
                type_name: type_name.clone(),
                variable_name: variable_name.clone(),
            },
            Some(*location),
        ),
        E::ClassInstanceVariableDuplication {
            type_name,
            variable_name,
            location,
        } => d(
            Kind::ClassInstanceVariableDuplicationError {
                type_name: type_name.clone(),
                variable_name: variable_name.clone(),
            },
            Some(*location),
        ),
        E::CyclicTypeParameterBound { .. } | E::Runtime(_) | E::StackOverflow => None,
    }
}

/// `type.name` of a definition's self type.
fn self_type_name(t: &crate::rbs::ast::Type) -> Option<TypeName> {
    use crate::rbs::ast::TypeKind;
    match &t.kind {
        TypeKind::ClassInstance { name, .. }
        | TypeKind::ClassSingleton { name, .. }
        | TypeKind::Interface { name, .. } => Some(name.clone()),
        _ => None,
    }
}

/// An ancestor as `RecursiveAncestor#header_line` writes it.
fn ancestor_to_s(a: &Ancestor) -> String {
    match a {
        Ancestor::Singleton { name, .. } => format!("singleton({name})"),
        Ancestor::Instance { name, args, .. } if args.is_empty() => name.to_s(),
        Ancestor::Instance { name, args, .. } => format!(
            "{name}[{}]",
            args.iter()
                .map(|t| types::type_to_s(t, 0))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}
