# Changelog

## [0.3.4] - 2026-12-23

### Added

- `scarp check --exact-joins` keeps untyped where Steep leaves it out of a join: in an arm of an `if`, a `case`, or a `rescue`, and in a key or a value of a hash literal. Steep, and Scarp without the flag, type `c ? "s" : x` with an untyped `x` as `String`, and `[1].map { c ? "s" : x }` as `Array[String]`. With the flag they are `untyped` and `Array[untyped]`. A type variable that two places of a call solve keeps untyped the same way, whether an argument or the value of the block gives it: `{ a: 1 }.merge({ b: 2 }, { c: x })` is `Hash[Symbol, untyped]`, and `[1].inject(0) { x }` is `untyped`, in the block's parameter too. A variable of the receiver's class is not read so: `Set.new([1]) | [x]` stays `Set[Integer]`. It is for a tool that writes types from `--results` and `--calls`. A check that reports to a reader leaves it off, since it changes what Steep reports.

## [0.3.3] - 2026-12-19

### Added

- `--results` lists `blocks`: for each block given to a call with no receiver, the call's name and the type of the value the block ends with, as Steep types it, at the place the call starts.

### Changed

- In `--results`, `untyped_branch` also holds for a hash literal whose element ends in an untyped branch, and for `@x ||= y` and `@x &&= y` where `y` is untyped.

## [0.3.2] - 2026-12-19

### Changed

- In `--results`, `untyped_branch` also holds for a value that ends in a hash literal with an untyped key, value, or `**` beside typed ones, or in a call on such a literal, and for a write whose value does. Steep types such a literal from its typed elements alone, so `{ "a" => 1, "b" => x }` with an untyped `x` is `::Hash[::String, ::Integer]`.

### Fixed

- With `--with-fixes`, an untyped keyword argument, splat, or block argument sets `chosen_by_untyped` in `--results`, as an untyped positional argument does, instead of taking the first overload that accepts the call.

## [0.3.1] - 2026-12-19

### Added

- `scarp check --format=json --results` also gives `locals`: each write of a local variable that has a value, as `x = v` or `x += v`, with the type of the value, as Steep types it. A tool reads them to tell when the type Steep keeps for a local holds past a write in a block or a loop.

## [0.3.0] - 2026-12-18

### Added

- `scarp check --format=json --results --with-fixes` reads a method that a signature extends with `| ...`, as bigdecimal extends `Float#+`, as all of its overloads when it decides `chosen_by_untyped`. Steep, and Scarp without the flag, read only the added overload, and keep the type it returns for an untyped argument. The flag changes no type and no diagnostic.

## [0.2.0] - 2026-12-16

### Removed

- The gem needs Ruby 3.4 or later. Ruby 3.3 is no longer supported.

### Added

- `scarp check --format=json --results` gives, for each def of the checked code, the type the checker gave its body and each `return` value, and the type of each value written to an instance variable. A value whose type holds only for some of its values says so (`chosen_by_untyped` when the reachable overloads disagree, `untyped_branch`).
- `scarp check --validate=library` validates external library signatures alongside project code and signatures, matching Steep for `--no-type-check`, `--group`, multi-target runs, and `--save-expectations`.
- `scarp check --group` selects targets and groups as in Steep, including wildcard and repeated selections.
- `scarp check` accepts Ruby and RBS file paths relative to the Steepfile. It still loads the target's signatures, and `--save-expectations` keeps entries for files outside the selection.
- `scarp check --no-type-check` validates only project signatures. With `--validate=skip`, Scarp checks Ruby against the signatures without validating them.

### Fixed

- `--format=json --calls` deduplicates repeated keyword argument keys and hash literal keys (last-write-wins, preserving first-seen key order) so strict JSON parsers such as Ruby's JSON 3.3+ can parse the output.

- Signature validation recovers from RBS definition errors during mixin checks and continues with later declarations. Duplicate method diagnostics include the paths of both definitions, and `--format=json --calls` still returns the call records.
- Without explicit file paths, `--save-expectations` now clears stale entries for files in target patterns skipped by group or file-kind filters.
- Scarp now agrees with Steep on reachability when the right operand of `&&` or `||` is itself a logical condition.
- The RBS signature of `Scarp.check` now accepts strings for `jobs:`, matching the Ruby API's existing integer conversion.
- Scarp reads core and stdlib signatures from the project's locked rbs 4.3.0 when run outside its bundle, fixing spurious diagnostics on calls such as `File.expand_path("..", __dir__)`.
- A condition that reads a back reference (`$&`, `` $` ``, `$'`, `$+`) reports Steep's `UnexpectedError` message, `Unknown node for type: s(:back_ref, :$&)(Steep::Typing::UnknownNodeError)`, where Scarp named only the node type and `RuntimeError`.

## [0.1.0] - 2026-12-12

### Added

- A cache of resolved library signatures on disk (`~/.cache/scarp`, `SCARP_CACHE_DIR`, `SCARP_CACHE=0` to turn it off), keyed by the text of the library files: a run that loads the same core, stdlib, gem, and collection signatures as an earlier one reads them back instead of parsing and resolving them again.
- The `scarp` gem: a gem for each of macOS on Apple silicon and Linux (x86_64, aarch64, glibc 2.35 or later) with the prebuilt `scarp` binary, and a gem of the `ruby` platform that says which platforms have a binary.
- `Scarp.check`, which runs `scarp check --format=json` and returns the document as `Scarp::Result` and the `Data` values under it, with RBS signatures in `sig/`.
- `Scarp.executable` and `Scarp.command_env`, for a tool that runs the binary itself, such as `scarp serve`.
