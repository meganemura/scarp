//! The `scarp steep-diagnostics` debug command: builds Ruby diagnostics from the cases
//! `test/support/steep_diagnostics.rb` reads, and prints each one's code, range, and message in
//! the form that script prints Steep's, so the two compare line by line.
//!
//! The boundary: reads cases and prints; it decides nothing about diagnostics itself.

use super::ruby::{ConstantKind, Kind, MethodKind, RubyDiagnostic};
use crate::rbs::ast::TypeName;
use crate::rbs::parse_signature;
use crate::ruby::ast::{Node, Value};
use crate::types::debug::{parse_method_type, parse_type, unescape};
use crate::types::declared::Declared;
use crate::types::subtyping::{Check, Constraints, Relation};
use crate::types::{Factory, MethodType, Ty};

fn find_node<'a>(node: &'a Node, ty: &str, n: usize, seen: &mut usize) -> Option<&'a Node> {
    if node.ty == ty {
        if *seen == n {
            return Some(node);
        }
        *seen += 1;
    }
    node.children.iter().find_map(|c| match c {
        Value::Node(c) => find_node(c, ty, n, seen),
        _ => None,
    })
}

fn run(fields: &[String], declared: &Declared) -> Option<String> {
    let factory = Factory::new(declared);
    let (code, src, selector) = (fields.first()?, fields.get(1)?, fields.get(2)?);
    let opts: Vec<(&str, &str)> = fields[3..]
        .iter()
        .filter_map(|f| f.split_once('='))
        .collect();
    let opt = |k: &str| opts.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
    let ty = |s: &str| parse_type(s, &[]).map(|t| factory.ty(&t));
    let mty = |s: &str| parse_method_type(s, &[]).map(|m| factory.method_type(&m));
    let t1 = opt("t1").and_then(ty);
    let t2 = opt("t2").and_then(ty);
    let mt = opt("mt").and_then(mty);
    let (relation, result) = match (&t1, &t2) {
        (Some(a), Some(b)) => {
            let relation = Relation::new(b.clone(), a.clone());
            let mut check = Check::new(declared);
            let r = check.check(
                relation.clone(),
                &mut Constraints::empty(),
                Ty::SelfType,
                Some(Ty::Instance),
                Some(Ty::Class),
            );
            (Some(relation), Some(r))
        }
        _ => (None, None),
    };
    let source = unescape(src);
    let tree = crate::ruby::translate::parse(source.as_bytes(), "a.rb").ok()??;
    let (nty, n) = selector.split_once('#')?;
    let node = find_node(&tree, nty, n.parse().ok()?, &mut 0)?;
    let name = opt("name");
    let type_name = || TypeName::parse(name.unwrap());
    let method = || opt("method").unwrap().to_string();
    let t1 = || t1.clone().unwrap();
    let t2 = || t2.clone().unwrap();
    let mt = || -> MethodType { mt.clone().unwrap() };
    let result = || result.clone().unwrap();
    use Kind::*;
    let kind = match code.as_str() {
        "IncompatibleAssignment" => IncompatibleAssignment {
            lhs_type: t1(),
            rhs_type: t2(),
            result: result(),
        },
        "UnexpectedPositionalArgument" => UnexpectedPositionalArgument,
        "InsufficientPositionalArguments" => InsufficientPositionalArguments,
        "UnexpectedKeywordArgument" => UnexpectedKeywordArgument,
        "InsufficientKeywordArguments" => InsufficientKeywordArguments {
            missing_keywords: name.unwrap().split(',').map(String::from).collect(),
        },
        "UnresolvedOverloading" => UnresolvedOverloading {
            receiver_type: t1(),
            method_name: method(),
            method_types: opt("mts").unwrap().split(" || ").filter_map(mty).collect(),
        },
        "ArgumentTypeMismatch" => ArgumentTypeMismatch {
            expected: t1(),
            actual: t2(),
            result: result(),
        },
        "NoMethod" => NoMethod {
            ty: t1(),
            method: method(),
        },
        "ReturnTypeMismatch" => ReturnTypeMismatch {
            expected: t1(),
            actual: t2(),
            result: result(),
        },
        "SetterReturnTypeMismatch" => SetterReturnTypeMismatch {
            method_name: method(),
            expected: t1(),
            actual: t2(),
            result: result(),
        },
        "UnexpectedBlockGiven" => UnexpectedBlockGiven { method_type: mt() },
        "RequiredBlockMissing" => RequiredBlockMissing { method_type: mt() },
        "BlockTypeMismatch" => BlockTypeMismatch {
            expected: t1(),
            actual: t2(),
            result: result(),
        },
        "BlockBodyTypeMismatch" => BlockBodyTypeMismatch {
            expected: t1(),
            actual: t2(),
            result: result(),
        },
        "BreakTypeMismatch" => BreakTypeMismatch {
            expected: t1(),
            actual: t2(),
            result: result(),
        },
        "ImplicitBreakValueMismatch" => ImplicitBreakValueMismatch {
            jump_type: t1(),
            result: result(),
        },
        "UnexpectedJump" => UnexpectedJump,
        "UnexpectedJumpValue" => UnexpectedJumpValue,
        "ClassModuleMismatch" => ClassModuleMismatch { name: type_name() },
        "MethodArityMismatch" => MethodArityMismatch { method_type: mt() },
        "MethodParameterMismatch" => MethodParameterMismatch { method_type: mt() },
        "DifferentMethodParameterKind" => DifferentMethodParameterKind { method_type: mt() },
        "MethodReturnTypeAnnotationMismatch" => MethodReturnTypeAnnotationMismatch {
            method_type: t1(),
            annotation_type: t2(),
            result: result(),
        },
        "MethodBodyTypeMismatch" => MethodBodyTypeMismatch {
            expected: t1(),
            actual: t2(),
            result: result(),
        },
        "SetterBodyTypeMismatch" => SetterBodyTypeMismatch {
            expected: t1(),
            actual: t2(),
            result: result(),
            method_name: method(),
        },
        "UnexpectedYield" => UnexpectedYield,
        "UnexpectedSuper" => UnexpectedSuper {
            method: opt("method").map(String::from),
        },
        "MethodDefinitionMissing" => MethodDefinitionMissing {
            module_name: type_name(),
            kind: if opt("kind") == Some("module") {
                MethodKind::Module
            } else {
                MethodKind::Instance
            },
            missing_method: method(),
        },
        "UnexpectedDynamicMethod" => UnexpectedDynamicMethod {
            module_name: type_name(),
            method_name: method(),
        },
        "UnknownConstant" => UnknownConstant {
            name: type_name(),
            kind: match opt("kind") {
                Some("class") => ConstantKind::Class,
                Some("module") => ConstantKind::Module,
                _ => ConstantKind::Constant,
            },
        },
        "UnknownInstanceVariable" => UnknownInstanceVariable {
            name: name?.to_string(),
        },
        "UnknownGlobalVariable" => UnknownGlobalVariable {
            name: name?.to_string(),
        },
        "FallbackAny" => FallbackAny,
        "UnsatisfiableConstraint" => UnsatisfiableConstraint {
            method_type: mt(),
            var: opt("var")?.to_string(),
            sub_type: t2(),
            super_type: t1(),
            result: result(),
        },
        "IncompatibleAnnotation" => IncompatibleAnnotation {
            var_name: opt("var")?.to_string(),
            result: result(),
            relation: relation?,
        },
        "UnreachableBranch" => UnreachableBranch,
        "UnreachableValueBranch" => UnreachableValueBranch { ty: t1() },
        "ProcTypeExpected" => ProcTypeExpected { ty: t1() },
        "MultipleAssignmentConversionError" => MultipleAssignmentConversionError {
            original_type: t1(),
            returned_type: t2(),
        },
        "UnsupportedSyntax" => UnsupportedSyntax {
            message: opt("message").map(String::from),
        },
        "FalseAssertion" => FalseAssertion {
            assertion_type: t1(),
            node_type: t2(),
        },
        "InsufficientTypeArgument" => InsufficientTypeArgument {
            type_args: [opt("t1").and_then(ty), opt("t2").and_then(ty)]
                .into_iter()
                .flatten()
                .collect(),
            method_type: mt(),
        },
        "ProcHintIgnored" => ProcHintIgnored { hint_type: t1() },
        "UnannotatedEmptyCollection" => UnannotatedEmptyCollection,
        "UnknownRecordKey" => match t1() {
            Ty::Literal(key) => UnknownRecordKey { key },
            _ => return None,
        },
        "UndeclaredMethodDefinition" => UndeclaredMethodDefinition {
            method_name: method(),
            type_name: type_name(),
        },
        "MethodDefinitionInUndeclaredModule" => MethodDefinitionInUndeclaredModule {
            method_name: method(),
        },
        "DeprecatedReference" => {
            let d = RubyDiagnostic::at(
                Some(node),
                node.expression(),
                DeprecatedReference {
                    message: opt("message").map(String::from),
                },
            );
            return Some(line(&d));
        }
        _ => return None,
    };
    Some(line(&RubyDiagnostic::new(node, kind)))
}

fn line(d: &RubyDiagnostic) -> String {
    let range = d
        .location
        .map_or("nil".to_string(), |r| format!("{}-{}", r.start, r.end));
    format!(
        "{} @{range} {}",
        d.diagnostic_code(),
        crate::types::inspect::string(&d.full_message())
    )
}

/// `scarp steep-diagnostics SIGNATURE CASES`.
pub fn main(signature: &str, cases: &str) -> String {
    let Ok(sig) = parse_signature(signature) else {
        return "error: signature\n".to_string();
    };
    let declared = Declared::new(&[sig]);
    let mut out = String::new();
    for l in cases
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let fields: Vec<String> = l.split('\t').map(String::from).collect();
        out.push_str(&run(&fields, &declared).unwrap_or_else(|| format!("error: {l}")));
        out.push('\n');
    }
    out
}
