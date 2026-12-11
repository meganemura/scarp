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

#[derive(Debug)]
pub enum CheckResult {
    Skip(AnyRelation),
    Expand {
        relation: AnyRelation,
        child: Res,
    },
    All {
        relation: AnyRelation,
        branches: Vec<Res>,
    },
    Any {
        relation: AnyRelation,
        branches: Vec<Res>,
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
            CheckResult::Expand { child, .. } => child.success(),
            CheckResult::All { .. } => !self.failure(),
            CheckResult::Any { branches, .. } => branches.iter().any(|b| b.success()),
        }
    }

    /// A skipped branch is neither a success nor a failure.
    pub fn failure(&self) -> bool {
        match self {
            CheckResult::Skip(_) => false,
            CheckResult::All { branches, .. } => branches.iter().any(|b| b.failure()),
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
        Rc::new(CheckResult::Expand { relation, child })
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
}

impl AllBuilder {
    pub fn new(relation: AnyRelation) -> AllBuilder {
        AllBuilder {
            relation,
            branches: vec![],
        }
    }

    pub fn success(&self) -> bool {
        !self.branches.iter().any(|b| b.failure())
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
                self.branches.push(r);
            }
        } else {
            self.branches.push(Rc::new(CheckResult::Skip(relation)));
        }
        self.success()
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
}

impl AnyBuilder {
    pub fn new(relation: AnyRelation) -> AnyBuilder {
        AnyBuilder {
            relation,
            branches: vec![],
        }
    }

    pub fn failure(&self) -> bool {
        !self.branches.iter().any(|b| b.success())
    }

    pub fn add(&mut self, relation: AnyRelation, f: impl FnOnce(&AnyRelation) -> Res) -> bool {
        if self.failure() {
            let r = f(&relation);
            self.branches.push(r);
        } else {
            self.branches.push(Rc::new(CheckResult::Skip(relation)));
        }
        self.failure()
    }

    pub fn finish(self) -> Res {
        Rc::new(CheckResult::Any {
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

/// A successful result with only what can still be read of it: its own kind and relation,
/// which a dump prints, and enough below it to answer `success` and `failure` the same.
/// `failure_path` stops at a success, so nothing reads deeper; a cache that keeps a
/// success keeps this, rather than every node checked under it.
pub fn settled(r: &Res) -> Res {
    match &**r {
        CheckResult::Expand { relation, child } => {
            let c = settled(child);
            if Rc::ptr_eq(&c, child) {
                return r.clone();
            }
            Rc::new(CheckResult::Expand {
                relation: relation.clone(),
                child: c,
            })
        }
        CheckResult::All { relation, branches } if !branches.is_empty() => {
            Rc::new(CheckResult::All {
                relation: relation.clone(),
                branches: Vec::new(),
            })
        }
        CheckResult::Any { relation, branches } => {
            let first = branches
                .iter()
                .find(|b| b.success())
                .expect("a successful `Any` has a successful branch");
            let b = settled(first);
            if branches.len() == 1 && Rc::ptr_eq(&b, first) {
                return r.clone();
            }
            Rc::new(CheckResult::Any {
                relation: relation.clone(),
                branches: vec![b],
            })
        }
        _ => r.clone(),
    }
}
