//! The text `scarp rbs-definitions` prints: an environment's ancestors and
//! definitions, or the errors building them raises, in the form
//! `test/support/rbs_definitions.rb` prints from the rbs gem, so the two
//! compare line by line. It is a debugging view, not a checker output.

use std::path::{Path, PathBuf};

use super::ast::{Annotation, Decl, Member, TypeName};
use super::builder::DefinitionBuilder;
use super::definition::{Ancestor, AncestorSource, Definition, Method};
use super::env::{Environment, decl_type_params};
use super::errors::{Location, RbsError, location_to_s};
use super::loader::{LoadError, Loader, read_signature};
use super::types::{self, Namespace};

fn loc(l: Option<Location>, env: &Environment) -> String {
    match l {
        Some(l) => location_to_s(&l, env),
        None => "-".into(),
    }
}

fn ancestor(a: &Ancestor, env: &Environment) -> String {
    match a {
        Ancestor::Instance { name, args, source } => {
            let src = match source {
                AncestorSource::None => String::new(),
                AncestorSource::Super => " (super)".into(),
                AncestorSource::Include(m) => {
                    format!(" (include {})", loc(Some(m.location()), env))
                }
                AncestorSource::Extend(m) => format!(" (extend {})", loc(Some(m.location()), env)),
                AncestorSource::Prepend(m) => {
                    format!(" (prepend {})", loc(Some(m.location()), env))
                }
                AncestorSource::SelfType(l) => format!(" (self {})", loc(Some(*l), env)),
            };
            if args.is_empty() {
                format!("{name}{src}")
            } else {
                let a: Vec<String> = args.iter().map(|t| types::type_to_s(t, 0)).collect();
                format!("{name}[{}]{src}", a.join(", "))
            }
        }
        Ancestor::Singleton { name, .. } => format!("singleton({name})"),
    }
}

fn annotations(a: &[Annotation]) -> String {
    a.iter().map(|a| format!(" %a{{{}}}", a.string)).collect()
}

fn method_lines(out: &mut Vec<String>, name: &str, m: &Method, env: &Environment) {
    let mut head = format!("  {name} {}", m.accessibility.as_str());
    head.push_str(&format!(
        " defined_in={} implemented_in={}",
        m.defined_in(),
        m.implemented_in().map(|n| n.to_s()).unwrap_or("-".into())
    ));
    head.push_str(&format!(
        " super={}",
        m.super_method
            .as_ref()
            .map(|s| s.defined_in().to_s())
            .unwrap_or("-".into())
    ));
    if let Some(a) = &m.alias_of {
        let defs: Vec<String> = a
            .defs
            .iter()
            .map(|d| format!("{}: {}", d.defined_in, types::method_type_to_s(&d.ty)))
            .collect();
        head.push_str(&format!(" alias_of=({})", defs.join(" | ")));
    }
    if let Some(am) = &m.alias_member
        && let Member::Alias { old_name, .. } = am.member()
    {
        head.push_str(&format!(" alias_member={old_name}"));
    }
    head.push_str(&annotations(&m.annotations));
    out.push(head);
    for d in &m.defs {
        out.push(format!(
            "    {} @{} in={} impl={}{}",
            types::method_type_to_s(&d.ty),
            loc(Some(d.member.location()), env),
            d.defined_in,
            d.implemented_in
                .as_ref()
                .map(|n| n.to_s())
                .unwrap_or("-".into()),
            annotations(&d.overload_annotations)
        ));
    }
}

fn definition_lines(out: &mut Vec<String>, label: &str, d: &Definition, env: &Environment) {
    out.push(label.to_string());
    let mut names: Vec<&std::sync::Arc<str>> = d.methods.keys().collect();
    names.sort();
    for n in names {
        method_lines(out, n, d.methods.get(n).unwrap(), env);
    }
    for vars in [&d.instance_variables, &d.class_variables] {
        let mut names: Vec<&String> = vars.keys().collect();
        names.sort();
        for n in names {
            let v = vars.get(n).unwrap();
            out.push(format!(
                "  {n}: {} declared_in={}",
                types::type_to_s(&v.ty, 0),
                v.declared_in
            ));
        }
    }
}

fn guard(out: &mut Vec<String>, label: &str, env: &Environment, r: Result<(), Box<RbsError>>) {
    if let Err(e) = r {
        if e.is_rbs_error() {
            out.push(format!(
                "{label} error: {} {} {}",
                e.class_name(),
                loc(e.location(), env),
                e.message(env)
            ));
        } else {
            out.push(format!("{label} error: {}", e.class_name()));
        }
    }
}

/// The definitions of every name in `env`, sorted.
pub fn dump(env: &Environment) -> Vec<String> {
    let builder = DefinitionBuilder::new(env);
    let ab = builder.ancestor_builder();
    let mut out = Vec::new();
    let mut names: Vec<&TypeName> = env
        .class_decls
        .keys()
        .chain(env.interface_decls.keys())
        .collect();
    names.sort_by_key(|n| n.to_s());
    let join = |v: &[Ancestor]| {
        v.iter()
            .map(|a| ancestor(a, env))
            .collect::<Vec<_>>()
            .join(", ")
    };
    for name in names {
        if name.is_interface() {
            out.push(format!("== {name} interface"));
            let r = ab.interface_ancestors(name).map(|a| {
                out.push(format!("ancestors: {}", join(&a.ancestors)));
            });
            guard(&mut out, "ancestors", env, r);
            let mut lines = Vec::new();
            let r = builder
                .build_interface(name)
                .map(|d| definition_lines(&mut lines, "interface", &d, env));
            out.append(&mut lines);
            guard(&mut out, "interface", env, r);
        } else {
            let kind = if env.class_decl(name) {
                "class"
            } else {
                "module"
            };
            out.push(format!("== {name} {kind}"));
            let r = ab.instance_ancestors(name).map(|a| {
                out.push(format!("instance ancestors: {}", join(&a.ancestors)));
            });
            guard(&mut out, "instance ancestors", env, r);
            let r = ab.singleton_ancestors(name).map(|a| {
                out.push(format!("singleton ancestors: {}", join(&a.ancestors)));
            });
            guard(&mut out, "singleton ancestors", env, r);
            let mut lines = Vec::new();
            let r = builder
                .build_instance(name)
                .map(|d| definition_lines(&mut lines, "instance", &d, env));
            out.append(&mut lines);
            guard(&mut out, "instance", env, r);
            let r = builder
                .build_singleton(name)
                .map(|d| definition_lines(&mut lines, "singleton", &d, env));
            out.append(&mut lines);
            guard(&mut out, "singleton", env, r);
        }
    }
    let mut aliases: Vec<&TypeName> = env.type_alias_decls.keys().collect();
    aliases.sort_by_key(|n| n.to_s());
    for name in aliases {
        let params: Vec<_> = decl_type_params(&env.type_alias_decls.get(name).unwrap().decl)
            .iter()
            .map(|p| types::var(&p.name))
            .collect();
        let r = builder.expand_alias2(name, &params).map(|t| {
            out.push(format!("== {name} alias = {}", types::type_to_s(&t, 0)));
        });
        guard(&mut out, &format!("== {name} alias"), env, r);
    }
    let mut class_aliases: Vec<&TypeName> = env.class_alias_decls.keys().collect();
    class_aliases.sort_by_key(|n| n.to_s());
    for name in class_aliases {
        out.push(format!(
            "== {name} class alias = {}",
            env.normalize_module_name(name)
        ));
    }
    let mut constants: Vec<&TypeName> = env.constant_decls.keys().collect();
    constants.sort_by_key(|n| n.to_s());
    for name in constants {
        if let Decl::Constant { ty, .. } = env.constant_decls.get(name).unwrap().decl.as_ref() {
            out.push(format!("== {name} constant: {}", types::type_to_s(ty, 0)));
        }
    }
    let mut globals: Vec<&String> = env.global_decls.keys().collect();
    globals.sort();
    for name in globals {
        if let Decl::Global { ty, .. } = env.global_decls.get(name).unwrap().decl.as_ref() {
            out.push(format!("== {name} global: {}", types::type_to_s(ty, 0)));
        }
    }
    out
}

/// Collects the class, module, interface, and alias names a file declares.
fn declared_names(decl: &Decl, prefix: &Namespace, out: &mut Vec<TypeName>) {
    match decl {
        Decl::Class { name, members, .. } | Decl::Module { name, members, .. } => {
            let name = name.with_prefix(prefix);
            out.push(name.clone());
            for m in members {
                if let Member::Decl(d) = m {
                    declared_names(d, &name.to_namespace(), out);
                }
            }
        }
        Decl::Interface { name, .. } | Decl::TypeAlias { name, .. } => {
            out.push(name.with_prefix(prefix))
        }
        _ => {}
    }
}

/// The errors, in the order of Steep's signature service: loading, type
/// parameters, then every build of each name the `sigs` files declare.
pub fn errors(loader: &mut Loader, sigs: &[PathBuf]) -> Result<Vec<String>, LoadError> {
    let mut out = Vec::new();
    let mut env = Environment::new();
    let mut loading_errors = false;
    let own: Vec<PathBuf> = {
        let mut own_files = Vec::new();
        for s in sigs {
            let p: &Path = s;
            if p.is_file() {
                own_files.push(p.to_path_buf());
            }
        }
        own_files
    };
    let mut own_decls: Vec<Decl> = Vec::new();
    for path in loader.signature_files()? {
        let (file, sig) = read_signature(&path, env.files.len())?;
        if own.contains(&path) || sigs.iter().any(|s| s.is_dir() && path.starts_with(s)) {
            own_decls.extend(sig.decls.iter().cloned());
        }
        if let Err(e) = env.add_source(file, sig) {
            loading_errors = true;
            if let RbsError::DuplicatedDeclaration { decls, .. } = &*e {
                out.push(format!(
                    "load error: {} {} {}",
                    e.class_name(),
                    loc(decls.first().copied(), &env),
                    e.message(&env)
                ));
            }
            if let RbsError::GenericParameterMismatch { location, .. } = &*e {
                out.push(format!(
                    "load error: {} {} {}",
                    e.class_name(),
                    loc(Some(*location), &env),
                    e.message(&env)
                ));
            }
        }
    }
    if let Err(e) = env.validate_type_params() {
        loading_errors = true;
        if let RbsError::GenericParameterMismatch { location, .. } = &*e {
            out.push(format!(
                "load error: {} {} {}",
                e.class_name(),
                loc(Some(*location), &env),
                e.message(&env)
            ));
        }
    }
    if loading_errors {
        return Ok(out);
    }
    let env = env.resolve_type_names().map_err(LoadError::Environment)?;
    let builder = DefinitionBuilder::new(&env);
    let ab = builder.ancestor_builder();
    let mut names = Vec::new();
    for d in &own_decls {
        declared_names(d, &Namespace::root(), &mut names);
    }
    let mut seen = Vec::new();
    for name in names {
        if seen.contains(&name) {
            continue;
        }
        seen.push(name.clone());
        let g = |out: &mut Vec<String>, op: &str, r: Result<(), Box<RbsError>>| {
            guard(out, &format!("{name} {op}"), &env, r)
        };
        if name.is_interface() {
            g(
                &mut out,
                "one_interface_ancestors",
                ab.one_interface_ancestors(&name).map(|_| ()),
            );
            g(
                &mut out,
                "interface_ancestors",
                ab.interface_ancestors(&name).map(|_| ()),
            );
            g(
                &mut out,
                "build_interface",
                builder.build_interface(&name).map(|_| ()),
            );
        } else if name.is_alias() {
            g(
                &mut out,
                "expand_alias",
                builder.expand_alias1(&name).map(|_| ()),
            );
        } else {
            g(
                &mut out,
                "one_instance_ancestors",
                ab.one_instance_ancestors(&name).map(|_| ()),
            );
            g(
                &mut out,
                "one_singleton_ancestors",
                ab.one_singleton_ancestors(&name).map(|_| ()),
            );
            g(
                &mut out,
                "instance_ancestors",
                ab.instance_ancestors(&name).map(|_| ()),
            );
            g(
                &mut out,
                "singleton_ancestors",
                ab.singleton_ancestors(&name).map(|_| ()),
            );
            g(
                &mut out,
                "build_instance",
                builder.build_instance(&name).map(|_| ()),
            );
            g(
                &mut out,
                "build_singleton",
                builder.build_singleton(&name).map(|_| ()),
            );
        }
    }
    Ok(out)
}
