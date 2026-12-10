//! Reads a Steepfile into targets.
//!
//! A Steepfile is Ruby that Steep evaluates with `instance_eval`. scarp does not run Ruby, so it
//! interprets the subset that Steepfiles use: the target DSL, local variables, string and symbol
//! literals, `Steep::Diagnostic::Ruby` presets and their `hash[...] = level` edits, and a loop over
//! `Pathname.glob`. Anything else is an error that names its line, so a Steepfile is never read
//! differently from Steep without a word.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ruby_prism::Node;

use crate::diagnostic::{Level, RubyConfig};
use crate::project::glob;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub sources: Vec<String>,
    pub ignored_sources: Vec<String>,
    pub signatures: Vec<String>,
    pub ignored_signatures: Vec<String>,
    pub libraries: Vec<String>,
    pub unreferenced: bool,
    pub implicitly_returns_nil: bool,
    pub ruby_config: RubyConfig,
}

impl Target {
    fn new(name: String) -> Target {
        Target {
            name,
            sources: Vec::new(),
            ignored_sources: Vec::new(),
            signatures: Vec::new(),
            ignored_signatures: Vec::new(),
            libraries: Vec::new(),
            unreferenced: false,
            implicitly_returns_nil: false,
            ruby_config: RubyConfig::default_preset(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Steepfile {
    /// The directory the Steepfile is in; patterns are relative to it.
    pub base_dir: PathBuf,
    pub targets: Vec<Target>,
}

#[derive(Debug)]
pub struct SteepfileError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for SteepfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Steepfile:{}: {}", self.line, self.message)
    }
}

#[derive(Clone, Debug)]
enum Value {
    Nil,
    Bool(bool),
    Str(String),
    Sym(String),
    Path(PathBuf),
    Array(Vec<Value>),
    /// `Steep::Diagnostic::Ruby` (or a constant path below it), kept as its name.
    Const(Vec<String>),
    /// A diagnostics hash under edit: a preset with changes.
    Config(RubyConfig),
}

struct Eval<'a> {
    src: &'a [u8],
    base_dir: PathBuf,
    locals: HashMap<String, Value>,
    targets: Vec<Target>,
    /// The target whose block is running.
    current: Option<Target>,
    /// The name of the block parameter that holds the diagnostics hash, inside
    /// `configure_code_diagnostics do |hash| ... end`.
    config_param: Option<String>,
}

type R<T> = Result<T, SteepfileError>;

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl<'a> Eval<'a> {
    fn line_of(&self, node: &Node<'_>) -> usize {
        let at = node.location().start() as usize;
        self.src[..at].iter().filter(|&&b| b == b'\n').count() + 1
    }

    fn err<T>(&self, node: &Node<'_>, message: impl Into<String>) -> R<T> {
        Err(SteepfileError {
            line: self.line_of(node),
            message: message.into(),
        })
    }

    fn statements(&mut self, node: Option<Node<'_>>) -> R<Value> {
        let mut last = Value::Nil;
        if let Some(node) = node {
            if let Some(stmts) = node.as_statements_node() {
                for stmt in &stmts.body() {
                    last = self.expr(&stmt)?;
                }
            } else {
                last = self.expr(&node)?;
            }
        }
        Ok(last)
    }

    fn const_path(&self, node: &Node<'_>) -> Option<Vec<String>> {
        if let Some(c) = node.as_constant_read_node() {
            return Some(vec![text(c.name().as_slice())]);
        }
        if let Some(c) = node.as_constant_path_node() {
            let mut path = match c.parent() {
                Some(parent) => self.const_path(&parent)?,
                None => Vec::new(),
            };
            path.push(text(c.name()?.as_slice()));
            return Some(path);
        }
        None
    }

    fn expr(&mut self, node: &Node<'_>) -> R<Value> {
        if let Some(s) = node.as_string_node() {
            return Ok(Value::Str(text(s.unescaped())));
        }
        if let Some(s) = node.as_symbol_node() {
            return Ok(Value::Sym(text(s.unescaped())));
        }
        if node.as_true_node().is_some() {
            return Ok(Value::Bool(true));
        }
        if node.as_false_node().is_some() {
            return Ok(Value::Bool(false));
        }
        if node.as_nil_node().is_some() {
            return Ok(Value::Nil);
        }
        if let Some(a) = node.as_array_node() {
            let mut items = Vec::new();
            for e in &a.elements() {
                items.push(self.expr(&e)?);
            }
            return Ok(Value::Array(items));
        }
        if let Some(w) = node.as_local_variable_write_node() {
            let v = self.expr(&w.value())?;
            self.locals.insert(text(w.name().as_slice()), v.clone());
            return Ok(v);
        }
        if let Some(r) = node.as_local_variable_read_node() {
            let name = text(r.name().as_slice());
            return match self.locals.get(&name) {
                Some(v) => Ok(v.clone()),
                None => self.err(node, format!("undefined local variable `{name}`")),
            };
        }
        if let Some(w) = node.as_constant_write_node() {
            // `D = Steep::Diagnostic` is common; keep it as a local alias.
            let v = self.expr(&w.value())?;
            self.locals.insert(text(w.name().as_slice()), v.clone());
            return Ok(v);
        }
        if let Some(path) = self.const_path(node) {
            return Ok(Value::Const(self.resolve_const(path)));
        }
        if let Some(call) = node.as_call_node() {
            return self.call(node, &call);
        }
        self.err(node, "scarp does not read this Steepfile syntax yet")
    }

    /// Expands a leading alias such as `D` in `D::Ruby.strict`.
    fn resolve_const(&self, path: Vec<String>) -> Vec<String> {
        if let Some(Value::Const(prefix)) = self.locals.get(&path[0]) {
            let mut full = prefix.clone();
            full.extend(path[1..].iter().cloned());
            return full;
        }
        path
    }

    fn args(&mut self, call: &ruby_prism::CallNode<'_>) -> R<(Vec<Value>, Vec<(String, Value)>)> {
        let mut positional = Vec::new();
        let mut keywords = Vec::new();
        if let Some(args) = call.arguments() {
            for arg in &args.arguments() {
                if let Some(kw) = arg.as_keyword_hash_node() {
                    let mut pairs = Vec::new();
                    for elem in &kw.elements() {
                        let Some(assoc) = elem.as_assoc_node() else {
                            return self.err(&elem, "unsupported keyword argument");
                        };
                        pairs.push((self.expr(&assoc.key())?, self.expr(&assoc.value())?));
                    }
                    // Ruby passes a braceless hash whose keys are not all symbols as one
                    // positional hash: `configure_code_diagnostics(D::Ruby::NoMethod => nil)`.
                    if pairs.iter().all(|(k, _)| matches!(k, Value::Sym(_))) {
                        for (k, v) in pairs {
                            if let Value::Sym(k) = k {
                                keywords.push((k, v));
                            }
                        }
                    } else {
                        positional.push(Value::Array(
                            pairs
                                .into_iter()
                                .map(|(k, v)| Value::Array(vec![k, v]))
                                .collect(),
                        ));
                    }
                } else if let Some(hash) = arg.as_hash_node() {
                    // `configure_code_diagnostics(D::Ruby::NoMethod => :error)` style.
                    let mut edits = Vec::new();
                    for elem in &hash.elements() {
                        let Some(assoc) = elem.as_assoc_node() else {
                            return self.err(&elem, "unsupported hash element");
                        };
                        let key = self.expr(&assoc.key())?;
                        let value = self.expr(&assoc.value())?;
                        edits.push((elem.location().start(), key, value));
                    }
                    positional.push(Value::Array(
                        edits
                            .into_iter()
                            .map(|(_, k, v)| Value::Array(vec![k, v]))
                            .collect(),
                    ));
                } else {
                    positional.push(self.expr(&arg)?);
                }
            }
        }
        Ok((positional, keywords))
    }

    fn strings(&self, node: &Node<'_>, values: Vec<Value>) -> R<Vec<String>> {
        let mut out = Vec::new();
        for v in values {
            match v {
                Value::Str(s) | Value::Sym(s) => out.push(s),
                Value::Path(p) => out.push(p.to_string_lossy().into_owned()),
                Value::Array(items) => out.extend(self.strings(node, items)?),
                _ => return self.err(node, "expected a string"),
            }
        }
        Ok(out)
    }

    fn diagnostic_name(&self, node: &Node<'_>, v: &Value) -> R<String> {
        match v {
            Value::Const(path) if path.len() >= 2 && path[path.len() - 2] == "Ruby" => {
                Ok(path.last().unwrap().clone())
            }
            _ => self.err(node, "expected a Steep::Diagnostic::Ruby class"),
        }
    }

    fn level_of(&self, node: &Node<'_>, v: &Value) -> R<Option<Level>> {
        match v {
            Value::Nil => Ok(None),
            Value::Sym(s) => match Level::from_symbol(s) {
                Some(l) => Ok(Some(l)),
                None => self.err(node, format!("unknown severity :{s}")),
            },
            _ => self.err(node, "expected a severity symbol or nil"),
        }
    }

    fn apply_config_edits(
        &self,
        node: &Node<'_>,
        config: &mut RubyConfig,
        edits: Vec<Value>,
    ) -> R<()> {
        for edit in edits {
            let Value::Array(pair) = edit else {
                return self.err(node, "unsupported diagnostics hash");
            };
            let name = self.diagnostic_name(node, &pair[0])?;
            let level = self.level_of(node, &pair[1])?;
            if !config.set(&name, level) {
                return self.err(node, format!("unknown diagnostic {name}"));
            }
        }
        Ok(())
    }

    fn call(&mut self, node: &Node<'_>, call: &ruby_prism::CallNode<'_>) -> R<Value> {
        let name = text(call.name().as_slice());
        let receiver = match call.receiver() {
            Some(r) => Some(self.expr(&r)?),
            None => None,
        };
        let block = call.block().and_then(|b| b.as_block_node());

        match (receiver, name.as_str()) {
            (None, "target") => {
                let (args, _) = self.args(call)?;
                let tname = match args.first() {
                    Some(Value::Sym(s)) | Some(Value::Str(s)) => s.clone(),
                    _ => return self.err(node, "target needs a name"),
                };
                if self.current.is_some() {
                    return self.err(node, "a target inside a target");
                }
                self.current = Some(Target::new(tname));
                if let Some(b) = block {
                    self.statements(b.body())?;
                }
                let target = self.current.take().unwrap();
                self.targets.push(target);
                Ok(Value::Nil)
            }
            (
                None,
                method @ ("check" | "ignore" | "signature" | "ignore_signature" | "library"),
            ) => {
                let (args, keywords) = self.args(call)?;
                if keywords
                    .iter()
                    .any(|(k, v)| k == "inline" && !matches!(v, Value::Bool(false)))
                {
                    return self.err(node, "scarp does not read inline RBS yet");
                }
                let values = self.strings(node, args)?;
                let Some(t) = self.current.as_mut() else {
                    return self.err(node, format!("`{method}` outside a target"));
                };
                let list = match method {
                    "check" => &mut t.sources,
                    "ignore" => &mut t.ignored_sources,
                    "signature" => &mut t.signatures,
                    "ignore_signature" => &mut t.ignored_signatures,
                    _ => &mut t.libraries,
                };
                list.extend(values);
                Ok(Value::Nil)
            }
            (None, method @ ("unreferenced!" | "implicitly_returns_nil!")) => {
                let (args, _) = self.args(call)?;
                let value = match args.first() {
                    None => true,
                    Some(Value::Bool(b)) => *b,
                    Some(Value::Nil) => false,
                    Some(_) => true,
                };
                let Some(t) = self.current.as_mut() else {
                    return self.err(node, format!("`{method}` outside a target"));
                };
                if method == "unreferenced!" {
                    t.unreferenced = value;
                } else {
                    t.implicitly_returns_nil = value;
                }
                Ok(Value::Nil)
            }
            (None, "configure_code_diagnostics") => {
                let (args, _) = self.args(call)?;
                let Some(mut config) = self.current.as_ref().map(|t| t.ruby_config.clone()) else {
                    return self.err(node, "`configure_code_diagnostics` outside a target");
                };
                match args.into_iter().next() {
                    None => {}
                    // A preset replaces every entry: `merge!` of a complete hash.
                    Some(Value::Config(preset)) => config = preset,
                    Some(Value::Array(edits)) => {
                        self.apply_config_edits(node, &mut config, edits)?
                    }
                    Some(_) => return self.err(node, "unsupported diagnostics configuration"),
                }
                if let Some(b) = block {
                    let param = self.block_param(&b)?;
                    let saved = self.locals.insert(param.clone(), Value::Config(config));
                    let saved_param = self.config_param.replace(param.clone());
                    self.statements(b.body())?;
                    self.config_param = saved_param;
                    config = match self.locals.remove(&param) {
                        Some(Value::Config(c)) => c,
                        _ => return self.err(node, "the diagnostics hash was replaced"),
                    };
                    if let Some(v) = saved {
                        self.locals.insert(param, v);
                    }
                }
                self.current.as_mut().unwrap().ruby_config = config;
                Ok(Value::Nil)
            }
            (Some(Value::Config(mut config)), "[]=") => {
                let (args, _) = self.args(call)?;
                if args.len() != 2 {
                    return self.err(node, "expected hash[diagnostic] = severity");
                }
                let name = self.diagnostic_name(node, &args[0])?;
                let level = self.level_of(node, &args[1])?;
                if !config.set(&name, level) {
                    return self.err(node, format!("unknown diagnostic {name}"));
                }
                // The receiver is the block's hash parameter; write the edit back to it.
                if let Some(param) = self.config_param.clone() {
                    self.locals.insert(param, Value::Config(config));
                }
                Ok(Value::Nil)
            }
            (Some(Value::Const(path)), preset) if path.last().is_some_and(|l| l == "Ruby") => {
                match RubyConfig::preset(preset) {
                    Some(c) => Ok(Value::Config(c)),
                    None => self.err(node, format!("unknown preset Ruby.{preset}")),
                }
            }
            (Some(Value::Const(path)), "glob") if path == ["Pathname"] => {
                let (args, _) = self.args(call)?;
                let patterns = self.strings(node, args)?;
                let mut out = Vec::new();
                for p in patterns {
                    out.extend(glob::glob(&self.base_dir, &p).into_iter().map(Value::Path));
                }
                Ok(Value::Array(out))
            }
            (Some(Value::Array(items)), "each") => {
                let Some(b) = block else {
                    return self.err(node, "`each` without a block");
                };
                let param = self.block_param(&b)?;
                for item in items.iter() {
                    self.locals.insert(param.clone(), item.clone());
                    self.statements(b.body())?;
                }
                Ok(Value::Array(items))
            }
            (Some(Value::Path(p)), "basename") => {
                let (args, _) = self.args(call)?;
                let mut name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if let Some(Value::Str(suffix)) = args.first() {
                    if let Some(stripped) = name.strip_suffix(suffix.as_str()) {
                        if !stripped.is_empty() {
                            name = stripped.to_string();
                        }
                    }
                }
                Ok(Value::Path(PathBuf::from(name)))
            }
            (Some(Value::Path(p)), "to_s") => Ok(Value::Str(p.to_string_lossy().into_owned())),
            (Some(Value::Str(s)), "to_s" | "to_str") => Ok(Value::Str(s)),
            (Some(Value::Str(s)) | Some(Value::Sym(s)), "to_sym") => Ok(Value::Sym(s)),
            (_, other) => self.err(
                node,
                format!("scarp does not read `{other}` in a Steepfile yet"),
            ),
        }
    }

    fn block_param(&self, block: &ruby_prism::BlockNode<'_>) -> R<String> {
        let as_node = block.as_node();
        let param = block
            .parameters()
            .and_then(|p| p.as_block_parameters_node())
            .and_then(|p| p.parameters())
            .and_then(|p| p.requireds().first())
            .and_then(|r| {
                r.as_required_parameter_node()
                    .map(|r| text(r.name().as_slice()))
            });
        match param {
            Some(p) => Ok(p),
            None => self.err(&as_node, "expected a block with one parameter"),
        }
    }
}

/// Reads the Steepfile at `path`.
pub fn load(path: &Path) -> Result<Steepfile, SteepfileError> {
    let src = std::fs::read(path).map_err(|e| SteepfileError {
        line: 0,
        message: e.to_string(),
    })?;
    // `Path::new("Steepfile").parent()` is the empty path, which globs nothing; Steep's
    // `Pathname("Steepfile").parent` is `.`.
    let base_dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    parse(&src, base_dir)
}

pub fn parse(src: &[u8], base_dir: PathBuf) -> Result<Steepfile, SteepfileError> {
    let result = ruby_prism::parse(src);
    if let Some(e) = result.errors().next() {
        let at = e.location().start() as usize;
        let line = src[..at].iter().filter(|&&b| b == b'\n').count() + 1;
        return Err(SteepfileError {
            line,
            message: text(e.message()),
        });
    }
    let program = result.node();
    let program = program.as_program_node().expect("a program");
    let mut eval = Eval {
        src,
        base_dir: base_dir.clone(),
        locals: HashMap::new(),
        targets: Vec::new(),
        current: None,
        config_param: None,
    };
    for stmt in &program.statements().body() {
        eval.expr(&stmt)?;
    }
    Ok(Steepfile {
        base_dir,
        targets: eval.targets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_smoke_steepfile() {
        let src = br#"
D = Steep::Diagnostic
target :test do
  check "*.rb"
  signature "*.rbs"
  library "tsort"
  implicitly_returns_nil! true
  configure_code_diagnostics(D::Ruby.all_error)
  configure_code_diagnostics do |hash|
    hash[D::Ruby::NoMethod] = :hint
    hash[D::Ruby::FallbackAny] = nil
  end
end
"#;
        let sf = parse(src, PathBuf::from(".")).unwrap();
        let t = &sf.targets[0];
        assert_eq!(t.name, "test");
        assert_eq!(t.sources, vec!["*.rb"]);
        assert_eq!(t.libraries, vec!["tsort"]);
        assert!(t.implicitly_returns_nil);
        assert_eq!(t.ruby_config.level("NoMethod"), Some(Level::Hint));
        assert_eq!(t.ruby_config.level("FallbackAny"), None);
        assert_eq!(t.ruby_config.level("UnsupportedSyntax"), Some(Level::Error));
    }
}
