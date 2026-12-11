//! `Steep::Drivers::Utils::JobsOption`, with `steep check`'s handling of `--jobs` and of the
//! `CI` environment variable: how many type check workers `steep check` starts. scarp runs no
//! worker processes, but each Steep worker numbers its fresh type variables on its own, so the
//! count decides the names Steep prints.
//!
//! The boundary: it reads the processor count of the machine and the environment; it starts
//! nothing.

/// `JobsOption`: `jobs_count` is `--jobs`, when given.
#[derive(Clone, Debug, Default)]
pub struct JobsOption {
    pub jobs_count: Option<usize>,
}

impl JobsOption {
    /// `handle_jobs_option`'s `-j N`: a count that is not above zero is ignored, so the
    /// default stays.
    pub fn set_from_option(&mut self, value: &str) -> Result<(), String> {
        let n: i64 = value
            .trim()
            .parse()
            .map_err(|_| format!("invalid argument: --jobs={value}"))?;
        if n > 0 {
            self.jobs_count = Some(n as usize);
        }
        Ok(())
    }

    /// `default_jobs_count`: `Concurrent.physical_processor_count` (the modifier of
    /// `steep check` is 0).
    pub fn default_jobs_count() -> usize {
        physical_processor_count()
    }

    /// `jobs_count_value`: at least 1.
    pub fn jobs_count_value(&self) -> usize {
        self.jobs_count
            .unwrap_or_else(Self::default_jobs_count)
            .max(1)
    }

    /// `setup_jobs_for_ci`: with `CI` set and no `--jobs`, at most 2 workers.
    pub fn setup_for_ci(&mut self, ci: bool) {
        if ci && self.jobs_count.is_none() {
            self.jobs_count = Some(Self::default_jobs_count().min(2));
        }
    }
}

/// `Concurrent.physical_processor_count` of concurrent-ruby 1.3: on Linux the distinct
/// `physical id`/`core id` pairs of `/proc/cpuinfo`, on macOS `hw.physicalcpu`, and the
/// logical count where neither says anything.
pub fn physical_processor_count() -> usize {
    let ppc = if cfg!(target_os = "linux") {
        match std::fs::read_to_string("/proc/cpuinfo") {
            Ok(text) => match cpuinfo_cores(&text) {
                Some(n) => n,
                // concurrent-ruby rescues the error of its own parse and answers 1.
                None => return 1,
            },
            Err(_) => return 1,
        }
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "hw.physicalcpu"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
            .unwrap_or(0)
    } else {
        processor_count()
    };
    if ppc > 0 { ppc } else { processor_count() }
}

/// `Etc.nprocessors`. `available_parallelism` also honours a cgroup CPU quota, which
/// `Etc.nprocessors` does not; the two differ only on a machine whose `/proc/cpuinfo` names no
/// cores and whose CPU time is capped.
fn processor_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

/// The Linux branch of `compute_physical_processor_count`. `None` is the `TypeError` Ruby
/// raises on a `core id` line before any `physical id` line, where `phy` is still the integer
/// 0 and `0 + ":"` fails.
fn cpuinfo_cores(text: &str) -> Option<usize> {
    let mut cores: Vec<String> = Vec::new();
    let mut phy: Option<String> = None;
    for line in text.lines() {
        let digits = || -> String {
            line.chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(|c| c.is_ascii_digit())
                .collect()
        };
        if line.starts_with("physical id") {
            phy = Some(digits());
        } else if line.starts_with("core id") {
            let cid = format!("{}:{}", phy.as_ref()?, digits());
            if !cores.contains(&cid) {
                cores.push(cid);
            }
        }
    }
    Some(cores.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cores_are_distinct_physical_and_core_id_pairs() {
        let text = "processor\t: 0\nphysical id\t: 0\ncore id\t\t: 0\n\nprocessor\t: 1\nphysical id\t: 0\ncore id\t\t: 0\n\nprocessor\t: 2\nphysical id\t: 1\ncore id\t\t: 0\n";
        assert_eq!(cpuinfo_cores(text), Some(2));
        assert_eq!(cpuinfo_cores("processor\t: 0\n"), Some(0));
        assert_eq!(cpuinfo_cores("core id\t: 0\nphysical id\t: 0\n"), None);
    }

    #[test]
    fn jobs_below_one_keep_the_default() {
        let mut option = JobsOption::default();
        option.set_from_option("0").unwrap();
        assert_eq!(option.jobs_count, None);
        option.set_from_option("3").unwrap();
        assert_eq!(option.jobs_count_value(), 3);
        assert!(option.set_from_option("x").is_err());
    }
}
