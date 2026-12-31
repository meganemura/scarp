//! The `scarp` command.

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: scarp check [--steepfile=PATH] [--group=TARGET[.GROUP]] [--[no-]type-check] [--validate=skip|group|project|library] [--with-expectations[=PATH]] [--save-expectations[=PATH]] [--severity-level=LEVEL] [--jobs=N] [--format=code|github] [--format=json [--output=PATH] [--calls] [--results] [--values]] [--with-fixes] [--exact-joins] [--every-overload] [--split-arguments] [--narrow-values] [--past-nil] [--pattern-writes] [--untyped-answers=NAME:TYPE,...] [FILE...]\n       scarp check [--severity-level=LEVEL] [--format=code|github] -e EXPRESSION [-e EXPRESSION]...\n       scarp coverage [--format=code|json] [OPTION OF check]... [FILE...]\n       scarp stats [--steepfile=PATH] [--format=csv] [--jobs=N]\n       scarp serve [--steepfile=PATH]\n       scarp rbs-dump FILE...\n       scarp rbs-definitions --rbs-dir DIR [--lib NAME[:VERSION]]... [--sig PATH]... [--errors]\n       scarp ruby-dump FILE...\n       scarp steep-types CORE_DIR CASES\n       scarp steep-subtyping --rbs-dir DIR [--sig PATH]... --cases FILE\n       scarp steep-shapes --rbs-dir DIR [--sig PATH]... [--cases FILE] [--time]\n       scarp steep-annotations CORE_DIR FILE...\n       scarp steep-diagnostics SIGNATURE CASES\n       scarp steep-typecheck --rbs-dir DIR [--sig PATH]... [--lib NAME]... FILE...";

/// A check makes and drops small values all the time, and glibc's allocator was about 30% of its
/// instructions. The library leaves the choice to the program that links it.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
unsafe extern "C" {
    fn mallopt(param: i32, value: i32) -> i32;
}

/// The C parsers of Prism and RBS still allocate with glibc, which grows a thread's heap a page at
/// a time and gives each page back, one system call each. So each growth asks for 64 MiB more than
/// it needs. Without this a small Rails app was checked slower than with glibc alone.
fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt only changes glibc's tuning; M_TOP_PAD is -2.
    unsafe {
        mallopt(-2, 64 << 20);
    }
}

fn main() -> ExitCode {
    tune_allocator();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some(command @ ("check" | "coverage")) => {
            let mut options = scarp::check::Options {
                steepfile: PathBuf::from("Steepfile"),
                with_expectations: None,
                save_expectations: None,
                expressions: Vec::new(),
                github: false,
                severity_level: Some(scarp::diagnostic::Level::Warning),
                jobs: scarp::jobs_option::JobsOption::default(),
                json: false,
                output: None,
                calls: false,
                results: false,
                values: false,
                coverage: command == "coverage",
                fixes: false,
                exact_joins: false,
                every_overload: false,
                split_arguments: false,
                narrow_values: false,
                past_nil: false,
                pattern_writes: false,
                untyped_answers: Default::default(),
                selection: scarp::check::FileSelection::default(),
            };
            let mut rest = args[1..].iter();
            while let Some(arg) = rest.next() {
                // `-j N`, `-jN`, `--jobs=N`, and `--jobs N`, as OptionParser reads `steep check`'s option.
                let jobs = if arg == "-j" || arg == "--jobs" {
                    Some(rest.next().map(String::as_str).unwrap_or(""))
                } else if let Some(v) = arg.strip_prefix("--jobs=") {
                    Some(v)
                } else {
                    arg.strip_prefix("-j")
                };
                if let Some(v) = jobs {
                    if let Err(e) = options.jobs.set_from_option(v) {
                        eprintln!("{e}\n{USAGE}");
                        return ExitCode::from(2);
                    }
                    continue;
                }
                if arg == "--" {
                    options.selection.paths.extend(rest.map(PathBuf::from));
                    break;
                } else if !arg.starts_with('-') {
                    options.selection.paths.push(PathBuf::from(arg));
                } else if arg == "--group" || arg.starts_with("--group=") {
                    let group = arg
                        .strip_prefix("--group=")
                        .or_else(|| rest.next().map(String::as_str));
                    let Some(group) = group.filter(|s| !s.trim_end_matches('.').is_empty()) else {
                        eprintln!("{USAGE}");
                        return ExitCode::from(2);
                    };
                    options.selection.groups.push(group.to_owned());
                } else if arg == "--no-type-check" || arg == "--type-check" {
                    options.selection.skip_code = arg == "--no-type-check";
                } else if arg == "--validate" || arg.starts_with("--validate=") {
                    let level = arg
                        .strip_prefix("--validate=")
                        .or_else(|| rest.next().map(String::as_str));
                    use scarp::check::Validation;
                    options.selection.validation = match level {
                        Some("skip") => Validation::Skip,
                        Some("group") => Validation::Group,
                        Some("project") => Validation::Project,
                        Some("library") => Validation::Library,
                        _ => {
                            eprintln!("{USAGE}");
                            return ExitCode::from(2);
                        }
                    };
                } else if arg == "--format" || arg.starts_with("--format=") {
                    let format = arg
                        .strip_prefix("--format=")
                        .or_else(|| rest.next().map(String::as_str));
                    (options.json, options.github) = match format {
                        Some("code") => (false, false),
                        Some("github") => (false, true),
                        Some("json") => (true, false),
                        _ => {
                            eprintln!("{USAGE}");
                            return ExitCode::from(2);
                        }
                    };
                } else if arg == "--expression" || arg == "-e" {
                    let Some(expression) = rest.next() else {
                        eprintln!("{USAGE}");
                        return ExitCode::from(2);
                    };
                    options.expressions.push(expression.clone());
                } else if let Some(v) = arg.strip_prefix("--expression=") {
                    options.expressions.push(v.to_owned());
                } else if let Some(v) = arg.strip_prefix("--with-expectations=") {
                    options.with_expectations = Some(PathBuf::from(v));
                } else if arg == "--with-expectations" {
                    options.with_expectations = Some(PathBuf::from("steep_expectations.yml"));
                } else if arg == "--daemon" || arg == "--no-daemon" {
                    // There is no server to use: each run checks in its own process.
                } else if arg == "--calls" {
                    options.calls = true;
                } else if arg == "--results" {
                    options.results = true;
                } else if arg == "--values" {
                    options.values = true;
                } else if arg == scarp::fixes::FLAG {
                    options.fixes = true;
                } else if arg == scarp::every_overload::FLAG {
                    options.every_overload = true;
                } else if arg == scarp::every_overload::SPLIT_FLAG {
                    options.split_arguments = true;
                } else if arg == scarp::exact_joins::FLAG {
                    options.exact_joins = true;
                } else if arg == scarp::narrow_values::FLAG {
                    options.narrow_values = true;
                } else if arg == scarp::past_nil::FLAG {
                    options.past_nil = true;
                } else if arg == scarp::pattern_writes::FLAG {
                    options.pattern_writes = true;
                } else if let Some(v) = arg.strip_prefix(scarp::untyped_answers::FLAG) {
                    match scarp::untyped_answers::parse(v) {
                        Some(answers) => options.untyped_answers = answers,
                        None => {
                            eprintln!("{USAGE}");
                            return ExitCode::from(2);
                        }
                    }
                } else if let Some(v) = arg.strip_prefix("--output=") {
                    options.output = Some(PathBuf::from(v));
                } else if arg == "--output" {
                    match rest.next() {
                        Some(v) => options.output = Some(PathBuf::from(v)),
                        None => {
                            eprintln!("{USAGE}");
                            return ExitCode::from(2);
                        }
                    }
                } else if let Some(v) = arg.strip_prefix("--steepfile=") {
                    options.steepfile = PathBuf::from(v);
                } else if let Some(v) = arg.strip_prefix("--save-expectations=") {
                    options.save_expectations = Some(PathBuf::from(v));
                } else if let Some(v) = arg.strip_prefix("--severity-level=") {
                    // `hint` keeps everything, as Steep's `keep_diagnostic?` does.
                    match scarp::diagnostic::Level::from_symbol(v) {
                        Some(scarp::diagnostic::Level::Hint) => options.severity_level = None,
                        Some(level) => options.severity_level = Some(level),
                        None => {
                            eprintln!("{USAGE}");
                            return ExitCode::from(2);
                        }
                    }
                } else if arg == "--save-expectations" {
                    options.save_expectations = Some(PathBuf::from("steep_expectations.yml"));
                } else if let Some(v) = arg.strip_prefix("-e") {
                    options.expressions.push(v.to_owned());
                } else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            }
            if !options.expressions.is_empty() {
                if !options.selection.paths.is_empty() {
                    eprintln!("Cannot specify both -e and file paths");
                    return ExitCode::from(1);
                }
                if options.json {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            }
            options.jobs.setup_for_ci(std::env::var_os("CI").is_some());
            // Deeply nested Ruby recurses deeply in the type construction, as it
            // does in Steep; the main thread's stack is too small for it.
            let result = std::thread::Builder::new()
                .stack_size(512 * 1024 * 1024)
                .spawn(move || scarp::check::run(&options))
                .expect("spawn")
                .join()
                .unwrap_or_else(|_| Err("scarp check panicked".to_string()));
            match result {
                Ok(code) => ExitCode::from(code as u8),
                Err(message) => {
                    eprintln!("{message}");
                    ExitCode::from(2)
                }
            }
        }
        Some("stats") => {
            let mut options = scarp::stats::Options {
                steepfile: PathBuf::from("Steepfile"),
                jobs: scarp::jobs_option::JobsOption::default(),
            };
            let mut rest = args[1..].iter();
            while let Some(arg) = rest.next() {
                let jobs = if arg == "-j" || arg == "--jobs" {
                    Some(rest.next().map(String::as_str).unwrap_or(""))
                } else if let Some(v) = arg.strip_prefix("--jobs=") {
                    Some(v)
                } else {
                    arg.strip_prefix("-j")
                };
                if let Some(v) = jobs {
                    if let Err(e) = options.jobs.set_from_option(v) {
                        eprintln!("{e}\n{USAGE}");
                        return ExitCode::from(2);
                    }
                } else if let Some(v) = arg.strip_prefix("--steepfile=") {
                    options.steepfile = PathBuf::from(v);
                } else if arg == "--format=csv" {
                    // The table format is for a terminal; scarp prints the CSV, which is what
                    // `steep stats` prints when its output is not a terminal.
                } else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            }
            options.jobs.setup_for_ci(std::env::var_os("CI").is_some());
            let result = std::thread::Builder::new()
                .stack_size(512 * 1024 * 1024)
                .spawn(move || scarp::stats::run(&options))
                .expect("spawn")
                .join()
                .unwrap_or_else(|_| Err("scarp stats panicked".to_string()));
            match result {
                Ok(code) => ExitCode::from(code as u8),
                Err(message) => {
                    eprintln!("{message}");
                    ExitCode::from(2)
                }
            }
        }
        Some("serve") => {
            // PROTOTYPE (docs/hybrid-steep.md): the resident checker a patched Steep worker
            // talks to.
            let steepfile = args[1..]
                .iter()
                .find_map(|a| a.strip_prefix("--steepfile="))
                .unwrap_or("Steepfile")
                .to_string();
            let result = std::thread::Builder::new()
                .stack_size(512 * 1024 * 1024)
                .spawn(move || scarp::serve::run(std::path::Path::new(&steepfile)))
                .expect("spawn")
                .join()
                .unwrap_or_else(|_| Err("scarp serve panicked".to_string()));
            match result {
                Ok(_) => ExitCode::SUCCESS,
                Err(message) => {
                    eprintln!("{message}");
                    ExitCode::from(2)
                }
            }
        }
        Some("ruby-dump") => {
            for path in &args[1..] {
                let code = std::fs::read(path).expect("read file");
                if args.len() > 2 {
                    println!("== {}", path);
                }
                // `Buffer#source=` raises on a file it cannot re-encode, as on a syntax error.
                let Ok(buffer) = scarp::ruby::encoding::reencode(&code) else {
                    eprintln!("{path}: cannot re-encode the source");
                    println!("syntax error");
                    continue;
                };
                let src = scarp::ruby::translate::buffer_source(&buffer.text);
                let tree = scarp::ruby::translate::parse_in(&src, path, buffer.binary);
                if let Err(e) = &tree {
                    eprintln!("{path}: {e}");
                }
                print!("{}", scarp::ruby::dump::dump(&src, buffer.binary, &tree));
            }
            ExitCode::SUCCESS
        }
        Some("rbs-definitions") => rbs_definitions(&args[1..]),
        Some("steep-types") if args.len() == 3 => {
            let cases = std::fs::read_to_string(&args[2]).expect("read cases");
            print!(
                "{}",
                scarp::types::debug::main(std::path::Path::new(&args[1]), &cases)
            );
            ExitCode::SUCCESS
        }
        Some("steep-annotations") if args.len() >= 2 => {
            let out = scarp::annotation::dump::main(std::path::Path::new(&args[1]), &args[2..]);
            use std::io::Write;
            let _ = std::io::stdout().write_all(out.as_bytes());
            ExitCode::SUCCESS
        }
        Some("steep-diagnostics") if args.len() == 3 => {
            let signature = std::fs::read_to_string(&args[1]).expect("read signature");
            let cases = std::fs::read_to_string(&args[2]).expect("read cases");
            print!("{}", scarp::diagnostic::debug::main(&signature, &cases));
            ExitCode::SUCCESS
        }
        Some("steep-subtyping") => steep_env_command(&args[1..], true),
        Some("steep-shapes") => steep_env_command(&args[1..], false),
        Some("steep-typecheck") => steep_typecheck(&args[1..]),
        Some("rbs-dump") => {
            for path in &args[1..] {
                let src = std::fs::read_to_string(path).expect("read file");
                if args.len() > 2 {
                    println!("== {}", path);
                }
                match scarp::rbs::parse_signature(&src) {
                    Ok(sig) => print!("{}", scarp::rbs::dump::dump(&src, &sig)),
                    Err(e) => print!("{}", scarp::rbs::dump::dump_error(&src, &e)),
                }
            }
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// `scarp rbs-definitions`: what `test/support/rbs_definitions.rb` prints
/// from the rbs gem, from scarp's port of it.
fn rbs_definitions(args: &[String]) -> ExitCode {
    let mut rbs_dir: Option<PathBuf> = None;
    let mut libs: Vec<String> = Vec::new();
    let mut sigs: Vec<PathBuf> = Vec::new();
    let mut errors = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--rbs-dir" => rbs_dir = it.next().map(PathBuf::from),
            "--lib" => libs.extend(it.next().cloned()),
            "--sig" => sigs.extend(it.next().map(PathBuf::from)),
            "--errors" => errors = true,
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let Some(rbs_dir) = rbs_dir else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let mut loader = scarp::rbs::loader::Loader::new(&rbs_dir);
    for lib in &libs {
        let (name, version) = match lib.split_once(':') {
            Some((n, v)) => (n, Some(v)),
            None => (lib.as_str(), None),
        };
        loader.add_library(name, version);
    }
    for s in &sigs {
        loader.add_path(s.clone());
    }
    let lines = if errors {
        scarp::rbs::definitions_dump::errors(&mut loader, &sigs)
    } else {
        let mut env = scarp::rbs::env::Environment::new();
        loader
            .load(&mut env)
            .and_then(|_| {
                env.resolve_type_names()
                    .map_err(scarp::rbs::loader::LoadError::Environment)
            })
            .map(|env| scarp::rbs::definitions_dump::dump(&env))
    };
    match lines {
        Ok(lines) => {
            let mut out = String::new();
            for l in lines {
                out.push_str(&l);
                out.push('\n');
            }
            use std::io::Write;
            let _ = std::io::stdout().write_all(out.as_bytes());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e:?}");
            ExitCode::from(1)
        }
    }
}

/// `scarp steep-subtyping` and `scarp steep-shapes`: answers on core and
/// the `--sig` paths, in the form of `test/support/steep_subtyping.rb` and
/// `test/support/steep_shapes.rb`. `--time` reports the build time on stderr.
fn steep_env_command(args: &[String], subtyping: bool) -> ExitCode {
    let mut rbs_dir: Option<PathBuf> = None;
    let mut sigs: Vec<PathBuf> = Vec::new();
    let mut cases: Option<PathBuf> = None;
    let mut time = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--rbs-dir" => rbs_dir = it.next().map(PathBuf::from),
            "--sig" => sigs.extend(it.next().map(PathBuf::from)),
            "--cases" => cases = it.next().map(PathBuf::from),
            "--time" => time = true,
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let (Some(rbs_dir), true) = (rbs_dir, !subtyping || cases.is_some()) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let cases = cases.map(|c| std::fs::read_to_string(c).expect("read cases"));
    let start = std::time::Instant::now();
    let env = match scarp::interface::debug::load_environment(&rbs_dir, &sigs) {
        Ok(env) => env,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let loaded = start.elapsed();
    let out = if subtyping {
        scarp::interface::debug::subtyping_main(&env, cases.as_deref().unwrap_or(""))
    } else {
        scarp::interface::debug::shapes_main(&env, cases.as_deref())
    };
    if time {
        eprintln!(
            "load: {:.3}s, answers: {:.3}s",
            loaded.as_secs_f64(),
            (start.elapsed() - loaded).as_secs_f64()
        );
    }
    use std::io::Write;
    let _ = std::io::stdout().write_all(out.as_bytes());
    ExitCode::SUCCESS
}

/// `scarp steep-typecheck`: every Ruby diagnostic of each file, in the form
/// of `test/support/steep_typecheck.rb`. The check recurses as deep as the
/// tree, so it runs on a thread with a large stack.
fn steep_typecheck(args: &[String]) -> ExitCode {
    let mut rbs_dir: Option<PathBuf> = None;
    let mut sigs: Vec<PathBuf> = Vec::new();
    let mut libs: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--rbs-dir" => rbs_dir = it.next().map(PathBuf::from),
            "--sig" => sigs.extend(it.next().map(PathBuf::from)),
            "--lib" => libs.extend(it.next().cloned()),
            _ => files.push(a.clone()),
        }
    }
    let Some(rbs_dir) = rbs_dir else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let out = std::thread::Builder::new()
        .stack_size(512 * 1024 * 1024)
        .spawn(move || {
            scarp::construction::debug::load_environment(&rbs_dir, &libs, &sigs)
                .map(|env| scarp::construction::debug::main(&env, &files))
        })
        .expect("spawn")
        .join()
        .expect("join");
    match out {
        Ok(out) => {
            use std::io::Write;
            let _ = std::io::stdout().write_all(out.as_bytes());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}
