//! `Steep::AST::Annotation`: the `@type ...`, `@dynamic`, and `@implements` comments a Ruby file
//! carries, as Steep reads them (`AnnotationParser`), groups them per node (`Collection`), and
//! the `steep:ignore` comments (`AST::Ignore`).
//!
//! The boundary: values and their parsing. Which node an annotation belongs to is `Source`'s
//! (`crate::ruby::source`); what an annotation means for type checking is the checker's.

pub mod collection;
pub mod dump;
pub mod ignore;
pub mod parser;
pub mod pattern;
pub mod rbs_text;

use crate::rbs::ast::TypeName;
use crate::ruby::ast::Range;
use crate::types::{MethodType, Ty};

pub use collection::Collection;
pub use parser::{AnnotationParser, SyntaxError};

/// `Annotation::Dynamic::Name#kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicKind {
    Instance,
    Module,
    ModuleInstance,
}

/// `Annotation::Dynamic::Name`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DynamicName {
    pub name: String,
    pub kind: DynamicKind,
}

impl DynamicName {
    pub fn instance_method(&self) -> bool {
        matches!(
            self.kind,
            DynamicKind::Instance | DynamicKind::ModuleInstance
        )
    }

    pub fn module_method(&self) -> bool {
        matches!(self.kind, DynamicKind::Module | DynamicKind::ModuleInstance)
    }
}

/// `Annotation::Implements::Module`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImplementsModule {
    pub name: TypeName,
    pub args: Vec<String>,
}

/// The kind of an annotation and what it holds. Types are as the factory builds them from the
/// written text, before `Collection` resolves their names.
#[derive(Clone, Debug, PartialEq)]
pub enum AnnotationKind {
    VarType { name: String, ty: Ty },
    MethodType { name: String, ty: Box<MethodType> },
    ConstType { name: TypeName, ty: Ty },
    IvarType { name: String, ty: Ty },
    ReturnType(Ty),
    BlockType(Ty),
    SelfType(Ty),
    InstanceType(Ty),
    ModuleType(Ty),
    BreakType(Ty),
    Implements(ImplementsModule),
    Dynamic(Vec<DynamicName>),
}

impl AnnotationKind {
    /// The Ruby class name, `VarType` and so on.
    pub fn class_name(&self) -> &'static str {
        match self {
            AnnotationKind::VarType { .. } => "VarType",
            AnnotationKind::MethodType { .. } => "MethodType",
            AnnotationKind::ConstType { .. } => "ConstType",
            AnnotationKind::IvarType { .. } => "IvarType",
            AnnotationKind::ReturnType(_) => "ReturnType",
            AnnotationKind::BlockType(_) => "BlockType",
            AnnotationKind::SelfType(_) => "SelfType",
            AnnotationKind::InstanceType(_) => "InstanceType",
            AnnotationKind::ModuleType(_) => "ModuleType",
            AnnotationKind::BreakType(_) => "BreakType",
            AnnotationKind::Implements(_) => "Implements",
            AnnotationKind::Dynamic(_) => "Dynamic",
        }
    }
}

/// One annotation, with the range of its comment text (after `#` and the spaces around it) and
/// the line that range starts on, which decides the node it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub kind: AnnotationKind,
    pub location: Range,
    /// `location.start_line`, 1-based.
    pub line: usize,
}
