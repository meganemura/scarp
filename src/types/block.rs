//! `Steep::Interface::Block`: the block a method or a proc takes.
//!
//! The boundary: a value; checking two blocks is the subtyping check's.

use std::fmt;

use super::function::Function;
use super::substitution::Substitution;
use super::ty::{FreeVars, Proc, Ty};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Block {
    pub ty: Function,
    pub optional: bool,
    pub self_type: Option<Ty>,
}

impl Block {
    pub fn required(&self) -> bool {
        !self.optional
    }

    pub fn to_optional(&self) -> Block {
        Block {
            optional: true,
            ..self.clone()
        }
    }

    pub fn closed(&self) -> bool {
        self.ty.closed()
    }

    pub fn subst(&self, s: &Substitution) -> Block {
        Block {
            ty: self.ty.subst(s),
            optional: self.optional,
            self_type: self.self_type.as_ref().map(|t| t.subst(s)),
        }
    }

    pub fn free_variables(&self) -> FreeVars {
        let mut set = self.ty.free_variables();
        if let Some(t) = &self.self_type {
            t.collect_free_variables(&mut set);
        }
        set
    }

    pub fn map_type(&self, f: &mut dyn FnMut(&Ty) -> Ty) -> Block {
        Block {
            ty: self.ty.map_type(f),
            // Steep calls `map_type` on the self type here, which maps its
            // children, not the self type itself.
            self_type: self.self_type.as_ref().map(|t| t.map_type(f)),
            optional: self.optional,
        }
    }

    pub fn to_proc_type(&self) -> Ty {
        let proc = Ty::Proc(Box::new(Proc {
            ty: self.ty.clone(),
            block: None,
            self_type: self.self_type.clone(),
        }));
        if self.optional {
            Ty::optional(proc)
        } else {
            proc
        }
    }

    /// `+`: the block of an overload that takes either block.
    pub fn overload(&self, other: &Block) -> Block {
        let params = match (&self.ty.params, &other.ty.params) {
            (Some(a), Some(b)) => Some(a.overload(b)),
            _ => None,
        };
        let self_types: Vec<Ty> = [&self.self_type, &other.self_type]
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        Block {
            ty: Function::new(
                params,
                Ty::union(vec![
                    self.ty.return_type.clone(),
                    other.ty.return_type.clone(),
                ]),
            ),
            optional: self.optional || other.optional,
            self_type: if self_types.is_empty() {
                None
            } else {
                Some(Ty::union(self_types))
            },
        }
    }
}

impl fmt::Display for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let binding = match &self.self_type {
            Some(t) => format!("[self: {t}] "),
            None => String::new(),
        };
        let params = self
            .ty
            .params
            .as_ref()
            .map(|p| p.to_string())
            .unwrap_or_default();
        let q = if self.optional { "?" } else { "" };
        write!(f, "{q}{{ {params} {binding}-> {} }}", self.ty.return_type)
    }
}
