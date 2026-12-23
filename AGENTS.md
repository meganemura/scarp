# AGENTS.md

Context for agents that work in this repository.

## What this is

Scarp is a Ruby type checker written in Rust. Its goal is full compatibility with Steep 2.2.0: on the same project, `scarp check` reports the same diagnostics as `steep check`, with the same files, ranges, severities, codes, and messages.
Steep is the specification. When Scarp and Steep disagree, Scarp is wrong, even where Steep's answer looks odd.
The design is in [docs/design.md](docs/design.md). Read it before you change the shape.

## Visibility

This repository is private today and is intended for public release.
Write all committed text in English: code, comments, docs, commit messages.
`README.ja.md` is the one Japanese file. It follows `README.md` in the same commit, in natural Japanese, one sentence per line, with no em dash.
Do not reference private tools, private repositories, or internal working documents in committed content.

## Rules

- Ruby source is parsed by `ruby-prism`, and RBS by `ruby-rbs`, the official crate of the rbs gem. Where the crate stops short of what the gem does, Scarp fills the gap in `src/rbs/convert.rs` and says why; it does not fork the parser.
- Dependencies are pinned exactly (`=x.y.z`), at least 7 days past release. Add one only with the owner's approval.
- Compatibility is measured, not argued. A change to the checker states the before and after numbers of `test/compat` in its commit message.
- Tests run the real binary on real files. A test that compares with Steep or the rbs gem runs them; it never copies their output into the test by hand.
- Comments say why: the constraint, or the alternative that was refused. Each module starts with its responsibility and its boundary.
- Name functions and values after the role the caller sees, not the mechanism.
- Do not write or run Python. Scripts are shell, Ruby, or Rust.
- A release, a publish, a license choice, or a change of the repository's visibility is the owner's to run.

## Commands

- `cargo build` and `cargo test`. The tests that compare with the rbs gem or Steep need Ruby and `bundle install` (the Gemfile pins steep 2.2.0 and rbs 4.3.0); without them those tests skip.
- `cargo run -- rbs-dump FILE...` prints an RBS file's tree; `ruby test/support/rbs_dump.rb FILE...` prints the gem's tree in the same form.
