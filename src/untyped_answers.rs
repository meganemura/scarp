//! What a call on an untyped value gives, for a tool that knows what every body that may answer the
//! name gives.
//!
//! Steep types a call on untyped as untyped, and Scarp follows it. A tool that has read each body of
//! `present?` that a program holds knows more: whichever of them answers `x.present?`, the value is
//! true or false. With `FLAG` it hands the names over, each with a type, and a call by such a name on
//! an untyped receiver has that type. The document keeps the call among the untyped ones, since
//! which body answers it is still not known, and gives the type as its return type.
//!
//! A block with a `break` ends the call with a value that no body of the name gives, so such a call
//! stays untyped.
//!
//! The flag changes what `scarp check` reports, so a tool asks for it only on a run whose types it
//! reads. Scarp takes the names as they are given and checks none of them.

use crate::ruby::ast::{Node, Value};
use crate::types::Ty;
use crate::types::builtin::{INTEGER, STRING};
use std::collections::HashMap;
use std::sync::RwLock;

/// The flag of `scarp check` that takes the names: `--untyped-answers=present?:bool,to_s:String`.
pub const FLAG: &str = "--untyped-answers=";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Bool,
    BoolOrNil,
    String,
    Integer,
}

/// The names of a run with what each gives.
pub type Answers = HashMap<String, Answer>;

static ANSWERS: RwLock<Option<Answers>> = RwLock::new(None);

/// Reads the value of the flag. `None` where a part of it is no `NAME:TYPE` with a type known here.
pub fn parse(text: &str) -> Option<Answers> {
    text.split(',')
        .map(|part| {
            let (name, ty) = part.rsplit_once(':')?;
            let answer = match ty {
                "bool" => Answer::Bool,
                "bool?" => Answer::BoolOrNil,
                "String" => Answer::String,
                "Integer" => Answer::Integer,
                _ => return None,
            };
            (!name.is_empty()).then(|| (name.to_owned(), answer))
        })
        .collect()
}

/// Sets the names for one run.
pub(crate) fn enable(answers: &Answers) {
    *ANSWERS.write().unwrap() = (!answers.is_empty()).then(|| answers.clone());
}

/// What a call of `name` on an untyped receiver gives, where the run says so.
pub(crate) fn of(name: &str, call: &Node) -> Option<Ty> {
    let answer = *ANSWERS.read().unwrap().as_ref()?.get(name)?;
    let block = matches!(call.ty, "block" | "numblock" | "itblock");
    if block
        && call
            .children
            .last()
            .and_then(Value::node)
            .is_some_and(breaks)
    {
        return None;
    }
    Some(match answer {
        Answer::Bool => Ty::Boolean,
        Answer::BoolOrNil => Ty::union(vec![Ty::Boolean, Ty::Nil]),
        Answer::String => STRING.instance_type(vec![]),
        Answer::Integer => INTEGER.instance_type(vec![]),
    })
}

/// Whether a node holds a `break`. One that leaves a loop inside it counts too, which only leaves a
/// call untyped.
fn breaks(node: &Node) -> bool {
    node.ty == "break" || node.children.iter().filter_map(Value::node).any(breaks)
}
