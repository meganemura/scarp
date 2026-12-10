//! The `scarp` command.

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: scarp check [--steepfile=PATH] [--save-expectations=PATH]\n       scarp rbs-dump FILE...\n       scarp rbs-definitions --rbs-dir DIR [--lib NAME[:VERSION]]... [--sig PATH]... [--errors]\n       scarp ruby-dump FILE...\n       scarp steep-types CORE_DIR CASES\n       scarp steep-subtyping SIGNATURE CASES\n       scarp steep-annotations CORE_DIR FILE...\n       scarp steep-diagnostics SIGNATURE CASES";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => {
            let mut options = scarp::check::Options {
                steepfile: PathBuf::from("Steepfile"),
                save_expectations: None,
            };
            for arg in &args[1..] {
                if let Some(v) = arg.strip_prefix("--steepfile=") {
                    options.steepfile = PathBuf::from(v);
                } else if let Some(v) = arg.strip_prefix("--save-expectations=") {
                    options.save_expectations = Some(PathBuf::from(v));
                } else if arg == "--save-expectations" {
                    options.save_expectations = Some(PathBuf::from("steep_expectations.yml"));
                } else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            }
            match scarp::check::run(&options) {
                Ok(code) => ExitCode::from(code as u8),
                Err(message) => {
                    eprintln!("{message}");
                    ExitCode::from(2)
                }
            }
        }
        Some("ruby-dump") => {
            for path in &args[1..] {
                let src =
                    scarp::ruby::translate::buffer_source(&std::fs::read(path).expect("read file"));
                if args.len() > 2 {
                    println!("== {}", path);
                }
                let tree = scarp::ruby::translate::parse(&src, path);
                if let Err(e) = &tree {
                    eprintln!("{path}: {e}");
                }
                print!("{}", scarp::ruby::dump::dump(&src, &tree));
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
        Some("steep-subtyping") if args.len() == 3 => {
            let signature = std::fs::read_to_string(&args[1]).expect("read signature");
            let cases = std::fs::read_to_string(&args[2]).expect("read cases");
            print!(
                "{}",
                scarp::types::debug::subtyping_main(&signature, &cases)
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
        Some("rbs-dump") => {
            for path in &args[1..] {
                let src = std::fs::read_to_string(path).expect("read file");
                if args.len() > 2 {
                    println!("== {}", path);
                }
                match scarp::rbs::parse_signature(&src) {
                    Ok(sig) => print!("{}", scarp::rbs::dump::dump(&src, &sig)),
                    Err(e) => println!("error: {} {:?} {}", e.message, e.token, e.token_type),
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
