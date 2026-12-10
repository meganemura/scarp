//! The `scarp steep-types` debug command: prints what this layer makes of
//! RBS types and method types, in the form `test/support/steep_types.rb`
//! prints Steep's answers, so the two compare line by line.
//!
//! The boundary: it reads a case file and signature files and prints; it
//! decides nothing about types itself.

use super::declared::Declared;
use super::factory::Factory;
use super::method_type::MethodType;
use super::substitution::Substitution;
use super::ty::{FreeVar, FreeVars, Ty};
use crate::rbs::ast::{Decl, Member, MethodType as RbsMethodType, Signature, Type as RbsType};
use crate::rbs::parse_signature;

pub fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut cs = s.chars();
    while let Some(c) = cs.next() {
        if c == '\\' {
            match cs.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

/// The method type `src` as the rbs gem's `parse_method_type(src,
/// variables:)` reads it: scarp's parser reads whole files, so the method
/// type is read as the one overload of a method in a class that declares
/// the variables.
pub fn parse_method_type(src: &str, vars: &[String]) -> Option<RbsMethodType> {
    let params = if vars.is_empty() {
        String::new()
    } else {
        format!("[{}]", vars.join(", "))
    };
    let file = format!("class ScarpWrap{params}\n  def m: {src}\nend\n");
    let sig = parse_signature(&file).ok()?;
    match sig.decls.first()? {
        Decl::Class { members, .. } => match members.first()? {
            Member::MethodDefinition { overloads, .. } if overloads.len() == 1 => {
                Some(overloads[0].method_type.clone())
            }
            _ => None,
        },
        _ => None,
    }
}

/// The type `src`, read as the return type of a method type. The parentheses
/// keep a union from reading as two overloads.
pub fn parse_type(src: &str, vars: &[String]) -> Option<RbsType> {
    let m = parse_method_type(&format!("() -> ({src})"), vars)?;
    Some(m.func.return_type().clone())
}

fn fvs(set: &FreeVars) -> String {
    let mut v: Vec<String> = set
        .iter()
        .map(|f| match f {
            FreeVar::Var(n) => n.clone(),
            FreeVar::SelfType => "self".into(),
            FreeVar::Instance => "instance".into(),
            FreeVar::Class => "class".into(),
        })
        .collect();
    v.sort();
    v.join(",")
}

fn level(l: &[i64]) -> String {
    let s: Vec<String> = l.iter().map(|x| x.to_string()).collect();
    format!("[{}]", s.join(", "))
}

/// One line of output for one case line.
pub fn run_case(factory: &Factory, fields: &[String]) -> String {
    let parse = || -> Option<String> {
        let kind = fields.first()?.as_str();
        let vars: Vec<String> = fields
            .get(1)?
            .split(',')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        let rest = &fields[2..];
        let ty = |s: &str| parse_type(s, &vars).map(|t| factory.ty(&t));
        let method = |s: &str| parse_method_type(s, &vars).map(|m| factory.method_type(&m));
        let subst = |pairs: &[String]| -> Option<Substitution> {
            let (mut names, mut types) = (Vec::new(), Vec::new());
            let (mut st, mut it, mut ct) = (None, None, None);
            for p in pairs {
                let (n, src) = p.split_once('=')?;
                let t = ty(src)?;
                match n {
                    "self" => st = Some(t),
                    "instance" => it = Some(t),
                    "class" => ct = Some(t),
                    _ => {
                        names.push(n.to_string());
                        types.push(t);
                    }
                }
            }
            Some(Substitution::build(&names, Some(types), it, ct, st))
        };
        Some(match kind {
            "type" => {
                let t = ty(rest.first()?)?;
                let back = if non_symbol_key(&t) {
                    "raise".to_string()
                } else {
                    (factory.ty(&factory.type_1(&t)) == t).to_string()
                };
                format!(
                    "{t} | level={} | fv={} | back={back}",
                    level(&t.level()),
                    fvs(&t.free_variables())
                )
            }
            "method" => {
                let m: MethodType = method(rest.first()?)?;
                format!("{m} | fv={}", fvs(&m.free_variables()))
            }
            "union" => Ty::union(rest.iter().map(|s| ty(s)).collect::<Option<_>>()?).to_string(),
            "inter" => {
                Ty::intersection(rest.iter().map(|s| ty(s)).collect::<Option<_>>()?).to_string()
            }
            "subst" => ty(rest.first()?)?.subst(&subst(&rest[1..])?).to_string(),
            "msubst" => method(rest.first()?)?
                .subst(&subst(&rest[1..])?)
                .to_string(),
            _ => return None,
        })
    };
    parse().unwrap_or_else(|| "error: parse".to_string())
}

/// Reads every `.rbs` file under `dir` into a stand-in hierarchy.
pub fn declared_from_dir(dir: &std::path::Path) -> Declared {
    let mut sigs: Vec<Signature> = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    let mut files = Vec::new();
    while let Some(p) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&p) else {
            continue;
        };
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "rbs") {
                files.push(path);
            }
        }
    }
    files.sort();
    for f in files {
        if let Some(sig) = std::fs::read_to_string(&f)
            .ok()
            .and_then(|s| parse_signature(&s).ok())
        {
            sigs.push(sig);
        }
    }
    Declared::new(&sigs)
}

/// `scarp steep-types CORE_DIR CASES`.
pub fn main(core: &std::path::Path, cases: &str) -> String {
    let declared = declared_from_dir(core);
    let factory = Factory::new(&declared);
    let mut out = String::new();
    for line in cases.lines().filter(|l| !l.is_empty()) {
        let fields: Vec<String> = line.split('\t').map(unescape).collect();
        out.push_str(&run_case(&factory, &fields));
        out.push('\n');
    }
    out
}

/// Whether Steep's `type_1` raises on `t`: it takes record keys that are
/// symbols only.
fn non_symbol_key(t: &Ty) -> bool {
    let here = matches!(t, Ty::Record(r) if r.elements.iter().any(|(k, _)| !matches!(k, super::ty::Lit::Symbol(_))));
    here || t.each_child().into_iter().any(non_symbol_key)
}

/// One answer line of `scarp steep-subtyping` for one case line.
pub fn run_subtyping_case(declared: &Declared, fields: &[String]) -> String {
    use super::subtyping::result::failure_path;
    use super::subtyping::{Check, CheckResult, Constraints, Relation};

    let parse = || -> Option<String> {
        let (sub, sup) = (fields.first()?, fields.get(1)?);
        let opts: Vec<(&str, &str)> = fields[2..]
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
        let unknowns = list("unknowns");
        let mut vars = list("vars");
        vars.extend(unknowns.iter().cloned());
        let factory = Factory::new(declared);
        let ty = |s: &str| parse_type(s, &vars).map(|t| factory.ty(&t));
        let mut bounds = Vec::new();
        for b in list("bounds") {
            let (n, t) = b.split_once(':')?;
            bounds.push((
                n.to_string(),
                if t.is_empty() { None } else { Some(ty(t)?) },
            ));
        }
        let mut constraints = Constraints::new(&unknowns);
        let relation = Relation::new(ty(sub)?, ty(sup)?);
        let self_type = ty(opt("self").unwrap_or("self"))?;
        let instance_type = ty(opt("instance").unwrap_or("instance"))?;
        let class_type = ty(opt("class").unwrap_or("class"))?;
        let mut checker = Check::new(declared);
        let result = checker.push_variable_bounds(bounds, |c| {
            c.check(
                relation,
                &mut constraints,
                self_type,
                Some(instance_type),
                Some(class_type),
            )
        });
        let mut out = format!("{} success={}", result.class_name(), result.success());
        if let Some(path) = failure_path(&result) {
            let nodes: Vec<String> = path
                .iter()
                .map(|r| format!("{}[{}]", r.class_name(), r.relation()))
                .collect();
            out.push_str(&format!(" path={}", nodes.join(" > ")));
            if let Some(CheckResult::Failure { error, .. }) = path.first().map(|r| &**r) {
                out.push_str(&format!(
                    " error={}: {}",
                    error.class_name(),
                    error.message()
                ));
            }
        }
        if !unknowns.is_empty() {
            out.push_str(&format!(" constraints={constraints}"));
        }
        Some(out)
    };
    parse().unwrap_or_else(|| "error: parse".to_string())
}

/// `scarp steep-subtyping SIGNATURE CASES`.
pub fn subtyping_main(signature: &str, cases: &str) -> String {
    let Ok(sig) = parse_signature(signature) else {
        return "error: signature\n".to_string();
    };
    let declared = Declared::new(&[sig]);
    let mut out = String::new();
    for line in cases.lines().filter(|l| !l.is_empty()) {
        let fields: Vec<String> = line.split('\t').map(String::from).collect();
        out.push_str(&run_subtyping_case(&declared, &fields));
        out.push('\n');
    }
    out
}
