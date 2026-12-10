//! `Subtyping::Relation`: a pair of a subtype and a supertype, of types,
//! shapes, methods, functions, parameters, or blocks.
//!
//! The boundary: a value. A result keeps its relation as an `Operand`
//! pair, because one failure path mixes the kinds, and Steep prints each.

use std::fmt;

use crate::types::{Block, Entry, Function, MethodType, Params, Shape, Ty};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Relation<T> {
    pub sub_type: T,
    pub super_type: T,
}

impl<T: Clone> Relation<T> {
    pub fn new(sub_type: T, super_type: T) -> Relation<T> {
        Relation {
            sub_type,
            super_type,
        }
    }

    pub fn flip(&self) -> Relation<T> {
        Relation {
            sub_type: self.super_type.clone(),
            super_type: self.sub_type.clone(),
        }
    }

    pub fn map<U>(&self, mut f: impl FnMut(&T) -> U) -> Relation<U> {
        let sub_type = f(&self.sub_type);
        Relation {
            sub_type,
            super_type: f(&self.super_type),
        }
    }
}

/// One side of a relation, whatever its kind.
#[derive(Clone, Debug)]
pub enum Operand {
    Type(Ty),
    Shape(Box<Shape>),
    Entry(Box<Entry>),
    MethodType(Box<MethodType>),
    Function(Box<Function>),
    Params(Box<Params>),
    Block(Option<Box<Block>>),
    /// A side Steep fills with `nil` (an upper bound that is not there).
    Nil,
}

impl fmt::Display for Operand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Operand::Type(t) => t.fmt(f),
            Operand::Shape(s) => s.fmt(f),
            Operand::Entry(e) => e.fmt(f),
            Operand::MethodType(m) => m.fmt(f),
            Operand::Function(x) => x.fmt(f),
            Operand::Params(p) => p.fmt(f),
            Operand::Block(Some(b)) => b.fmt(f),
            Operand::Block(None) | Operand::Nil => Ok(()),
        }
    }
}

pub trait IntoOperand {
    fn operand(&self) -> Operand;
}

impl IntoOperand for Ty {
    fn operand(&self) -> Operand {
        Operand::Type(self.clone())
    }
}

impl IntoOperand for Shape {
    fn operand(&self) -> Operand {
        Operand::Shape(Box::new(self.clone()))
    }
}

impl IntoOperand for Entry {
    fn operand(&self) -> Operand {
        Operand::Entry(Box::new(self.clone()))
    }
}

impl IntoOperand for MethodType {
    fn operand(&self) -> Operand {
        Operand::MethodType(Box::new(self.clone()))
    }
}

impl IntoOperand for Function {
    fn operand(&self) -> Operand {
        Operand::Function(Box::new(self.clone()))
    }
}

impl IntoOperand for Params {
    fn operand(&self) -> Operand {
        Operand::Params(Box::new(self.clone()))
    }
}

impl IntoOperand for Option<Block> {
    fn operand(&self) -> Operand {
        Operand::Block(self.clone().map(Box::new))
    }
}

impl IntoOperand for Block {
    fn operand(&self) -> Operand {
        Operand::Block(Some(Box::new(self.clone())))
    }
}

impl IntoOperand for Operand {
    fn operand(&self) -> Operand {
        self.clone()
    }
}

impl<T: IntoOperand> Relation<T> {
    /// The relation as a result keeps it.
    pub fn any(&self) -> Relation<Operand> {
        Relation {
            sub_type: self.sub_type.operand(),
            super_type: self.super_type.operand(),
        }
    }
}

impl<T: fmt::Display> fmt::Display for Relation<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} <: {}", self.sub_type, self.super_type)
    }
}
