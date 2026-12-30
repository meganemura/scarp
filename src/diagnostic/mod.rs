//! A diagnostic as `steep check` reports it, and how a target's configuration decides whether a
//! Ruby diagnostic is reported and at which severity.

pub mod debug;
pub mod presets;
pub mod result_printer;
pub mod ruby;
pub mod signature;

/// LSP severities, in LSP order: a smaller number is more severe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Error = 1,
    Warning = 2,
    Information = 3,
    Hint = 4,
}

impl Level {
    /// The name Steep writes in `--save-expectations` YAML.
    pub fn expectation_name(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warning => "WARNING",
            Level::Information => "INFORMATION",
            Level::Hint => "HINT",
        }
    }

    pub fn from_symbol(name: &str) -> Option<Level> {
        match name {
            "error" => Some(Level::Error),
            "warning" => Some(Level::Warning),
            "information" => Some(Level::Information),
            "hint" => Some(Level::Hint),
            _ => None,
        }
    }
}

/// A position as Steep reports it: zero-based line, and character in code points (Steep does
/// not convert to the UTF-16 units LSP specifies).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Diagnostic {
    pub start: Position,
    pub end: Position,
    pub severity: Level,
    pub message: String,
    /// `Ruby::NoMethod`, `RBS::DuplicatedMethodDefinition`, and so on.
    pub code: String,
    /// What `scarp check --format=json` reports of a Ruby diagnostic beyond its message.
    pub facts: Option<Box<crate::json_output::DiagnosticFacts>>,
}

/// The Ruby diagnostics configuration of a target: a severity, or none to hide it, per
/// diagnostic name (`NoMethod`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RubyConfig {
    levels: Vec<(&'static str, Option<Level>)>,
}

impl RubyConfig {
    pub fn preset(name: &str) -> Option<RubyConfig> {
        let column = presets::PRESETS.iter().position(|p| *p == name)?;
        Some(RubyConfig {
            levels: presets::TABLE
                .iter()
                .map(|(n, row)| (*n, row[column]))
                .collect(),
        })
    }

    pub fn default_preset() -> RubyConfig {
        RubyConfig::preset("default").expect("the default preset exists")
    }

    /// A hash with no entry, which `merge!` and `[]=` fill: the configuration of a group
    /// that names only some diagnostics.
    pub fn empty() -> RubyConfig {
        RubyConfig { levels: Vec::new() }
    }

    /// Sets one diagnostic's severity, adding its entry when the hash has none; false when
    /// no Ruby diagnostic has that name.
    pub fn set(&mut self, name: &str, level: Option<Level>) -> bool {
        if let Some(slot) = self.levels.iter_mut().find(|(n, _)| *n == name) {
            slot.1 = level;
            return true;
        }
        match presets::TABLE.iter().find(|(n, _)| *n == name) {
            Some((n, _)) => {
                self.levels.push((n, level));
                true
            }
            None => false,
        }
    }

    /// `Hash#merge!`: every entry of `other` replaces this one's.
    pub fn merge(&mut self, other: &RubyConfig) {
        for (name, level) in &other.levels {
            self.set(name, *level);
        }
    }

    /// `LSPFormatter#severity_for`: `config.fetch(klass, :error)`, so a name the configuration
    /// does not hold is an error, and one it holds as `nil` is hidden.
    ///
    /// Steep has no `ZeroDivision`, so no configuration names it. It goes with `NoMethod`: both
    /// say that the call raises.
    pub fn severity(&self, name: &str) -> Option<Level> {
        let name = if name == "ZeroDivision" {
            "NoMethod"
        } else {
            name
        };
        match self.levels.iter().find(|(n, _)| *n == name) {
            Some((_, level)) => *level,
            None => Some(Level::Error),
        }
    }

    pub fn level(&self, name: &str) -> Option<Level> {
        self.levels
            .iter()
            .find(|(n, _)| *n == name)
            .and_then(|(_, l)| *l)
    }
}
