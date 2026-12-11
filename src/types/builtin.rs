//! `Steep::AST::Builtin`: the core classes Steep names by itself.
//!
//! The boundary: names and arities only; whether the classes exist is the
//! environment's business.

use super::ty::{NameKind, Ty};
use crate::rbs::ast::TypeName;

#[derive(Clone, Copy, Debug)]
pub struct Builtin {
    pub name: &'static str,
    pub arity: usize,
}

pub const OBJECT: Builtin = Builtin {
    name: "Object",
    arity: 0,
};
pub const BASIC_OBJECT: Builtin = Builtin {
    name: "BasicObject",
    arity: 0,
};
pub const ARRAY: Builtin = Builtin {
    name: "Array",
    arity: 1,
};
pub const RANGE: Builtin = Builtin {
    name: "Range",
    arity: 1,
};
pub const HASH: Builtin = Builtin {
    name: "Hash",
    arity: 2,
};
pub const MODULE: Builtin = Builtin {
    name: "Module",
    arity: 0,
};
pub const CLASS: Builtin = Builtin {
    name: "Class",
    arity: 0,
};
pub const INTEGER: Builtin = Builtin {
    name: "Integer",
    arity: 0,
};
pub const FLOAT: Builtin = Builtin {
    name: "Float",
    arity: 0,
};
pub const STRING: Builtin = Builtin {
    name: "String",
    arity: 0,
};
pub const SYMBOL: Builtin = Builtin {
    name: "Symbol",
    arity: 0,
};
pub const TRUE_CLASS: Builtin = Builtin {
    name: "TrueClass",
    arity: 0,
};
pub const FALSE_CLASS: Builtin = Builtin {
    name: "FalseClass",
    arity: 0,
};
pub const REGEXP: Builtin = Builtin {
    name: "Regexp",
    arity: 0,
};
pub const NIL_CLASS: Builtin = Builtin {
    name: "NilClass",
    arity: 0,
};
pub const PROC: Builtin = Builtin {
    name: "Proc",
    arity: 0,
};
pub const KERNEL: Builtin = Builtin {
    name: "Kernel",
    arity: 0,
};
pub const METHOD: Builtin = Builtin {
    name: "Method",
    arity: 0,
};

impl Builtin {
    pub fn module_name(&self) -> TypeName {
        crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
            absolute: true,
            path: vec![],
            name: self.name.to_string(),
        })
    }

    /// Panics on a wrong argument count, where Steep raises.
    pub fn instance_type(&self, args: Vec<Ty>) -> Ty {
        assert_eq!(
            self.arity,
            args.len(),
            "Malformed instance type: name=::{}",
            self.name
        );
        Ty::instance(self.module_name(), args)
    }

    pub fn module_type(&self) -> Ty {
        Ty::singleton(self.module_name())
    }

    /// `instance_type?`: the type, when it is an instance of this class
    /// with as many arguments as the class takes.
    pub fn instance_type_of<'a>(&self, ty: &'a Ty) -> Option<&'a Ty> {
        match ty {
            Ty::Name {
                kind: NameKind::Instance,
                name,
                args,
            } if *name == self.module_name() && args.len() == self.arity => Some(ty),
            _ => None,
        }
    }

    pub fn module_type_of<'a>(&self, ty: &'a Ty) -> Option<&'a Ty> {
        match ty {
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } if *name == self.module_name() => Some(ty),
            _ => None,
        }
    }
}

pub fn true_type() -> Ty {
    Ty::Literal(super::ty::Lit::Bool(true))
}

pub fn false_type() -> Ty {
    Ty::Literal(super::ty::Lit::Bool(false))
}
