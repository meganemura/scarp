//! The `scarp steep-typecheck` debug command: type checks Ruby files on an
//! environment of core, libraries, and signature paths, and prints every
//! Ruby diagnostic in the form `test/support/steep_typecheck.rb` prints
//! Steep's, so the two compare line by line.
//!
//! The boundary: it loads, parses, calls `type_check`, and prints. It
//! applies no severity and no ignore comments, as the script does not.

use std::path::{Path, PathBuf};

use super::{Subtyping, type_check};
use crate::interface::EnvHierarchy;
use crate::rbs::env::Environment;
use crate::rbs::loader::Loader;
use crate::rbs::resolver::ConstantResolver;
use crate::ruby::source::Source;
use crate::source::LineIndex;

/// Core of the rbs gem at `rbs_dir`, the libraries, then `sigs`, with
/// names resolved.
pub fn load_environment(
    rbs_dir: &Path,
    libs: &[String],
    sigs: &[PathBuf],
) -> Result<Environment, String> {
    let mut loader = Loader::new(rbs_dir);
    for lib in libs {
        loader.add_library(lib, None);
    }
    for s in sigs {
        loader.add_path(s.clone());
    }
    let mut env = Environment::new();
    loader.load(&mut env).map_err(|e| format!("{e:?}"))?;
    env.resolve_type_names().map_err(|e| format!("{e:?}"))
}

/// The output for `files`: `== FILE`, then one line per diagnostic, or
/// `skip` for a file Steep does not type check. A panic in the checker
/// prints `panic MESSAGE` for that file, so one bug does not hide the
/// rest of a run.
pub fn main(env: &Environment, files: &[String]) -> String {
    let hierarchy = EnvHierarchy::new(env, true);
    let constant_resolver = match ConstantResolver::new(&hierarchy.definitions) {
        Ok(r) => r,
        Err(e) => return format!("constant resolver: {e:?}\n"),
    };
    let sub = Subtyping::new(&hierarchy);
    let mut out = String::new();
    for file in files {
        out.push_str(&format!("== {file}\n"));
        let code = match std::fs::read(file) {
            Ok(c) => c,
            Err(e) => {
                out.push_str(&format!("error {e}\n"));
                continue;
            }
        };
        let source = match Source::parse(&code, file, &sub.factory) {
            Ok(s) => s,
            Err(e) => {
                if std::env::var_os("SCARP_DEBUG").is_some() {
                    eprintln!("{file}: {e:?}");
                }
                out.push_str("skip\n");
                continue;
            }
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let typing = type_check(&source, &sub, &constant_resolver, None);
            let index = LineIndex::new(&String::from_utf8_lossy(&source.text));
            let mut lines = String::new();
            for error in typing.errors().iter() {
                let range = match error.location {
                    Some(r) => {
                        let (sl, sc) = index.line_col(r.start);
                        let (el, ec) = index.line_col(r.end);
                        format!("{sl}:{sc}-{el}:{ec}")
                    }
                    None => "-".to_string(),
                };
                lines.push_str(&format!(
                    "{range} {} {}\n",
                    error.diagnostic_code(),
                    error.header_line().replace('\n', "\\n")
                ));
            }
            lines
        }));
        match result {
            Ok(lines) => out.push_str(&lines),
            Err(e) => {
                let message = e
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                out.push_str(&format!("panic {}\n", message.replace('\n', "\\n")));
            }
        }
    }
    out
}
