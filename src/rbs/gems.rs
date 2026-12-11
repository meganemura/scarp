//! `Gem::Specification.find_by_name` as `bundle exec steep` sees it, for
//! `EnvironmentLoader.gem_sig_path`: which installed gem a library name
//! means, and so which `sig/` directory it ships.
//!
//! Under Bundler only the gems of the bundle's lockfile are visible, at their
//! locked versions; without a Gemfile every installed gem is, and the newest
//! version wins. scarp does not run Bundler: it reads the lockfile of the
//! Gemfile Bundler would pick (`BUNDLE_GEMFILE`, or the nearest `Gemfile` or
//! `gems.rb` above the working directory) and finds each gem's directory
//! under the gem paths Ruby reports. Groups a bundle leaves out
//! (`BUNDLE_WITHOUT`) and a `BUNDLE_PATH` install are not read: a gem of a
//! left-out group stays visible here.

use std::path::{Path, PathBuf};

/// One gem a lockfile lists: `name (version[-platform])` under a source.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LockedSpec {
    name: String,
    version: String,
    platform: Option<String>,
    source: LockedSource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockedSource {
    Rubygems,
    /// `PATH` with its `remote:`, relative to the Gemfile's directory.
    Path(PathBuf),
    /// `GIT` with its `remote:` and `revision:`.
    Git {
        revision: String,
    },
}

/// A `Gemfile.lock`: its specs and its `DEPENDENCIES`.
#[derive(Clone, Debug, Default)]
pub struct Lockfile {
    specs: Vec<LockedSpec>,
    /// The names under `DEPENDENCIES`, in order: the Gemfile's own dependencies.
    pub dependencies: Vec<String>,
    /// The Gemfile's directory, which `PATH` remotes are relative to.
    pub dir: PathBuf,
}

impl Lockfile {
    pub fn parse(text: &str, dir: PathBuf) -> Lockfile {
        let mut lock = Lockfile {
            dir,
            ..Lockfile::default()
        };
        let mut section = "";
        let mut source = LockedSource::Rubygems;
        let mut remote = String::new();
        for line in text.lines() {
            if !line.starts_with(' ') {
                section = line.trim();
                source = LockedSource::Rubygems;
                remote.clear();
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            let body = line.trim();
            match section {
                "GEM" | "PATH" | "GIT" => {
                    if indent == 2 {
                        if let Some(r) = body.strip_prefix("remote: ") {
                            remote = r.to_string();
                            if section == "PATH" {
                                source = LockedSource::Path(PathBuf::from(r));
                            }
                        } else if let Some(r) = body.strip_prefix("revision: ") {
                            source = LockedSource::Git {
                                revision: r.to_string(),
                            };
                        }
                    } else if indent == 4 {
                        let Some((name, rest)) = body.split_once(" (") else {
                            continue;
                        };
                        let full = rest.trim_end_matches(')');
                        let (version, platform) = split_platform(full);
                        lock.specs.push(LockedSpec {
                            name: name.to_string(),
                            version,
                            platform,
                            source: source.clone(),
                        });
                    }
                }
                "DEPENDENCIES" if indent == 2 => {
                    let name = body
                        .split([' ', '!'])
                        .next()
                        .unwrap_or_default()
                        .to_string();
                    lock.dependencies.push(name);
                }
                _ => {}
            }
        }
        lock
    }

    /// The source of the gem `name`, as `Bundler::Definition#dependencies` gives a
    /// dependency's `source`.
    pub fn source_of(&self, name: &str) -> Option<&LockedSource> {
        self.specs
            .iter()
            .find(|s| s.name == name)
            .map(|s| &s.source)
    }
}

/// `1.17.4-x86_64-linux-gnu` is version `1.17.4` on a platform.
fn split_platform(full: &str) -> (String, Option<String>) {
    match full.split_once('-') {
        Some((v, p)) => (v.to_string(), Some(p.to_string())),
        None => (full.to_string(), None),
    }
}

/// An installed gem: its version and its directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GemSpec {
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
}

/// The gems one `steep` process can see.
#[derive(Clone, Debug, Default)]
pub struct Gems {
    /// `Gem.path`: the directories gems are installed in.
    pub paths: Vec<PathBuf>,
    /// The bundle's lockfile, when Steep runs under Bundler.
    pub lockfile: Option<Lockfile>,
}

/// `Gem::Version#<=>` on the segments scarp meets: numbers compare as numbers, and a version
/// with a letter segment (a prerelease) sorts before the release of the same numbers.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    fn segments(v: &str) -> Vec<Result<u64, String>> {
        v.split('.')
            .map(|s| s.parse::<u64>().map_err(|_| s.to_string()))
            .collect()
    }
    let (sa, sb) = (segments(a), segments(b));
    let n = sa.len().max(sb.len());
    for i in 0..n {
        let x = sa.get(i).cloned().unwrap_or(Ok(0));
        let y = sb.get(i).cloned().unwrap_or(Ok(0));
        let ord = match (&x, &y) {
            (Ok(x), Ok(y)) => x.cmp(y),
            (Err(_), Ok(_)) => std::cmp::Ordering::Less,
            (Ok(_), Err(_)) => std::cmp::Ordering::Greater,
            (Err(x), Err(y)) => x.cmp(y),
        };
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    std::cmp::Ordering::Equal
}

/// The platforms of this machine that a gem's platform suffix may name.
fn local_platform(platform: &str) -> bool {
    let arch = std::env::consts::ARCH;
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = if os == "darwin" && arch == "aarch64" {
        "arm64"
    } else {
        arch
    };
    platform.starts_with(&format!("{arch}-{os}")) || platform == format!("universal-{os}")
}

impl Gems {
    /// The gems `steep` sees when run from `cwd`: the bundle's when a Gemfile is found.
    pub fn discover(paths: Vec<PathBuf>, cwd: &Path) -> Gems {
        let gemfile = match std::env::var_os("BUNDLE_GEMFILE") {
            Some(g) if !g.is_empty() => Some(cwd.join(g)),
            _ => cwd.ancestors().find_map(|dir| {
                ["gems.rb", "Gemfile"]
                    .iter()
                    .map(|n| dir.join(n))
                    .find(|p| p.is_file())
            }),
        };
        let lockfile = gemfile.and_then(|g| {
            let lock = if g.file_name().is_some_and(|n| n == "gems.rb") {
                g.with_file_name("gems.locked")
            } else {
                PathBuf::from(format!("{}.lock", g.display()))
            };
            let text = std::fs::read_to_string(&lock).ok()?;
            Some(Lockfile::parse(
                &text,
                g.parent().map(Path::to_path_buf).unwrap_or_default(),
            ))
        });
        Gems { paths, lockfile }
    }

    /// `Gem::Specification.find_by_name(name, *requirements)`, where a version is the
    /// requirement `= version`.
    pub fn find_by_name(&self, name: &str, version: Option<&str>) -> Option<GemSpec> {
        match &self.lockfile {
            Some(lock) => {
                let mut candidates: Vec<&LockedSpec> =
                    lock.specs.iter().filter(|s| s.name == name).collect();
                // Bundler picks the variant built for this platform over the plain gem.
                candidates.sort_by_key(|s| s.platform.is_none());
                for spec in candidates {
                    if version.is_some_and(|v| compare_versions(v, &spec.version).is_ne()) {
                        continue;
                    }
                    if spec.platform.as_deref().is_some_and(|p| !local_platform(p)) {
                        continue;
                    }
                    if let Some(dir) = self.locked_dir(lock, spec) {
                        return Some(GemSpec {
                            name: name.to_string(),
                            version: spec.version.clone(),
                            dir,
                        });
                    }
                }
                None
            }
            None => self.newest_installed(name, version),
        }
    }

    fn locked_dir(&self, lock: &Lockfile, spec: &LockedSpec) -> Option<PathBuf> {
        match &spec.source {
            LockedSource::Path(remote) => Some(lock.dir.join(remote)),
            LockedSource::Git { revision } => {
                let short: String = revision.chars().take(12).collect();
                self.paths
                    .iter()
                    .flat_map(|p| std::fs::read_dir(p.join("bundler/gems")).ok())
                    .flatten()
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .find(|p| {
                        p.file_name()
                            .is_some_and(|n| n.to_string_lossy().ends_with(&format!("-{short}")))
                    })
            }
            LockedSource::Rubygems => {
                let full = match &spec.platform {
                    Some(p) => format!("{}-{}-{}", spec.name, spec.version, p),
                    None => format!("{}-{}", spec.name, spec.version),
                };
                self.paths
                    .iter()
                    .map(|p| p.join("gems").join(&full))
                    .find(|d| d.is_dir())
            }
        }
    }

    /// Without a bundle: every installed spec of the name on this platform, the newest first.
    fn newest_installed(&self, name: &str, version: Option<&str>) -> Option<GemSpec> {
        let mut found: Vec<GemSpec> = Vec::new();
        for path in &self.paths {
            for specs in [
                path.join("specifications"),
                path.join("specifications/default"),
            ] {
                let Ok(rd) = std::fs::read_dir(&specs) else {
                    continue;
                };
                for e in rd.filter_map(|e| e.ok()) {
                    let file = e.file_name().to_string_lossy().into_owned();
                    let Some(full) = file.strip_suffix(".gemspec") else {
                        continue;
                    };
                    let Some(rest) = full.strip_prefix(&format!("{name}-")) else {
                        continue;
                    };
                    if !rest.starts_with(|c: char| c.is_ascii_digit()) {
                        continue;
                    }
                    let (v, platform) = split_platform(rest);
                    if platform.as_deref().is_some_and(|p| !local_platform(p)) {
                        continue;
                    }
                    if version.is_some_and(|w| compare_versions(w, &v).is_ne()) {
                        continue;
                    }
                    found.push(GemSpec {
                        name: name.to_string(),
                        version: v,
                        dir: path.join("gems").join(full),
                    });
                }
            }
        }
        found.sort_by(|a, b| compare_versions(&a.version, &b.version));
        found.pop()
    }

    /// `EnvironmentLoader.gem_sig_path`: the gem and its `sig/` directory, when it has one.
    pub fn sig_path(&self, name: &str, version: Option<&str>) -> Option<(GemSpec, PathBuf)> {
        let spec = self.find_by_name(name, version)?;
        let sig = spec.dir.join("sig");
        sig.is_dir().then_some((spec, sig))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_specs_sources_and_dependencies() {
        let text = "PATH\n  remote: .\n  specs:\n    steep (2.1.0)\n      rbs (~> 4.2)\n\nGEM\n  remote: https://rubygems.org/\n  specs:\n    prism (1.9.0)\n    ffi (1.17.4-x86_64-linux-gnu)\n\nDEPENDENCIES\n  rake\n  steep!\n  minitest (~> 5.25)\n";
        let lock = Lockfile::parse(text, PathBuf::from("/p"));
        assert_eq!(lock.dependencies, vec!["rake", "steep", "minitest"]);
        assert_eq!(
            lock.source_of("steep"),
            Some(&LockedSource::Path(PathBuf::from(".")))
        );
        assert_eq!(lock.source_of("prism"), Some(&LockedSource::Rubygems));
        assert_eq!(lock.specs[2].platform.as_deref(), Some("x86_64-linux-gnu"));
        assert_eq!(lock.source_of("rbs"), None);
    }

    #[test]
    fn orders_versions_as_gem_version() {
        use std::cmp::Ordering::*;
        assert_eq!(compare_versions("1.10.0", "1.9.0"), Greater);
        assert_eq!(compare_versions("2.0.0.pre1", "2.0.0"), Less);
        assert_eq!(compare_versions("3.0", "3.0.0"), Equal);
    }
}
