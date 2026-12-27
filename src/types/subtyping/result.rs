//! `Subtyping::Result`: the tree a check builds, which says whether a
//! relation holds and, when it does not, the path to the pair that failed.
//!
//! The boundary: a value, and the builders for `All` and `Any` nodes that
//! stop checking once the answer is decided, as Steep's `add` does.

use std::fmt;
use std::rc::Rc;

use super::constraints::UnsatisfiableConstraint;
use super::relation::{Operand, Relation};

pub type AnyRelation = Relation<Operand>;
pub type Res = Rc<CheckResult>;

#[derive(Debug)]
pub enum FailureError {
    MethodMissing { name: String },
    BlockMismatch { name: String },
    ParameterMismatch { name: String },
    UnknownPair { relation: AnyRelation },
    PolyMethodSubtyping { name: String },
    UnsatisfiedConstraints(Box<UnsatisfiableConstraint>),
    SelfBindingMismatch,
    LoopAbort,
}

impl FailureError {
    pub fn message(&self) -> String {
        match self {
            FailureError::MethodMissing { name } => format!("Method {name} is missing"),
            FailureError::BlockMismatch { name } => {
                format!("Method {name} is incompatible for block")
            }
            FailureError::ParameterMismatch { name } => {
                format!("Method {name} or its block has incompatible parameters")
            }
            FailureError::UnknownPair { relation } => format!("{relation} does not hold"),
            FailureError::PolyMethodSubtyping { name } => {
                format!("Method {name} requires uncheckable polymorphic subtyping")
            }
            FailureError::UnsatisfiedConstraints(e) => format!(
                "A constraint on {} cannot be solved: {} <: {}",
                e.var, e.sub_type, e.super_type
            ),
            FailureError::SelfBindingMismatch => "Self binding is incompatible".to_string(),
            FailureError::LoopAbort => format!(
                "Detected infinite loop with limit of `{}`; specify $STEEP_SUBTYPING_ABORT_LIMIT env var to override the limit.",
                super::check::abort_limit()
            ),
        }
    }

    /// The Ruby class name, which the comparison with Steep prints.
    pub fn class_name(&self) -> &'static str {
        match self {
            FailureError::MethodMissing { .. } => "MethodMissingError",
            FailureError::BlockMismatch { .. } => "BlockMismatchError",
            FailureError::ParameterMismatch { .. } => "ParameterMismatchError",
            FailureError::UnknownPair { .. } => "UnknownPairError",
            FailureError::PolyMethodSubtyping { .. } => "PolyMethodSubtyping",
            FailureError::UnsatisfiedConstraints(_) => "UnsatisfiedConstraints",
            FailureError::SelfBindingMismatch => "SelfBindingMismatch",
            FailureError::LoopAbort => "LoopAbort",
        }
    }
}

/// A node never changes once it is built, and the cache shares nodes between trees. So a node with
/// children keeps the answer it got from them: asking a node again would walk every shared child
/// again, and an interface of some hundred methods asks after each of them.
#[derive(Debug)]
pub enum CheckResult {
    Skip(AnyRelation),
    Expand {
        relation: AnyRelation,
        child: Res,
        success: bool,
    },
    All {
        relation: AnyRelation,
        branches: Vec<Res>,
        success: bool,
    },
    Any {
        relation: AnyRelation,
        branches: Vec<Res>,
        success: bool,
    },
    Success(AnyRelation),
    Failure {
        relation: AnyRelation,
        error: Box<FailureError>,
    },
}

impl CheckResult {
    pub fn relation(&self) -> &AnyRelation {
        match self {
            CheckResult::Skip(r) | CheckResult::Success(r) => r,
            CheckResult::Expand { relation, .. }
            | CheckResult::All { relation, .. }
            | CheckResult::Any { relation, .. }
            | CheckResult::Failure { relation, .. } => relation,
        }
    }

    pub fn success(&self) -> bool {
        match self {
            CheckResult::Skip(_) | CheckResult::Failure { .. } => false,
            CheckResult::Success(_) => true,
            CheckResult::Expand { success, .. }
            | CheckResult::All { success, .. }
            | CheckResult::Any { success, .. } => *success,
        }
    }

    /// A skipped branch is neither a success nor a failure.
    pub fn failure(&self) -> bool {
        match self {
            CheckResult::Skip(_) => false,
            _ => !self.success(),
        }
    }

    /// The Ruby class name, which the comparison with Steep prints.
    pub fn class_name(&self) -> &'static str {
        match self {
            CheckResult::Skip(_) => "Skip",
            CheckResult::Expand { .. } => "Expand",
            CheckResult::All { .. } => "All",
            CheckResult::Any { .. } => "Any",
            CheckResult::Success(_) => "Success",
            CheckResult::Failure { .. } => "Failure",
        }
    }

    pub fn success_of(relation: AnyRelation) -> Res {
        Rc::new(CheckResult::Success(relation))
    }

    pub fn failure_of(relation: AnyRelation, error: FailureError) -> Res {
        Rc::new(CheckResult::Failure {
            relation,
            error: Box::new(error),
        })
    }

    pub fn expand(relation: AnyRelation, child: Res) -> Res {
        let success = child.success();
        Rc::new(CheckResult::Expand {
            relation,
            child,
            success,
        })
    }
}

/// `failure_path`: the failure that decided the result first, then each node
/// above it up to the root, as Steep builds it with `unshift`; `None` when
/// the result is not a failure.
pub fn failure_path(r: &Res) -> Option<Vec<Res>> {
    let mut path = root_to_failure(r)?;
    path.reverse();
    Some(path)
}

fn root_to_failure(r: &Res) -> Option<Vec<Res>> {
    let mut path = Vec::new();
    let mut cur = r.clone();
    loop {
        match &*cur {
            CheckResult::Success(_) => return None,
            CheckResult::Skip(_) => return None,
            CheckResult::Failure { .. } => {
                path.push(cur.clone());
                return Some(path);
            }
            CheckResult::Expand { child, .. } => {
                if !child.failure() {
                    return None;
                }
                path.push(cur.clone());
                let next = child.clone();
                cur = next;
            }
            CheckResult::All { branches, .. } => {
                if !cur.failure() {
                    return None;
                }
                path.push(cur.clone());
                let next = branches.iter().find(|b| b.failure()).cloned()?;
                cur = next;
            }
            CheckResult::Any { branches, .. } => {
                if !cur.failure() {
                    return None;
                }
                path.push(cur.clone());
                match branches.iter().find(|b| b.failure()).cloned() {
                    Some(next) => cur = next,
                    None => return Some(path),
                }
            }
        }
    }
}

/// `All`: holds when every branch holds; a branch added after one failed
/// is skipped, not checked.
pub struct AllBuilder {
    relation: AnyRelation,
    branches: Vec<Res>,
    failed: bool,
}

impl AllBuilder {
    pub fn new(relation: AnyRelation) -> AllBuilder {
        AllBuilder {
            relation,
            branches: vec![],
            failed: false,
        }
    }

    pub fn success(&self) -> bool {
        !self.failed
    }

    /// `add`: checks `relation` with `f` while nothing has failed. `f` may
    /// return `None`, which adds nothing. Returns whether a later branch
    /// could still change the result.
    pub fn add(
        &mut self,
        relation: AnyRelation,
        f: impl FnOnce(&AnyRelation) -> Option<Res>,
    ) -> bool {
        if self.success() {
            if let Some(r) = f(&relation) {
                self.failed = r.failure();
                self.branches.push(r);
            }
        } else {
            self.branches.push(Rc::new(CheckResult::Skip(relation)));
        }
        self.success()
    }

    /// Only a skipped branch needs a separate copy of its relation.
    /// A checked branch already owns the relation in its result.
    pub(super) fn check_or_skip(
        &mut self,
        skipped: impl FnOnce() -> AnyRelation,
        check: impl FnOnce() -> Res,
    ) {
        if self.success() {
            let r = check();
            self.failed = r.failure();
            self.branches.push(r);
        } else {
            self.branches.push(Rc::new(CheckResult::Skip(skipped())));
        }
    }

    /// `add` of several relations with one block.
    pub fn add_each(
        &mut self,
        relations: Vec<AnyRelation>,
        mut f: impl FnMut(&AnyRelation) -> Option<Res>,
    ) -> bool {
        for r in relations {
            self.add(r, &mut f);
        }
        self.success()
    }

    pub fn add_result(&mut self, result: Option<Res>) -> bool {
        match result {
            Some(r) => {
                let rel = r.relation().clone();
                self.add(rel, |_| Some(r))
            }
            None => self.success(),
        }
    }

    pub fn finish(self) -> Res {
        Rc::new(CheckResult::All {
            success: !self.failed,
            relation: self.relation,
            branches: self.branches,
        })
    }
}

/// `Any`: holds when one branch holds; a branch added after one held is
/// skipped.
pub struct AnyBuilder {
    relation: AnyRelation,
    branches: Vec<Res>,
    held: bool,
}

impl AnyBuilder {
    pub fn new(relation: AnyRelation) -> AnyBuilder {
        AnyBuilder {
            relation,
            branches: vec![],
            held: false,
        }
    }

    pub fn failure(&self) -> bool {
        !self.held
    }

    pub(super) fn check_or_skip(
        &mut self,
        skipped: impl FnOnce() -> AnyRelation,
        check: impl FnOnce() -> Res,
    ) {
        if self.failure() {
            let r = check();
            self.held = r.success();
            self.branches.push(r);
        } else {
            self.branches.push(Rc::new(CheckResult::Skip(skipped())));
        }
    }

    pub fn add(&mut self, relation: AnyRelation, f: impl FnOnce(&AnyRelation) -> Res) -> bool {
        if self.failure() {
            let r = f(&relation);
            self.held = r.success();
            self.branches.push(r);
        } else {
            self.branches.push(Rc::new(CheckResult::Skip(relation)));
        }
        self.failure()
    }

    pub fn finish(self) -> Res {
        Rc::new(CheckResult::Any {
            success: self.held,
            relation: self.relation,
            branches: self.branches,
        })
    }
}

impl fmt::Display for CheckResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({})", self.class_name(), self.relation())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ty::Ty;

    fn relation() -> AnyRelation {
        Relation::new(Ty::Nil, Ty::Top).any()
    }

    /// A walk of the children on each question would visit 2^60 nodes here.
    #[test]
    fn a_shared_child_is_asked_once() {
        for holds in [true, false] {
            let mut node = if holds {
                CheckResult::success_of(relation())
            } else {
                CheckResult::failure_of(relation(), FailureError::SelfBindingMismatch)
            };
            for _ in 0..60 {
                let child = node;
                let mut any = AnyBuilder::new(relation());
                let mut all = AllBuilder::new(relation());
                for _ in 0..2 {
                    any.add(relation(), |_| child.clone());
                    all.add(relation(), |_| Some(child.clone()));
                }
                let mut both = AllBuilder::new(relation());
                both.add_result(Some(any.finish()));
                both.add_result(Some(all.finish()));
                node = CheckResult::expand(relation(), both.finish());
            }
            assert_eq!(node.success(), holds);
            assert_eq!(node.failure(), !holds);
        }
    }

    #[test]
    fn a_skipped_branch_decides_nothing() {
        let skip: Res = Rc::new(CheckResult::Skip(relation()));
        assert!(!skip.success() && !skip.failure());
        let mut all = AllBuilder::new(relation());
        all.add_result(Some(skip.clone()));
        assert!(all.finish().success());
        let mut any = AnyBuilder::new(relation());
        any.add(relation(), |_| skip);
        assert!(any.finish().failure());
        assert!(AllBuilder::new(relation()).finish().success());
        assert!(AnyBuilder::new(relation()).finish().failure());
    }
}
