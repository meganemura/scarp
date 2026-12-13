//! Steep's `TypeInference::MultipleAssignment` (`multiple_assignment.rb`):
//! which type each target of `a, *b, c = rhs` gets from the right side's
//! type, and the hint a left side gives the right side.
//!
//! The boundary: it reads `mlhs` nodes and types; assigning the variables
//! is TypeConstruction's business.

use crate::ruby::ast::{Node, Value};
use crate::types::builtin::ARRAY;
use crate::types::{NameKind, Ty};

use super::type_env::{SPECIAL_LVAR_NAMES, TypeEnv};

/// `MultipleAssignment::Assignments`. The trailing assignments are in
/// reverse order, last target first, as Steep collects them.
#[derive(Clone, Debug)]
pub struct Assignments<'a> {
    pub rhs_type: Ty,
    pub optional: bool,
    pub leading_assignments: Vec<(&'a Node, Ty)>,
    pub trailing_assignments: Vec<(&'a Node, Ty)>,
    pub splat_assignment: Option<(&'a Node, Ty)>,
}

impl<'a> Assignments<'a> {
    /// `each`: leading, then the splat, then trailing.
    pub fn each(&self) -> impl Iterator<Item = &(&'a Node, Ty)> {
        self.leading_assignments
            .iter()
            .chain(&self.splat_assignment)
            .chain(&self.trailing_assignments)
    }
}

/// `expand(mlhs, rhs_type, optional)`: `None` for a right side that is
/// not a tuple, an array, or `untyped`. Steep raises when more than one
/// splat remains, which the parser does not produce; this answers `None`.
pub fn expand<'a>(mlhs: &'a Node, rhs_type: &Ty, optional: bool) -> Option<Assignments<'a>> {
    let lhss: Vec<&'a Node> = mlhs.children.iter().filter_map(Value::node).collect();
    match rhs_type {
        Ty::Tuple(types) => expand_tuple(lhss, rhs_type, types.to_vec(), optional),
        Ty::Name {
            kind: NameKind::Instance,
            ..
        } => {
            let Ty::Name { args, .. } = ARRAY.instance_type_of(rhs_type)? else {
                return None;
            };
            expand_array(lhss, rhs_type, args[0].clone(), optional)
        }
        Ty::Any => Some(expand_any(lhss, rhs_type, Ty::Any, optional)),
        _ => None,
    }
}

/// Splits the targets around the splat: leading from the front and
/// trailing from the back, each paired by `pair`, which advances its own
/// side of the element list.
/// Leading pairs, trailing pairs (last first), and the splat target.
type Split<'a> = (Vec<(&'a Node, Ty)>, Vec<(&'a Node, Ty)>, Option<&'a Node>);

/// `mlhs` in a multiple assignment uses `splat`; `mlhs` in parenthesized
/// block parameters `(a, *rest, b)` uses `restarg`.
fn is_splat(n: &Node) -> bool {
    matches!(n.ty, "splat" | "restarg")
}

fn split<'a>(
    mut lhss: Vec<&'a Node>,
    mut front: impl FnMut() -> Ty,
    mut back: impl FnMut() -> Ty,
) -> Option<Split<'a>> {
    let mut leading = Vec::new();
    let mut trailing = Vec::new();
    while let Some(first) = lhss.first().copied() {
        if is_splat(first) {
            break;
        }
        leading.push((first, front()));
        lhss.remove(0);
    }
    while let Some(last) = lhss.last().copied() {
        if is_splat(last) {
            break;
        }
        trailing.push((last, back()));
        lhss.pop();
    }
    match lhss.len() {
        0 => Some((leading, trailing, None)),
        1 => Some((leading, trailing, Some(lhss[0]))),
        _ => None,
    }
}

fn expand_tuple<'a>(
    lhss: Vec<&'a Node>,
    rhs_type: &Ty,
    tuples: Vec<Ty>,
    optional: bool,
) -> Option<Assignments<'a>> {
    let tuples = std::cell::RefCell::new(std::collections::VecDeque::from(tuples));
    let (leading, trailing, splat) = split(
        lhss,
        || tuples.borrow_mut().pop_front().unwrap_or(Ty::Nil),
        || tuples.borrow_mut().pop_back().unwrap_or(Ty::Nil),
    )?;
    let rest: Vec<Ty> = tuples.into_inner().into_iter().collect();
    Some(Assignments {
        rhs_type: rhs_type.clone(),
        optional,
        leading_assignments: leading,
        trailing_assignments: trailing,
        splat_assignment: splat.map(|n| (n, Ty::Tuple(rest.into()))),
    })
}

fn expand_array<'a>(
    lhss: Vec<&'a Node>,
    rhs_type: &Ty,
    element: Ty,
    optional: bool,
) -> Option<Assignments<'a>> {
    let (leading, trailing, splat) = split(
        lhss,
        || Ty::optional(element.clone()),
        || Ty::optional(element.clone()),
    )?;
    Some(Assignments {
        rhs_type: rhs_type.clone(),
        optional,
        leading_assignments: leading,
        trailing_assignments: trailing,
        splat_assignment: splat.map(|n| (n, ARRAY.instance_type(vec![element.clone()]))),
    })
}

fn expand_any<'a>(
    nodes: Vec<&'a Node>,
    rhs_type: &Ty,
    element: Ty,
    optional: bool,
) -> Assignments<'a> {
    let mut leading = Vec::new();
    let mut trailing = Vec::new();
    let mut splat = None;
    let mut after = false;
    for node in nodes {
        if is_splat(node) {
            splat = Some((node, ARRAY.instance_type(vec![element.clone()])));
            after = true;
        } else if after {
            trailing.push((node, element.clone()));
        } else {
            leading.push((node, element.clone()));
        }
    }
    Assignments {
        rhs_type: rhs_type.clone(),
        optional,
        leading_assignments: leading,
        trailing_assignments: trailing,
        splat_assignment: splat,
    }
}

/// `hint_for_mlhs(mlhs, env)`: the tuple of the targets' current types,
/// or `None` when a target is a splat or another kind of node.
pub fn hint_for_mlhs(mlhs: &Node, env: &TypeEnv<'_>) -> Option<Ty> {
    match mlhs.ty {
        "mlhs" => {
            let types: Option<Vec<Ty>> = mlhs
                .children
                .iter()
                .filter_map(Value::node)
                .map(|n| hint_for_mlhs(n, env))
                .collect();
            types.map(|ts: Vec<Ty>| Ty::Tuple(ts.into()))
        }
        "lvasgn" | "ivasgn" | "gvasgn" => {
            let name = mlhs.children.first().and_then(Value::sym).unwrap_or("");
            if SPECIAL_LVAR_NAMES.contains(&name) {
                Some(Ty::Any)
            } else {
                Some(env.var(name).unwrap_or(Ty::Any))
            }
        }
        _ => None,
    }
}
