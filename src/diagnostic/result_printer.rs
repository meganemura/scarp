//! `Diagnostic::Ruby::ResultPrinter` and `Diagnostic::ResultPrinter2`: the detail lines of a
//! diagnostic that carries a subtyping result, one line per step of the failure path, from the
//! root to the pair that failed, indented two spaces more at each step.
//!
//! The boundary: text from a `Res`; it decides nothing about subtyping.

use crate::types::subtyping::relation::Operand;
use crate::types::subtyping::result::{AnyRelation, CheckResult, FailureError, Res, failure_path};

fn is_nil(o: &Operand) -> bool {
    matches!(o, Operand::Nil | Operand::Block(None))
}

fn interface(r: &AnyRelation) -> bool {
    matches!(
        (&r.sub_type, &r.super_type),
        (Operand::Shape(_), Operand::Shape(_))
    )
}

fn method(r: &AnyRelation) -> bool {
    let m = |o: &Operand| matches!(o, Operand::Entry(_) | Operand::MethodType(_));
    m(&r.sub_type) && m(&r.super_type)
}

fn function(r: &AnyRelation) -> bool {
    matches!(
        (&r.sub_type, &r.super_type),
        (Operand::Function(_), Operand::Function(_))
    )
}

fn params(r: &AnyRelation) -> bool {
    matches!(
        (&r.sub_type, &r.super_type),
        (Operand::Params(_), Operand::Params(_))
    )
}

fn block(r: &AnyRelation) -> bool {
    let b = |o: &Operand| matches!(o, Operand::Block(_)) || is_nil(o);
    b(&r.sub_type) && b(&r.super_type)
}

/// `Relation#type?`.
fn type_relation(r: &AnyRelation) -> bool {
    !interface(r) && !method(r) && !function(r) && !params(r) && !block(r)
}

/// `ResultPrinter#relation_message`.
pub fn relation_message(r: &AnyRelation) -> Option<String> {
    if type_relation(r) {
        Some(r.to_string())
    } else if method(r) {
        matches!(
            (&r.sub_type, &r.super_type),
            (Operand::MethodType(_), Operand::MethodType(_))
        )
        .then(|| r.to_string())
    } else if interface(r) {
        None
    } else if block(r) {
        Some("(Blocks are incompatible)".to_string())
    } else if function(r) {
        None
    } else if params(r) {
        Some("(Params are incompatible)".to_string())
    } else {
        None
    }
}

fn indent(lines: Vec<String>) -> Option<String> {
    let text: Vec<String> = lines
        .into_iter()
        .enumerate()
        .map(|(i, m)| format!("{}{m}", "  ".repeat(i + 1)))
        .collect();
    (!text.is_empty()).then(|| text.join("\n"))
}

/// `ResultPrinter#detail_lines`.
pub fn detail_lines(result: &Res) -> Option<String> {
    let path = failure_path(result).unwrap_or_default();
    indent(
        path.iter()
            .rev()
            .filter_map(|r| relation_message(r.relation()))
            .collect(),
    )
}

/// `ResultPrinter2#result_line`.
pub fn result_line(r: &Res) -> Option<String> {
    match &**r {
        CheckResult::Failure { relation, error } => match &**error {
            FailureError::UnknownPair { .. } => None,
            FailureError::UnsatisfiedConstraints(_) => {
                Some(format!("Unsatisfied constraints: {relation}"))
            }
            FailureError::MethodMissing { name } => Some(format!("Method `{name}` is missing")),
            FailureError::BlockMismatch { .. } => Some(format!("Incomaptible block: {relation}")),
            FailureError::ParameterMismatch { .. } => Some(if params(relation) {
                format!(
                    "Incompatible arity: {} and {}",
                    relation.super_type, relation.sub_type
                )
            } else {
                format!("Incompatible arity: {relation}")
            }),
            FailureError::PolyMethodSubtyping { .. } => Some(format!(
                "Unsupported polymorphic method comparison: {relation}"
            )),
            FailureError::SelfBindingMismatch => {
                Some(format!("Incompatible block self type: {relation}"))
            }
            // Steep's `case` has no branch for it, so the line is nil.
            FailureError::LoopAbort => None,
        },
        other => Some(other.relation().to_string()),
    }
}

/// `ResultPrinter2#detail_lines`.
pub fn detail_lines2(result: &Res) -> Option<String> {
    let path = failure_path(result).unwrap_or_default();
    indent(path.iter().rev().filter_map(result_line).collect())
}
