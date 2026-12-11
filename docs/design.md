# Design

## The goal, and what decides it

scarp reports what Steep 2.1.0 reports. The unit of compatibility is one diagnostic: file, range (line and character of the start and end), severity, code, and message. `steep check --save-expectations` writes these as YAML, and `scarp check --save-expectations` writes the same YAML, so two runs on one project compare line by line.

Compatibility is tracked as numbers on fixed corpora (`test/compat`):

- Steep's own smoke tests at the `v2.1.0` tag: 44 small projects, each with the diagnostics Steep expects.
- Real projects with a Steep CI job, run as they are (`test/compat/run.rb --real`, listed in `test/compat/real.yml`): Steep v2.1.0 itself first. A local project can be measured the same way with `--project PATH`.

Each number is "diagnostics both report / diagnostics Steep reports", plus the count scarp reports that Steep does not.

## The pipeline

Steep runs this chain, and scarp keeps the same chain so that each stage can be compared with Steep's on its own:

1. **Project.** Read the `Steepfile`: targets, their signature and source paths, libraries, and the diagnostic configuration. A Steepfile is Ruby; scarp reads the subset that Steepfiles use and refuses the rest with a message.
2. **Signatures.** Load RBS files: the core of the rbs gem in use, each library (the `sig/` directory of the installed gem of its name, seen through the bundle's lockfile, or else the rbs gem's stdlib), the libraries of an rbs collection lockfile, then the project's. The tree comes from the official `ruby-rbs` crate (`src/rbs/convert.rs` copies it into owned values). `tests/rbs_gem_parity.rs` holds the crate's tree to the gem's on every file the gem ships.
3. **Environment.** Resolve names (`use` directives, nesting), collect declarations, and report signature diagnostics (the `RBS::*` codes).
4. **Definitions.** Build ancestors and method tables for classes, modules, and interfaces, as `RBS::DefinitionBuilder` does.
5. **Type checking.** Walk each Ruby file's tree from `ruby-prism`, infer types, and report the `Ruby::*` codes. Steep walks the tree of the `parser` gem, which Prism translates; where a diagnostic's range depends on that tree's locations, scarp computes the same location from Prism's nodes.
6. **Output.** The YAML of `--save-expectations`, and the console text of `steep check`.

## Why a port, not a new checker

Steep's answers are often decided by details: the order overloads are tried, which union member is reported, how a message prints a type. A checker designed fresh would disagree on many of these. scarp follows Steep's structure module by module, so a disagreement points at one place.

## Dependencies

- `ruby-prism` 2.1.0, the Ruby parser of the Prism project.
- `ruby-rbs` 0.3.0, the official RBS crate of the rbs gem. It vendors the C parser of an older rbs release than 4.2.0, which Steep 2.1.0 uses. On the core and stdlib signatures of rbs 4.2.0 the two trees agree once scarp adds three things the crate leaves out: the parse error's token, an attribute's instance variable name, and the gem's `TypeParam.resolve_variables` step. A signature that uses syntax added after the vendored release fails to parse; that is the known gap.
