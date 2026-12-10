//! The `scarp` command.

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: scarp check [--steepfile=PATH] [--save-expectations=PATH]\n       scarp rbs-dump FILE...";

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
