//! `scarp check -e EXPRESSION`: `Drivers::Check#run_expressions`. Each expression is checked
//! against the libraries of the project's first target. The project's own signature files are
//! not loaded, because Steep does not load them here either.

use crate::check::{Options, report};
use crate::construction::checker::Checker;
use crate::diagnostic::Diagnostic;
use crate::project::Steepfile;
use crate::ruby::source::{Source, SourceError};
use crate::services::type_check::{RubyChecker, SourceText, format, keep_diagnostic};
use crate::signature::service::{TargetLoad, load_target};
use crate::types::Ty;
use crate::types::subtyping::cache::Cache;

pub fn run(project: &Steepfile, options: &Options) -> Result<i32, String> {
    let mut project = project.clone();
    project.targets.truncate(1);
    let Some(target) = project.targets.first_mut() else {
        return Err("No targets configured".to_string());
    };
    target.signatures.clear();
    target.groups.clear();
    crate::fixes::enable(options.fixes);
    crate::exact_joins::enable(options.exact_joins);
    crate::every_overload::enable(options.every_overload, options.split_arguments);
    crate::narrow_values::enable(options.narrow_values);
    crate::past_nil::enable(options.past_nil);
    crate::pattern_writes::enable(options.pattern_writes);
    crate::untyped_answers::enable(&options.untyped_answers);
    let TargetLoad::Loaded(env) = load_target(&project, 0, &crate::check::library_sources()?)?
    else {
        return Err("Failed to build subtyping".to_string());
    };
    let config = &project.targets[0].ruby_config;
    let expressions = &options.expressions;
    let total = env.with_target(|loaded| {
        let factory = loaded.hierarchy.factory();
        let mut check = Checker.for_target(loaded.hierarchy);
        let mut cache = Cache::default();
        Ty::swap_fresh_counter(0);
        let mut total = 0;
        for (index, expression) in expressions.iter().enumerate() {
            let path = if expressions.len() > 1 {
                format!("(expression:{index})")
            } else {
                "(expression)".to_string()
            };
            // The text comes from the command line, so it is never re-encoded by a comment.
            let code = expression.as_bytes();
            let source = match Source::parse_in(code, false, &path, &factory) {
                Ok(source) => source,
                Err(SourceError::Ruby(message)) => {
                    let text = crate::ruby::translate::buffer_source(code);
                    let message = crate::ruby::parse_error::first_error_in(&text, &path, false)
                        .map_or(message, |e| e.message);
                    println!("Syntax error in {path}: {message}");
                    total += 1;
                    continue;
                }
                Err(SourceError::Annotation(e)) => return Err(e.message),
                Err(SourceError::Runtime) => {
                    return Err(format!("cannot read the annotations of {path}"));
                }
            };
            let errors = check(&source, &mut cache)
                .ok_or_else(|| format!("the type check of {path} failed"))?;
            let text = SourceText::new(&crate::ruby::encoding::Buffer {
                text: code.to_vec(),
                binary: false,
            });
            // `steep:ignore` comments are not read here: Steep formats the typing's own errors.
            let diagnostics: Vec<Diagnostic> = errors
                .iter()
                .filter_map(|d| format(d, config, &text))
                .filter(|d| keep_diagnostic(d, options.severity_level))
                .collect();
            for d in &diagnostics {
                print!("{}", report(options.github, &path, code, d));
            }
            total += diagnostics.len();
        }
        Ok(total)
    })?;
    if total == 0 {
        println!("No type error detected. 🫖");
        return Ok(0);
    }
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    println!(
        "Detected {total} problem{} from {} expression{}",
        plural(total),
        expressions.len(),
        plural(expressions.len())
    );
    Ok(1)
}
