//! The `scarp` command.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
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
            eprintln!("usage: scarp rbs-dump FILE...");
            ExitCode::from(2)
        }
    }
}
