//! The `"targets"` array of `scarp check --format=json`: what the Steepfile says of each
//! target, as Steep's `Project` reads it. The Ruby files the target type checks, the signature
//! files it owns, the library directories its environment loader reads
//! (`Target#new_env_loader`'s `each_dir`), and the state of its rbs collection with the message
//! `DriverHelper#load_config` prints when the collection cannot be used.
//!
//! The boundary: it reads the Steepfile and the file system, and loads no signature. Which
//! files a target owns is `check`'s and `signature::service`'s; which directories a library
//! comes from is `rbs::loader`'s.

use std::path::{Path, PathBuf};

use crate::json_output::{optional, string};
use crate::project::Steepfile;
use crate::rbs::loader::{
    CollectionLockfile, LibrarySources, LoadError, Loader, TargetLibraries, lockfile_path_of,
};

/// `Options#load_collection_lock`'s outcome, as `load_config` reports it.
struct Collection {
    config: PathBuf,
    lockfile: PathBuf,
    /// `installed`, `config_missing`, `lockfile_missing`, `broken`, or `not_installed`.
    status: &'static str,
    /// The first line of the error `load_config` prints; `None` when installed.
    message: Option<String>,
    /// `Lockfile#fullpath`, where the lockfile could be read.
    directory: Option<PathBuf>,
    lockfile_read: Option<CollectionLockfile>,
}

fn collection(config: &Path) -> Collection {
    let lockfile = lockfile_path_of(config);
    let mut out = Collection {
        config: config.to_path_buf(),
        lockfile: lockfile.clone(),
        status: "installed",
        message: None,
        directory: None,
        lockfile_read: None,
    };
    if !config.is_file() {
        out.status = "config_missing";
        out.message = Some(format!(
            "rbs-collection configuration is missing: `{}`",
            config.display()
        ));
    } else if !lockfile.is_file() {
        out.status = "lockfile_missing";
        out.message = Some(format!(
            "Run `rbs collection install` to generate missing lockfile: `{}`",
            lockfile.display()
        ));
    } else {
        match CollectionLockfile::read(&lockfile) {
            Err(_) => {
                out.status = "broken";
                out.message = Some("rbs-collection setup is broken:".to_string());
            }
            Ok(l) => {
                out.directory = Some(l.fullpath());
                if !l.available() {
                    // `steep check` installs it then; scarp reaches no network.
                    out.status = "not_installed";
                    out.message =
                        Some("Run `rbs collection install` to set up RBS files for gems".into());
                } else {
                    out.lockfile_read = Some(l);
                }
            }
        }
    }
    out
}

/// An absolute path, as Steep's `Project#absolute_path` makes every path of the Steepfile
/// absolute from its directory, which is absolute itself.
fn path_string(p: &Path) -> String {
    let absolute = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    crate::project::steepfile::clean(&absolute)
        .to_string_lossy()
        .into_owned()
}

/// The `"targets"` array.
pub fn targets(project: &Steepfile, sources: &LibrarySources) -> String {
    let ruby = crate::check::ruby_paths(project);
    let signatures = crate::signature::service::signature_paths(project);
    let mut out = String::from("[");
    for (index, target) in project.targets.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("\n{\"name\":");
        string(&mut out, &target.name);
        for (field, list) in [("source_files", &ruby), ("signature_files", &signatures)] {
            let mut paths: Vec<&str> = list
                .iter()
                .filter(|(_, owner)| *owner == index)
                .map(|(p, _)| p.as_str())
                .collect();
            paths.sort_unstable();
            out.push_str(&format!(",\"{field}\":["));
            for (i, p) in paths.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                string(&mut out, p);
            }
            out.push(']');
        }
        let options = project.options_of(target);
        let collection = options.collection_config_path.as_deref().map(collection);
        let absolute = |p: &PathBuf| project.absolute_path(p);
        let repo_paths: Vec<PathBuf> = options.repo_paths.iter().map(absolute).collect();
        let core_root = options.core_root.as_ref().map(absolute);
        let stdlib_root = options.stdlib_root.as_ref().map(absolute);
        let libraries = TargetLibraries {
            libraries: &options.libraries,
            repo_paths: &repo_paths,
            core_root: core_root.as_deref(),
            stdlib_root: stdlib_root.as_deref(),
            collection: collection.as_ref().and_then(|c| c.lockfile_read.as_ref()),
        };
        let dirs = Loader::for_target(&sources.rbs_dir, sources.gems.clone(), &libraries)
            .and_then(|mut loader| loader.each_dir());
        match dirs {
            Ok(dirs) => {
                out.push_str(",\"libraries\":[");
                for (i, (lib, dir)) in dirs.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str("{\"name\":");
                    string(&mut out, lib.as_ref().map_or("core", |l| l.name.as_str()));
                    out.push_str(",\"version\":");
                    optional(&mut out, &lib.as_ref().and_then(|l| l.version.clone()));
                    out.push_str(",\"path\":");
                    string(&mut out, &path_string(dir));
                    out.push('}');
                }
                out.push_str("],\"library_error\":null");
            }
            Err(e) => {
                out.push_str(",\"libraries\":null,\"library_error\":");
                let message = match e {
                    LoadError::UnknownLibrary(lib) => format!(
                        "Cannot find type definitions for library: {} ({})",
                        lib.name,
                        lib.version.as_deref().unwrap_or("[nil]")
                    ),
                    e => format!("{e:?}"),
                };
                string(&mut out, &message);
            }
        }
        out.push_str(",\"collection\":");
        match &collection {
            None => out.push_str("null"),
            Some(c) => {
                out.push_str("{\"config\":");
                string(&mut out, &path_string(&c.config));
                out.push_str(",\"lockfile\":");
                string(&mut out, &path_string(&c.lockfile));
                out.push_str(",\"status\":");
                string(&mut out, c.status);
                out.push_str(",\"message\":");
                optional(&mut out, &c.message);
                out.push_str(",\"directory\":");
                optional(&mut out, &c.directory.as_deref().map(path_string));
                out.push('}');
            }
        }
        out.push('}');
    }
    out.push_str("\n]");
    out
}
