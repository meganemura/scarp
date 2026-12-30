//! `scarp coverage`: how many of the places that give a value have a type, by kind of place, over
//! the Ruby files of a check. `docs/coverage.md` says what a place is and what each column means.
//!
//! The boundary: it adds up the rows `json_values` made and prints them. It decides neither what
//! a place is nor how much a type says.

use crate::check::Checked;
use crate::json_facts::{RubyFacts, Status};
use crate::json_values::{Kind, State};

type Counts = [usize; State::ALL.len()];

#[derive(Default)]
pub struct Coverage {
    kinds: [Counts; Kind::ALL.len()],
    files: usize,
    /// The files with no typing, whose places nobody can count.
    unread: Vec<(String, &'static str)>,
}

impl Coverage {
    pub fn of(checked: &[Checked]) -> Coverage {
        let mut out = Coverage::default();
        let mut seen = crate::hashed::HashSet::default();
        for c in checked {
            // A file that two targets list is checked once.
            if let Some(facts) = &c.facts
                && seen.insert(c.path.as_str())
            {
                out.add(&c.path, facts);
            }
        }
        out
    }

    fn add(&mut self, path: &str, facts: &RubyFacts) {
        self.files += 1;
        if facts.status != Status::Typed {
            // The reasons of `docs/json-output.md`, as `signature_error`.
            let reason = facts.unchecked.first().map_or("no_data", |u| u.reason);
            self.unread.push((path.to_string(), reason));
        }
        for place in facts.values.iter().flatten() {
            self.kinds[place.kind as usize][place.state as usize] += 1;
        }
    }

    fn sum(&self, wanted: impl Fn(Kind) -> bool) -> Counts {
        let mut out = Counts::default();
        for kind in Kind::ALL.into_iter().filter(|k| wanted(*k)) {
            for (total, n) in out.iter_mut().zip(self.kinds[kind as usize]) {
                *total += n;
            }
        }
        out
    }

    pub fn table(&self) -> String {
        let mut out = format!("{:<24}{:>9}", "", "places");
        for state in State::ALL {
            out.push_str(&format!("{:>11}", state.name()));
        }
        out.push_str(&format!("{:>9}\n", "typed %"));
        let mut row = |name: &str, counts: Counts| {
            out.push_str(&format!("{name:<24}{:>9}", counts.iter().sum::<usize>()));
            for n in counts {
                out.push_str(&format!("{n:>11}"));
            }
            out.push_str(&format!("{:>9}\n", percent(&counts)));
        };
        row("without literals", self.sum(|k| !k.literal()));
        for kind in Kind::ALL.into_iter().filter(|k| !k.literal()) {
            row(&format!("  {}", kind.name()), self.kinds[kind as usize]);
        }
        row("literals", self.sum(Kind::literal));
        for kind in Kind::ALL.into_iter().filter(|k| k.literal()) {
            row(&format!("  {}", kind.name()), self.kinds[kind as usize]);
        }
        out.push_str(&format!(
            "{} files, {} of them not checked\n",
            self.files,
            self.unread.len()
        ));
        for (path, reason) in &self.unread {
            out.push_str(&format!("  not checked: {path} ({reason})\n"));
        }
        out
    }

    pub fn json(&self) -> String {
        let counts = |counts: Counts| {
            let states: Vec<String> = State::ALL
                .into_iter()
                .map(|s| format!("\"{}\":{}", s.name(), counts[s as usize]))
                .collect();
            format!(
                "{{\"places\":{},{}}}",
                counts.iter().sum::<usize>(),
                states.join(",")
            )
        };
        let kinds: Vec<String> = Kind::ALL
            .into_iter()
            .map(|k| format!("\"{}\":{}", k.name(), counts(self.kinds[k as usize])))
            .collect();
        let mut out = format!(
            "{{\"version\":1,\"without_literals\":{},\"literals\":{},\"kinds\":{{{}}},\"files\":{},\"unchecked_files\":[",
            counts(self.sum(|k| !k.literal())),
            counts(self.sum(Kind::literal)),
            kinds.join(","),
            self.files
        );
        for (i, (path, reason)) in self.unread.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"path\":");
            crate::json_output::string(&mut out, path);
            out.push_str(&format!(",\"reason\":\"{reason}\"}}"));
        }
        out.push_str("]}\n");
        out
    }
}

/// The share of typed places, rounded down so that 100 means all of them.
fn percent(counts: &Counts) -> String {
    let all: usize = counts.iter().sum();
    match (counts[State::Typed as usize] * 100).checked_div(all) {
        Some(n) => n.to_string(),
        None => "-".to_string(),
    }
}
