//! The `scarp steep-shapes` and `scarp steep-subtyping` debug commands:
//! shapes and subtyping answers on a real environment (core and the given
//! signature paths), printed in the form `test/support/steep_shapes.rb` and
//! `test/support/steep_subtyping.rb` print Steep's, so the two compare line
//! by line.
//!
//! The boundary: it loads an environment, reads cases, and prints; it
//! decides nothing about types itself.

use std::path::{Path, PathBuf};

use super::hierarchy::EnvHierarchy;
use crate::rbs::env::Environment;
use crate::rbs::loader::Loader;
use crate::types::debug::{parse_type, run_subtyping_case};
use crate::types::{BuilderConfig, Hierarchy, Ty};

/// Core of the rbs gem at `rbs_dir`, then `sigs`, with names resolved, as
/// `RBS::EnvironmentLoader` with its defaults and `add(path:)` loads them.
pub fn load_environment(rbs_dir: &Path, sigs: &[PathBuf]) -> Result<Environment, String> {
    let mut loader = Loader::new(rbs_dir);
    for s in sigs {
        loader.add_path(s.clone());
    }
    let mut env = Environment::new();
    loader.load(&mut env).map_err(|e| format!("{e:?}"))?;
    env.resolve_type_names().map_err(|e| format!("{e:?}"))
}

/// `scarp steep-subtyping`: one answer line per case line.
pub fn subtyping_main(env: &Environment, cases: &str) -> String {
    let hierarchy = EnvHierarchy::new(env, true);
    let mut out = String::new();
    for line in cases.lines().filter(|l| !l.is_empty()) {
        let fields: Vec<String> = line.split('\t').map(String::from).collect();
        out.push_str(&run_subtyping_case(&hierarchy, &fields));
        out.push('\n');
    }
    out
}

/// The shape of `ty` as lines: its type and privacy, then each method with
/// its privacy and each overload; `none` when there is no shape.
pub fn shape_lines(hierarchy: &EnvHierarchy<'_>, ty: &Ty, config: &BuilderConfig) -> String {
    let Some(shape) = hierarchy.shape(ty, config) else {
        return "none\n".to_string();
    };
    let mut out = format!("type={} private={}\n", shape.ty, shape.private);
    for (name, entry) in shape.methods.each(hierarchy) {
        out.push_str(&format!("{name} private={}\n", entry.private_method));
        for mt in entry.method_types() {
            out.push_str(&format!("  {mt}\n"));
        }
    }
    out
}

/// The config the check would build for `ty` alone: `self` is the type,
/// unless the type itself names `self`, `instance`, or `class`.
fn default_config(ty: &Ty) -> BuilderConfig {
    let mut config = BuilderConfig::empty();
    if BuilderConfig::invalid_free_variable(ty).is_none() {
        config.self_type = Some(ty.clone());
    }
    config
}

/// The corpus every run prints first: each class and module as an instance
/// type, its parameters filled by their upper bounds or `untyped`, and as
/// a singleton type; then each interface the same way.
pub fn corpus(hierarchy: &EnvHierarchy<'_>) -> Vec<Ty> {
    let factory = hierarchy.factory();
    let fill = |params: &[crate::rbs::ast::TypeParam]| -> Vec<Ty> {
        params
            .iter()
            .map(|p| p.upper_bound.as_ref().map_or(Ty::Any, |b| factory.ty(b)))
            .collect()
    };
    let env = hierarchy.env;
    let mut classes: Vec<_> = env.class_decls.keys().cloned().collect();
    classes.sort_by_key(|n| n.to_s());
    let mut out = Vec::new();
    for name in classes {
        let params = hierarchy.type_params(&name).unwrap_or_default();
        out.push(Ty::instance(name.clone(), fill(&params)));
        out.push(Ty::singleton(name));
    }
    let mut interfaces: Vec<_> = env.interface_decls.keys().cloned().collect();
    interfaces.sort_by_key(|n| n.to_s());
    for name in interfaces {
        let params = hierarchy.type_params(&name).unwrap_or_default();
        out.push(Ty::interface(name, fill(&params)));
    }
    out
}

/// One case line: a type, then TAB-separated `vars=A,B`, `bounds=A:T,B:`,
/// `self=T`, `instance=T`, `class=T`, as `steep-subtyping` reads them.
fn case_shape(hierarchy: &EnvHierarchy<'_>, line: &str) -> String {
    let factory = hierarchy.factory();
    let parse = || -> Option<String> {
        let fields: Vec<&str> = line.split('\t').collect();
        let opts: Vec<(&str, &str)> = fields[1..]
            .iter()
            .filter_map(|f| f.split_once('='))
            .collect();
        let opt = |k: &str| opts.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
        let list = |k: &str| -> Vec<String> {
            opt(k)
                .unwrap_or("")
                .split(',')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        };
        let vars = list("vars");
        let ty = |s: &str| parse_type(s, &vars).map(|t| factory.ty(&t));
        let target = ty(fields.first()?)?;
        let mut config = BuilderConfig::empty();
        for b in list("bounds") {
            let (n, t) = b.split_once(':')?;
            config.variable_bounds.push((
                n.to_string(),
                if t.is_empty() { None } else { Some(ty(t)?) },
            ));
        }
        config.self_type = match opt("self") {
            Some(s) => Some(ty(s)?),
            None => default_config(&target).self_type,
        };
        config.instance_type = match opt("instance") {
            Some(s) => Some(ty(s)?),
            None => None,
        };
        config.class_type = match opt("class") {
            Some(s) => Some(ty(s)?),
            None => None,
        };
        Some(shape_lines(hierarchy, &target, &config))
    };
    parse().unwrap_or_else(|| "error: parse\n".to_string())
}

/// `scarp steep-shapes`: the corpus, then each case line.
pub fn shapes_main(env: &Environment, cases: Option<&str>) -> String {
    let hierarchy = EnvHierarchy::new(env, true);
    let mut out = String::new();
    for ty in corpus(&hierarchy) {
        out.push_str(&format!("== {ty}\n"));
        out.push_str(&shape_lines(&hierarchy, &ty, &default_config(&ty)));
    }
    for line in cases.unwrap_or("").lines().filter(|l| !l.is_empty()) {
        out.push_str(&format!("== {line}\n"));
        out.push_str(&case_shape(&hierarchy, line));
    }
    out
}
