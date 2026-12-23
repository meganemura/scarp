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
//! (`BUNDLE_WITHOUT`) are not read: a gem of a left-out group stays visible
//! here. A bundle installed into a directory of its own (`bundle config set
//! path`) is read: Bundler puts that directory in `Gem.path`, and the Ruby
//! scarp asks, started without Bundler, does not report it.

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
    /// `ruby_version` is `RbConfig::CONFIG["ruby_version"]`, which names the directory a
    /// bundle's own path keeps its gems in; without it `paths` is taken as Bundler's already.
    pub fn discover(mut paths: Vec<PathBuf>, cwd: &Path, ruby_version: Option<&str>) -> Gems {
        let gemfile = match std::env::var_os("BUNDLE_GEMFILE") {
            Some(g) if !g.is_empty() => Some(cwd.join(g)),
            _ => cwd.ancestors().find_map(|dir| {
                ["gems.rb", "Gemfile"]
                    .iter()
                    .map(|n| dir.join(n))
                    .find(|p| p.is_file())
            }),
        };
        if let (Some(g), Some(version)) = (&gemfile, ruby_version) {
            let root = g.parent().map(Path::to_path_buf).unwrap_or_default();
            if let Some(bundle) = bundle_path(&BundleSettings::read(&root), &root, version) {
                paths.insert(0, bundle);
            }
        }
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

    /// A lock on rbs covers core and stdlib as well as the gem's own sig/.
    /// Only the absence of a lock allows the reference signatures to be used.
    pub fn locked_rbs_dir(&self) -> Result<Option<PathBuf>, String> {
        let Some(spec) = self
            .lockfile
            .as_ref()
            .and_then(|lock| lock.specs.iter().find(|s| s.name == "rbs"))
        else {
            return Ok(None);
        };
        let version = &spec.version;
        if !matches!(version.as_str(), "4.2.0" | "4.3.0" | "4.4.0") {
            return Err(format!(
                "the bundle locks rbs {version}; scarp supports 4.2.0, 4.3.0, and 4.4.0 (set SCARP_RBS_DIR to choose signatures explicitly)"
            ));
        }
        self.find_by_name("rbs", Some(version))
            .filter(|gem| gem.dir.join("core").is_dir() && gem.dir.join("stdlib").is_dir())
            .map(|gem| Some(gem.dir))
            .ok_or_else(|| format!(
                "cannot find core and stdlib for locked rbs {version} (run bundle install or set SCARP_RBS_DIR)"
            ))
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

type Settings = std::collections::HashMap<String, String>;

/// The `Bundler::Settings` levels that decide where a bundle is installed, in Bundler's order
/// of precedence: the application's `.bundle/config`, the `BUNDLE_*` variables, then the
/// user's `~/.bundle/config`.
#[derive(Clone, Debug, Default)]
pub struct BundleSettings {
    levels: Vec<Settings>,
}

impl BundleSettings {
    /// `Bundler.settings` for the Gemfile in `root`.
    pub fn read(root: &Path) -> BundleSettings {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let local = match env("BUNDLE_APP_CONFIG") {
            Some(dir) => root.join(dir).join("config"),
            None => root.join(".bundle/config"),
        };
        let global = env("BUNDLE_CONFIG")
            .or_else(|| env("BUNDLE_USER_CONFIG"))
            .map(PathBuf::from)
            .or_else(|| env("BUNDLE_USER_HOME").map(|h| PathBuf::from(h).join("config")))
            .or_else(|| env("HOME").map(|h| PathBuf::from(h).join(".bundle/config")));
        let file = |p: Option<PathBuf>| {
            p.and_then(|p| std::fs::read_to_string(p).ok())
                .map(|t| Self::parse(&t))
                .unwrap_or_default()
        };
        let vars = std::env::vars()
            .filter(|(k, _)| k.starts_with("BUNDLE_"))
            .collect();
        BundleSettings {
            levels: vec![file(Some(local)), vars, file(global)],
        }
    }

    /// A config file: Bundler writes it as YAML, one `KEY: "value"` per line.
    pub fn parse(text: &str) -> Settings {
        text.lines()
            .filter_map(|line| {
                let (k, v) = line.split_once(':')?;
                let k = k.trim();
                k.starts_with("BUNDLE_").then(|| {
                    let v = v.trim();
                    let v = v
                        .strip_prefix('"')
                        .and_then(|v| v.strip_suffix('"'))
                        .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                        .unwrap_or(v);
                    (k.to_string(), v.to_string())
                })
            })
            .collect()
    }

    pub fn from_levels(levels: Vec<Settings>) -> BundleSettings {
        BundleSettings { levels }
    }
}

/// `Bundler.bundle_path` when the bundle has a directory of its own (`Settings#path` with an
/// explicit path, or `deployment`), and `None` when it uses the system's gems.
pub fn bundle_path(settings: &BundleSettings, root: &Path, ruby_version: &str) -> Option<PathBuf> {
    // `Settings#path`: the first level that says anything about the path decides.
    for level in &settings.levels {
        let path = level.get("BUNDLE_PATH");
        let system = level.get("BUNDLE_PATH__SYSTEM");
        let disabled_shared = level.get("BUNDLE_DISABLE_SHARED_GEMS");
        if path.is_none() && system.is_none() && disabled_shared.is_none() {
            continue;
        }
        let system_path =
            system.is_some_and(|v| v == "true") || disabled_shared.is_some_and(|v| v == "false");
        return match path {
            Some(p) if !system_path => Some(root.join(p).join("ruby").join(ruby_version)),
            _ => None,
        };
    }
    settings
        .levels
        .iter()
        .find_map(|l| l.get("BUNDLE_DEPLOYMENT"))
        .is_some_and(|v| v == "true")
        .then(|| root.join("vendor/bundle/ruby").join(ruby_version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_bundle_installed_in_its_own_directory() {
        let root = Path::new("/app");
        let local = BundleSettings::parse("---\nBUNDLE_PATH: \"vendor/b\"\n");
        let s = BundleSettings::from_levels(vec![local.clone(), Default::default()]);
        assert_eq!(
            bundle_path(&s, root, "3.3.0"),
            Some(PathBuf::from("/app/vendor/b/ruby/3.3.0"))
        );
        let system = BundleSettings::parse("BUNDLE_PATH__SYSTEM: \"true\"\n");
        let s = BundleSettings::from_levels(vec![system, local]);
        assert_eq!(bundle_path(&s, root, "3.3.0"), None);
        let deploy = BundleSettings::parse("BUNDLE_DEPLOYMENT: \"true\"\n");
        let s = BundleSettings::from_levels(vec![deploy]);
        assert_eq!(
            bundle_path(&s, root, "3.3.0"),
            Some(PathBuf::from("/app/vendor/bundle/ruby/3.3.0"))
        );
        let s = BundleSettings::from_levels(vec![Default::default()]);
        assert_eq!(bundle_path(&s, root, "3.3.0"), None);
    }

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
