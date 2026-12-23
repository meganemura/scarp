//! Steep's `InstanceMethodName` and `SingletonMethodName` (`method_name.rb`):
//! a method named by the type that declares it, which call records,
//! method contexts, and diagnostics carry.
//!
//! The boundary: a name only. Looking the method up is the definition
//! builder's business.

use std::fmt;

use crate::rbs::ast::TypeName;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MethodName {
    /// `InstanceMethodName`, printed `T#m`.
    Instance {
        type_name: TypeName,
        method_name: String,
    },
    /// `SingletonMethodName`, printed `T.m`.
    Singleton {
        type_name: TypeName,
        method_name: String,
    },
}

impl MethodName {
    pub fn type_name(&self) -> &TypeName {
        match self {
            MethodName::Instance { type_name, .. } | MethodName::Singleton { type_name, .. } => {
                type_name
            }
        }
    }

    pub fn method_name(&self) -> &str {
        match self {
            MethodName::Instance { method_name, .. }
            | MethodName::Singleton { method_name, .. } => method_name,
        }
    }

    /// `relative`: the same method with `type_name.relative!`.
    pub fn relative(&self) -> MethodName {
        let rel = |t: &TypeName| {
            crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
                absolute: false,
                ..(**t).clone()
            })
        };
        match self {
            MethodName::Instance {
                type_name,
                method_name,
            } => MethodName::Instance {
                type_name: rel(type_name),
                method_name: method_name.clone(),
            },
            MethodName::Singleton {
                type_name,
                method_name,
            } => MethodName::Singleton {
                type_name: rel(type_name),
                method_name: method_name.clone(),
            },
        }
    }

    /// `MethodName(string)`: `T#m` or `T.m`, split at the first `#`, or
    /// failing that at the first `.`. `None` where Steep raises.
    pub fn parse(s: &str) -> Option<MethodName> {
        if let Some((t, m)) = s.split_once('#') {
            Some(MethodName::Instance {
                type_name: crate::rbs::ast::TypeName::parse(t),
                method_name: m.to_string(),
            })
        } else if let Some((t, m)) = s.split_once('.') {
            Some(MethodName::Singleton {
                type_name: crate::rbs::ast::TypeName::parse(t),
                method_name: m.to_string(),
            })
        } else {
            None
        }
    }
}

impl fmt::Display for MethodName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MethodName::Instance {
                type_name,
                method_name,
            } => write!(f, "{}#{}", type_name.to_s(), method_name),
            MethodName::Singleton {
                type_name,
                method_name,
            } => write!(f, "{}.{}", type_name.to_s(), method_name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_both_kinds() {
        assert_eq!(
            MethodName::parse("::Foo::Bar#baz").unwrap().to_string(),
            "::Foo::Bar#baz"
        );
        assert_eq!(MethodName::parse("Foo.new").unwrap().to_string(), "Foo.new");
        assert_eq!(
            MethodName::parse("::Foo#==")
                .unwrap()
                .relative()
                .to_string(),
            "Foo#=="
        );
        assert!(MethodName::parse("Foo").is_none());
    }
}
