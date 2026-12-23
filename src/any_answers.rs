//! The methods that every value answers alike, for a tool that writes types from what the checker
//! inferred.
//!
//! A call on an untyped value is `untyped`, in Steep and in Scarp, also where the method is one that
//! every object has and that gives the same class for each, as `x.nil?` does. Whether that holds is a
//! fact about the program that runs: a library may define its own `==` that gives nil. Scarp does not
//! know it, so the tool that asks says which methods, how many arguments each takes, and what it
//! gives. With `FLAG`, such a call on an untyped value has that type, and the checker itself carries
//! it to wherever the value goes. The call stays an untyped one in `--calls`, with its return type.
//!
//! The flag is not one of the fixes (`crate::fixes`): it changes what `scarp check` reports, so a
//! tool asks for it only on a run whose types it reads.

use crate::ruby::ast::{Node, Value};
use crate::types::builtin;
use crate::types::{Logic, Ty};
use std::sync::RwLock;

/// The flag of `scarp check` that names the methods, as `nil?:0:nil,==:1:bool?`.
pub const FLAG: &str = "--any-answers";

/// One method: its name, how many arguments a call passes, and what it gives.
#[derive(Clone, Debug)]
pub struct Answer {
    name: String,
    arguments: usize,
    gives: Kind,
}

/// What a method gives. Kept apart from the type, which no other thread can hold.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Not,
    IsNil,
    IsClass,
    Bool,
    BoolOrNil,
    String,
}

impl Kind {
    fn ty(self) -> Ty {
        match self {
            Kind::Not => Ty::Logic(Logic::Not),
            Kind::IsNil => Ty::Logic(Logic::ReceiverIsNil),
            Kind::IsClass => Ty::Logic(Logic::ReceiverIsArg),
            Kind::Bool => Ty::Boolean,
            Kind::BoolOrNil => Ty::union(vec![Ty::Boolean, Ty::Nil]),
            Kind::String => builtin::STRING.instance_type(vec![]),
        }
    }
}

static ANSWERS: RwLock<Vec<Answer>> = RwLock::new(Vec::new());

/// Reads the flag's value: `NAME:ARGUMENTS:KIND`, separated by commas. `not`, `nil`, and `class` are
/// the bools the checker narrows on, as those of `!`, `nil?`, and `is_a?`; `bool?` is a bool or nil.
pub fn parse(text: &str) -> Option<Vec<Answer>> {
    text.split(',')
        .map(|item| {
            let mut parts = item.rsplitn(3, ':');
            let gives = match parts.next()? {
                "not" => Kind::Not,
                "nil" => Kind::IsNil,
                "class" => Kind::IsClass,
                "bool" => Kind::Bool,
                "bool?" => Kind::BoolOrNil,
                "string" => Kind::String,
                _ => return None,
            };
            let arguments = parts.next()?.parse().ok()?;
            let name = parts.next().filter(|name| !name.is_empty())?.to_owned();
            Some(Answer {
                name,
                arguments,
                gives,
            })
        })
        .collect()
}

/// Sets the methods of one run.
pub(crate) fn set(answers: &[Answer]) {
    *ANSWERS.write().unwrap() = answers.to_vec();
}

/// What a call on an untyped value gives, where the run names its method and the call has the plain
/// form: no `&.`, which gives nil too, no block, and no argument that stands for several.
pub(crate) fn given(node: &Node) -> Option<Ty> {
    let answers = ANSWERS.read().unwrap();
    if answers.is_empty() || node.ty != "send" {
        return None;
    }
    let name = node.children.get(1).and_then(Value::sym)?;
    let arguments = node.children.get(2..).unwrap_or_default();
    if arguments
        .iter()
        .filter_map(Value::node)
        .any(|a| matches!(a.ty, "splat" | "block_pass" | "kwargs" | "forwarded_args"))
    {
        return None;
    }
    answers
        .iter()
        .find(|a| a.name == name && a.arguments == arguments.len())
        .map(|a| a.gives.ty())
}
