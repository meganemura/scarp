//! Steep's type layer, ported, must print every type and method type the
//! rbs gem ships as Steep 2.1.0 prints it, and normalise unions,
//! intersections, and substitutions as Steep does. This runs Steep.

use std::process::Command;

use scarp::rbs::ast::{Decl, Loc, Member, Type};
use scarp::rbs::parse_signature;
use scarp::types::debug::escape;

fn rbs_gem_dir() -> Option<String> {
    let out = Command::new("bundle")
        .args([
            "exec",
            "ruby",
            "-e",
            "print Gem.loaded_specs.fetch('rbs').full_gem_path",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap())
}

fn rbs_files(dir: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut stack = vec![std::path::PathBuf::from(dir)];
    while let Some(p) = stack.pop() {
        for e in std::fs::read_dir(&p).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "rbs") {
                v.push(path.to_string_lossy().into_owned());
            }
        }
    }
    v.sort();
    v
}

/// Collects the cases of one signature file: each method type, and each
/// type an alias, attribute, variable, constant, or global declares.
struct Corpus<'a> {
    src: &'a str,
    methods: Vec<String>,
    types: Vec<String>,
}

impl Corpus<'_> {
    fn text(&self, loc: Loc) -> &str {
        &self.src[loc.start..loc.end]
    }

    fn ty(&mut self, vars: &[String], t: &Type) {
        let line = format!("type\t{}\t{}", vars.join(","), escape(self.text(t.loc)));
        self.types.push(line);
    }

    fn decl(&mut self, outer: &[String], d: &Decl) {
        let (params, members) = match d {
            Decl::Class {
                type_params,
                members,
                ..
            }
            | Decl::Module {
                type_params,
                members,
                ..
            }
            | Decl::Interface {
                type_params,
                members,
                ..
            } => (type_params, members),
            Decl::TypeAlias {
                type_params, ty, ..
            } => {
                let vars: Vec<String> = type_params.iter().map(|p| p.name.clone()).collect();
                self.ty(&vars, ty);
                return;
            }
            Decl::Constant { ty, .. } | Decl::Global { ty, .. } => {
                self.ty(outer, ty);
                return;
            }
            _ => return,
        };
        let vars: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        for m in members {
            match m {
                Member::MethodDefinition { overloads, .. } => {
                    for o in overloads {
                        let line = format!(
                            "method\t{}\t{}",
                            vars.join(","),
                            escape(self.text(o.method_type.loc))
                        );
                        self.methods.push(line);
                    }
                }
                Member::Attribute { ty, .. } => self.ty(&vars, ty),
                Member::InstanceVariable { ty, .. }
                | Member::ClassInstanceVariable { ty, .. }
                | Member::ClassVariable { ty, .. } => self.ty(&vars, ty),
                Member::Decl(inner) => self.decl(&[], inner),
                _ => {}
            }
        }
    }
}

/// Unions and intersections of neighbouring types of the corpus, and the
/// substitution of each generic method type's variables.
fn combinations(types: &[String], methods: &[String]) -> Vec<String> {
    let field = |l: &str| l.splitn(3, '\t').nth(2).unwrap().to_string();
    let vars = |l: &str| l.split('\t').nth(1).unwrap().to_string();
    let plain: Vec<&String> = types.iter().filter(|l| vars(l).is_empty()).collect();
    let mut v = Vec::new();
    for w in plain.windows(3).step_by(3) {
        let ts: Vec<String> = w.iter().map(|l| field(l)).collect();
        v.push(format!("union\t\t{}", ts.join("\t")));
        v.push(format!("inter\t\t{}", ts.join("\t")));
    }
    for m in methods.iter().filter(|l| !vars(l).is_empty()).step_by(7) {
        let pairs: Vec<String> = vars(m)
            .split(',')
            .enumerate()
            .map(|(i, n)| {
                format!(
                    "{n}={}",
                    ["::Integer | nil", "self", "[::String, bool]", "untyped"][i % 4]
                )
            })
            .collect();
        v.push(format!(
            "msubst\t{}\t{}\tself=::Symbol\t{}",
            vars(m),
            field(m),
            pairs.join("\t")
        ));
    }
    v
}

fn run(dir: &str, cases: &std::path::Path) -> (Vec<String>, Vec<String>) {
    let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(["steep-types", &format!("{dir}/core")])
        .arg(cases)
        .output()
        .unwrap();
    assert!(
        ours.status.success(),
        "{}",
        String::from_utf8_lossy(&ours.stderr)
    );
    let steep = Command::new("bundle")
        .args(["exec", "ruby", "test/support/steep_types.rb"])
        .arg(cases)
        .env("LANG", "C.UTF-8")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        steep.status.success(),
        "{}",
        String::from_utf8_lossy(&steep.stderr)
    );
    let lines = |b: Vec<u8>| {
        String::from_utf8(b)
            .unwrap()
            .lines()
            .map(String::from)
            .collect()
    };
    (lines(ours.stdout), lines(steep.stdout))
}

fn compare(name: &str, cases: &[String], ours: &[String], steep: &[String]) -> usize {
    assert_eq!(ours.len(), steep.len(), "{name}: line counts differ");
    let mut differ = 0;
    for ((case, o), s) in cases.iter().zip(ours).zip(steep) {
        if o != s {
            differ += 1;
            if differ <= 20 {
                eprintln!("{name}: {case}\n  scarp: {o}\n  steep: {s}");
            }
        }
    }
    eprintln!(
        "{name}: {} of {} cases agree",
        cases.len() - differ,
        cases.len()
    );
    differ
}

#[test]
fn types_of_the_rbs_gem_print_as_steep_prints_them() {
    let Some(dir) = rbs_gem_dir() else {
        eprintln!("skipped: the rbs gem is not installed (run `bundle install`)");
        return;
    };
    let mut methods = Vec::new();
    let mut types = Vec::new();
    for f in rbs_files(&format!("{dir}/core"))
        .iter()
        .chain(&rbs_files(&format!("{dir}/stdlib")))
    {
        let src = std::fs::read_to_string(f).unwrap();
        let Ok(sig) = parse_signature(&src) else {
            continue;
        };
        let mut c = Corpus {
            src: &src,
            methods: vec![],
            types: vec![],
        };
        for d in &sig.decls {
            c.decl(&[], d);
        }
        methods.extend(c.methods);
        types.extend(c.types);
    }
    let mut cases: Vec<String> = methods.clone();
    cases.extend(types.iter().cloned());
    cases.extend(combinations(&types, &methods));
    assert!(methods.len() > 5000, "found {} method types", methods.len());

    let tmp = std::env::temp_dir().join(format!("scarp-steep-types-{}.txt", std::process::id()));
    std::fs::write(&tmp, cases.join("\n") + "\n").unwrap();
    let (ours, steep) = run(&dir, &tmp);
    std::fs::remove_file(&tmp).ok();
    let errors = steep.iter().filter(|l| l.starts_with("error:")).count();
    eprintln!("rbs gem: {errors} cases Steep could not read");
    assert_eq!(compare("rbs gem", &cases, &ours, &steep), 0);
}

#[test]
fn edge_cases_print_as_steep_prints_them() {
    let Some(dir) = rbs_gem_dir() else {
        eprintln!("skipped: the rbs gem is not installed (run `bundle install`)");
        return;
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("test/steep_types/cases.txt");
    let cases: Vec<String> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    let (ours, steep) = run(&dir, &path);
    assert_eq!(compare("edge cases", &cases, &ours, &steep), 0);
}
