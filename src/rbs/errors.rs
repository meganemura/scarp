//! The errors the rbs gem 4.3.0 raises while it builds an environment and
//! its definitions (`errors.rb`), as values with the same data. Steep turns
//! them into `RBS::*` diagnostics; `message` writes the gem's own text.

use super::ast::{Loc, Type, TypeName, TypeParam, Variance};
use super::definition::Ancestor;
use super::env::{Environment, FileId};
use super::types;

/// A range in one loaded file: `Loc` carries its file.
pub type Location = Loc;

/// `Location#to_s` with the file's base name: `name:line:col...line:col`.
pub fn location_to_s(l: &Location, env: &Environment) -> String {
    format_location(l, env, false)
}

fn format_location(l: &Location, env: &Environment, full_path: bool) -> String {
    let f = env.file(l.file as FileId);
    let idx = f.line_index();
    let (sl, sc) = idx.line_col(l.start);
    let (el, ec) = idx.line_col(l.end);
    let name = if full_path {
        f.path.as_os_str()
    } else {
        f.path.file_name().unwrap_or_default()
    };
    let name = name.to_string_lossy();
    format!("{name}:{sl}:{sc}...{el}:{ec}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixinKind {
    Include,
    Extend,
    Prepend,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodKind {
    Instance,
    Singleton,
}

#[derive(Clone, Debug)]
pub enum RbsError {
    DuplicatedDeclaration {
        name: String,
        /// The new declaration first, then the ones already there.
        decls: Vec<Location>,
    },
    GenericParameterMismatch {
        name: TypeName,
        location: Location,
    },
    InvalidTypeApplication {
        type_name: TypeName,
        args: Vec<Type>,
        params: Vec<TypeParam>,
        location: Option<Location>,
    },
    RecursiveAncestor {
        ancestors: Vec<Ancestor>,
        location: Location,
    },
    NoTypeFound {
        type_name: TypeName,
        location: Option<Location>,
    },
    NoSuperclassFound {
        type_name: TypeName,
        location: Location,
    },
    InheritModule {
        super_name: TypeName,
        super_args: Vec<Type>,
        location: Location,
    },
    NoSelfTypeFound {
        type_name: TypeName,
        location: Location,
    },
    NoMixinFound {
        type_name: TypeName,
        location: Location,
    },
    DuplicatedMethodDefinition {
        self_type: Type,
        method_name: String,
        members: Vec<Location>,
    },
    DuplicatedInterfaceMethodDefinition {
        self_type: Type,
        method_name: String,
        location: Location,
    },
    InstanceVariableDuplication {
        type_name: TypeName,
        variable_name: String,
        location: Location,
    },
    ClassInstanceVariableDuplication {
        type_name: TypeName,
        variable_name: String,
        location: Location,
    },
    UnknownMethodAlias {
        type_name: TypeName,
        original_name: String,
        aliased_name: String,
        location: Location,
    },
    SuperclassMismatch {
        name: TypeName,
        /// The entry's primary declaration.
        location: Location,
    },
    InvalidOverloadMethod {
        type_name: TypeName,
        method_name: String,
        kind: MethodKind,
        members: Vec<Location>,
    },
    InvalidVarianceAnnotation {
        type_name: TypeName,
        // Boxed: a type parameter is the largest payload of any error by far.
        param: Box<TypeParam>,
        location: Option<Location>,
    },
    RecursiveAliasDefinition {
        self_type: Type,
        /// Each method of the cycle, with the location of its alias member.
        defs: Vec<(String, Option<Location>)>,
    },
    MixinClass {
        type_name: TypeName,
        kind: MixinKind,
        member_name: TypeName,
        location: Location,
    },
    /// The errors of `RBS::Validator`, which only a validation raises.
    RecursiveTypeAlias {
        alias_names: Vec<TypeName>,
        location: Location,
    },
    NonregularTypeAlias {
        /// The alias as the regularity check met it, and the application
        /// that is not regular.
        type_name: TypeName,
        nonregular_type: Type,
        location: Location,
    },
    CyclicTypeParameterBound {
        type_name: TypeName,
        method_name: Option<String>,
        params: Vec<TypeParam>,
        location: Option<Location>,
    },
    InconsistentClassModuleAlias {
        new_name: TypeName,
        old_name: TypeName,
        /// A `module ... = ...` declaration; a class alias otherwise.
        module_alias: bool,
        location: Location,
        old_name_loc: Location,
    },
    CyclicClassAliasDefinition {
        new_name: TypeName,
        old_name: TypeName,
        module_alias: bool,
        location: Location,
        new_name_loc: Location,
        old_name_loc: Location,
    },
    /// A plain `raise` in the gem: a state the gem does not expect.
    Runtime(String),
    /// The gem recurses without end on a cyclic superclass chain of
    /// singletons and dies with `SystemStackError`; scarp stops at a depth.
    StackOverflow,
}

impl RbsError {
    /// The gem's class name for the error.
    pub fn class_name(&self) -> &'static str {
        use RbsError::*;
        match self {
            DuplicatedDeclaration { .. } => "RBS::DuplicatedDeclarationError",
            GenericParameterMismatch { .. } => "RBS::GenericParameterMismatchError",
            InvalidTypeApplication { .. } => "RBS::InvalidTypeApplicationError",
            RecursiveAncestor { .. } => "RBS::RecursiveAncestorError",
            NoTypeFound { .. } => "RBS::NoTypeFoundError",
            NoSuperclassFound { .. } => "RBS::NoSuperclassFoundError",
            InheritModule { .. } => "RBS::InheritModuleError",
            NoSelfTypeFound { .. } => "RBS::NoSelfTypeFoundError",
            NoMixinFound { .. } => "RBS::NoMixinFoundError",
            DuplicatedMethodDefinition { .. } => "RBS::DuplicatedMethodDefinitionError",
            DuplicatedInterfaceMethodDefinition { .. } => {
                "RBS::DuplicatedInterfaceMethodDefinitionError"
            }
            InstanceVariableDuplication { .. } => "RBS::InstanceVariableDuplicationError",
            ClassInstanceVariableDuplication { .. } => "RBS::ClassInstanceVariableDuplicationError",
            UnknownMethodAlias { .. } => "RBS::UnknownMethodAliasError",
            SuperclassMismatch { .. } => "RBS::SuperclassMismatchError",
            InvalidOverloadMethod { .. } => "RBS::InvalidOverloadMethodError",
            InvalidVarianceAnnotation { .. } => "RBS::InvalidVarianceAnnotationError",
            RecursiveAliasDefinition { .. } => "RBS::RecursiveAliasDefinitionError",
            MixinClass { .. } => "RBS::MixinClassError",
            RecursiveTypeAlias { .. } => "RBS::RecursiveTypeAliasError",
            NonregularTypeAlias { .. } => "RBS::NonregularTypeAliasError",
            CyclicTypeParameterBound { .. } => "RBS::CyclicTypeParameterBound",
            InconsistentClassModuleAlias { .. } => "RBS::InconsistentClassModuleAliasError",
            CyclicClassAliasDefinition { .. } => "RBS::CyclicClassAliasDefinitionError",
            Runtime(_) => "RuntimeError",
            StackOverflow => "SystemStackError",
        }
    }

    /// Whether the gem's class descends from `RBS::BaseError`, which Steep rescues.
    pub fn is_rbs_error(&self) -> bool {
        !matches!(self, RbsError::Runtime(_) | RbsError::StackOverflow)
    }

    /// The error's `location`, where the gem's class has one.
    pub fn location(&self) -> Option<Location> {
        use RbsError::*;
        match self {
            DuplicatedDeclaration { .. } | GenericParameterMismatch { .. } => None,
            SuperclassMismatch { .. } => None,
            InvalidTypeApplication { location, .. }
            | NoTypeFound { location, .. }
            | InvalidVarianceAnnotation { location, .. }
            | CyclicTypeParameterBound { location, .. } => *location,
            RecursiveTypeAlias { location, .. }
            | NonregularTypeAlias { location, .. }
            | InconsistentClassModuleAlias { location, .. }
            | CyclicClassAliasDefinition { location, .. } => Some(*location),
            RecursiveAncestor { location, .. }
            | NoSuperclassFound { location, .. }
            | InheritModule { location, .. }
            | NoSelfTypeFound { location, .. }
            | NoMixinFound { location, .. }
            | DuplicatedInterfaceMethodDefinition { location, .. }
            | InstanceVariableDuplication { location, .. }
            | ClassInstanceVariableDuplication { location, .. }
            | UnknownMethodAlias { location, .. }
            | MixinClass { location, .. } => Some(*location),
            DuplicatedMethodDefinition { members, .. } | InvalidOverloadMethod { members, .. } => {
                members.first().copied()
            }
            RecursiveAliasDefinition { defs, .. } => defs.first().and_then(|d| d.1),
            Runtime(_) | StackOverflow => None,
        }
    }

    /// The gem's message, with each file written by its base name.
    pub fn message(&self, env: &Environment) -> String {
        self.format_message(env, false)
    }

    /// Steep prints the loaded path at every location, including subsequent
    /// declarations in a duplicated method error.
    pub(crate) fn message_with_paths(&self, env: &Environment) -> String {
        self.format_message(env, true)
    }

    fn format_message(&self, env: &Environment, full_path: bool) -> String {
        use RbsError::*;
        let location_to_s = |l: &Location, env: &Environment| format_location(l, env, full_path);
        let loc_s = |l: &Option<Location>, env: &Environment| match l {
            Some(l) => location_to_s(l, env),
            None => "*:*:*...*:*".to_string(),
        };
        let ts = |t: &[Type]| {
            t.iter()
                .map(|t| types::type_to_s(t, 0))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let qualified = |t: &Type, m: &str| {
            let (name, sep) = match &t.kind {
                super::ast::TypeKind::ClassSingleton { name, .. } => (name, "."),
                super::ast::TypeKind::ClassInstance { name, .. }
                | super::ast::TypeKind::Interface { name, .. } => (name, "#"),
                _ => unreachable!("a definition's self type"),
            };
            format!("{name}{sep}{m}")
        };
        match self {
            DuplicatedDeclaration { name, decls } => format!(
                "{}: Duplicated declaration: {name}",
                decls
                    .last()
                    .map(|l| location_to_s(l, env))
                    .unwrap_or_default()
            ),
            GenericParameterMismatch { name, location } => {
                format!(
                    "{}: Generic parameters mismatch: {name}",
                    location_to_s(location, env)
                )
            }
            InvalidTypeApplication {
                type_name,
                args,
                params,
                location,
            } => format!(
                "{}: {type_name} expects parameters [{}], but given args [{}]",
                loc_s(location, env),
                params
                    .iter()
                    .map(types::type_param_to_s)
                    .collect::<Vec<_>>()
                    .join(", "),
                ts(args)
            ),
            RecursiveAncestor {
                ancestors,
                location,
            } => format!(
                "{}: Detected recursive ancestors: {}",
                location_to_s(location, env),
                ancestors
                    .iter()
                    .map(|a| match a {
                        Ancestor::Singleton { name, .. } => format!("singleton({name})"),
                        Ancestor::Instance { name, args, .. } if args.is_empty() => name.to_s(),
                        Ancestor::Instance { name, args, .. } => format!("{name}[{}]", ts(args)),
                    })
                    .collect::<Vec<_>>()
                    .join(" < ")
            ),
            NoTypeFound {
                type_name,
                location,
            } => format!("{}: Could not find {type_name}", loc_s(location, env)),
            NoSuperclassFound {
                type_name,
                location,
            } => format!(
                "{}: Could not find super class: {type_name}",
                location_to_s(location, env)
            ),
            InheritModule {
                super_name,
                location,
                ..
            } => format!(
                "{}: Cannot inherit a module: {super_name}",
                location_to_s(location, env)
            ),
            NoSelfTypeFound {
                type_name,
                location,
            } => format!(
                "{}: Could not find self type: {type_name}",
                location_to_s(location, env)
            ),
            NoMixinFound {
                type_name,
                location,
            } => format!(
                "{}: Could not find mixin: {type_name}",
                location_to_s(location, env)
            ),
            DuplicatedMethodDefinition {
                self_type,
                method_name,
                members,
            } => {
                let mut m = format!(
                    "{}: {} has duplicated definitions",
                    location_to_s(&members[0], env),
                    qualified(self_type, method_name)
                );
                if members.len() > 1 {
                    m.push_str(&format!(
                        " in {}",
                        members[1..]
                            .iter()
                            .map(|l| location_to_s(l, env))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                m
            }
            DuplicatedInterfaceMethodDefinition {
                self_type,
                method_name,
                location,
            } => format!(
                "{}: Duplicated method definition: {}",
                location_to_s(location, env),
                qualified(self_type, method_name)
            ),
            InstanceVariableDuplication {
                type_name,
                variable_name,
                location,
            } => format!(
                "{}: Duplicated instance variable name `{variable_name}` in `{type_name}`",
                location_to_s(location, env)
            ),
            ClassInstanceVariableDuplication {
                type_name,
                variable_name,
                location,
            } => format!(
                "{}: Duplicated class instance variable name `{variable_name}` in `{type_name}`",
                location_to_s(location, env)
            ),
            UnknownMethodAlias {
                type_name,
                original_name,
                aliased_name,
                location,
            } => format!(
                "{}: Unknown method alias name: {original_name} => {aliased_name} ({type_name})",
                location_to_s(location, env)
            ),
            SuperclassMismatch { name, location } => {
                format!(
                    "{}: Superclass mismatch: {name}",
                    location_to_s(location, env)
                )
            }
            InvalidOverloadMethod {
                type_name,
                method_name,
                kind,
                members,
            } => format!(
                "{}: Invalid method overloading: {type_name}{}{method_name}",
                location_to_s(&members[0], env),
                match kind {
                    MethodKind::Instance => "#",
                    MethodKind::Singleton => ".",
                }
            ),
            InvalidVarianceAnnotation {
                param, location, ..
            } => format!(
                "{}: Type parameter variance error: {} is {} but used as incompatible variance",
                loc_s(location, env),
                param.name,
                match param.variance {
                    Variance::Invariant => "invariant",
                    Variance::Covariant => "covariant",
                    Variance::Contravariant => "contravariant",
                }
            ),
            RecursiveAliasDefinition { self_type, defs } => format!(
                "{}: Recursive aliases in {}: {}",
                loc_s(&defs.first().and_then(|d| d.1), env),
                types::type_to_s(self_type, 0),
                defs.iter()
                    .map(|d| d.0.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            MixinClass {
                type_name,
                kind,
                member_name,
                location,
            } => format!(
                "{}: Cannot {} a class `{member_name}` in the definition of `{type_name}`",
                location_to_s(location, env),
                match kind {
                    MixinKind::Include => "include",
                    MixinKind::Extend => "extend",
                    MixinKind::Prepend => "prepend",
                }
            ),
            RecursiveTypeAlias {
                alias_names,
                location,
            } => format!(
                "{}: Recursive type alias definition found for: {}",
                location_to_s(location, env),
                alias_names
                    .iter()
                    .map(|n| n.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            NonregularTypeAlias {
                type_name,
                nonregular_type,
                location,
            } => format!(
                "{}: Nonregular generic type alias is prohibited: {type_name}, {}",
                location_to_s(location, env),
                types::type_to_s(nonregular_type, 0)
            ),
            CyclicTypeParameterBound { location, .. } => format!(
                "{}: Cyclic type parameter bound is prohibited",
                loc_s(location, env)
            ),
            InconsistentClassModuleAlias {
                new_name,
                old_name,
                module_alias,
                old_name_loc,
                ..
            } => {
                let (expected, actual) = if *module_alias {
                    ("module", "class")
                } else {
                    ("class", "module")
                };
                format!(
                    "{}: A {expected} `{new_name}` cannot be an alias of a {actual} `{old_name}`",
                    location_to_s(old_name_loc, env)
                )
            }
            CyclicClassAliasDefinition {
                new_name,
                old_name_loc,
                ..
            } => format!(
                "{}: A {new_name} is a cyclic definition",
                location_to_s(old_name_loc, env)
            ),
            Runtime(m) => m.clone(),
            StackOverflow => "stack level too deep".to_string(),
        }
    }
}
