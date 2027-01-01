# Changelog

## [0.4.14] - 2027-01-01

### Added

- `scarp check --pattern-writes` gives a local that a rightward assignment of a literal writes the type of that literal at the call right after it, as in `1 => v; v.upcase` at the end of a method. Only a direct call without arguments qualifies. Without the flag nothing changes

### Changed

- `scarp check --every-overload` spends less time checking repeated calls in a large array literal. It looks up the refused calls once per typing and compares identical argument requirements once per value.

### Fixed

- `scarp check --every-overload` keeps errors on elements returned by an immediate `break` from an array filter. In `Array(x).select { break [1] }.each { |n| n.upcase }` it reports `upcase` on an Integer even when the type of `x` is unknown. Without the flag nothing changes
- `scarp check --every-overload` keeps a refusal of a block pass that no overload takes, as in `rows.map(&42)` and `rows.each_with_index(&:id)`, including where `find` has one overload for a row and one for a list. A call that no overload takes stays refused when an argument may be nil, as in `1 + size` with `size: Integer?`. A call that one overload takes for nil, as in `/a/.match?(text)` with `text: String?`, stays silent. Without the flag nothing changes

## [0.4.13] - 2026-12-31

### Added

- `scarp check --past-nil` gives a call that is refused for a nil the type of the other classes, so what follows it is checked: `user.name.upcsae` with `User?` names the nil and the misspelled method. Without the flag nothing changes

### Changed

- `scarp check --every-overload` types a def with the overloads that make it right the furthest, and reports what is wrong there. `rows_at(x).map { |row| row.nmae }` is refused at `nmae`, and no longer at `map`. The calls in the JSON document that reach such a refusal have the types of that typing. A refusal behind the call is left out where a value may be nil, or one of several classes and the call is right for some of them, since the code around may know which it is

### Fixed

- `scarp check --every-overload` no longer refuses the first call of a chain for what a later one meets, as in `rows_at(x).map(&:note).reject(&:nil?).map(&:upcase)` and `rows_at(x).each_with_index.map { |row| row.name }`
- `scarp check --every-overload` refuses what is wrong in a `for` loop over such a value, and behind a call that may meet a nil
- `scarp check --every-overload` takes two arguments for one value only where they read the same local or are the same literal. A call may give another value each time: `at(rows.shift).abs; at(rows.shift).upcase` is no longer refused
- `scarp check --every-overload` weighs the overloads of `Array(x)` too, so an element of it is as untyped as `x`
- Below a `respond_to?` or a `defined?`, `scarp check --every-overload` leaves out a refusal only of the name that the test asks for. `rows_at(x).map { |row| row.nmae } if x.respond_to?(:each)` is refused
- `scarp check --every-overload` follows code that tells one value from a list by its class: `x.is_a?(Integer) ? find(x).name : find(x).map(&:name)` is no longer refused, and a mistake behind `return rows.map(&:name) if rows.is_a?(Array)` is found
- `scarp check --every-overload` finds the overloads of five and more calls joined in one expression
- `scarp check --every-overload` continues typing past a union receiver that some members do not answer, without treating speculative calls as evidence for another choice, so mistakes past a branch-wrapped list (`v = [v] unless ids.is_a?(Array); v.map { |o| o.names.frist }`) are reported at the mistake

## [0.4.12] - 2026-12-30

### Fixed

- `scarp check --every-overload` leaves a refusal out only where one overload also makes the other uses of the same value right. `each_at(x) { |v| v.upcase; v.abs }` is refused again: each of the two calls has an overload, and the block has none. The same holds for what is done with the result, as in `each_at(x) { |v| v.upcase }.abs`
- Of two uses of one value, the one that runs first decides. One that always runs is held against the later ones; one behind a condition is not, so `return v.upcase if short; v.abs` and `order = order.first if many; order.touch` are right. Two blocks that each have a `v`, and `at(x).abs; x = x.to_s; at(x).upcase`, are two values
- `scarp check --every-overload` weighs a call that passes a union and holds a block: each member is typed with the block, so `/re/.match?(names.find { |name| name == given })` is no longer refused
- A call that is right for each member of a union stays refused where none of its results fits what the code does with it

## [0.4.11] - 2026-12-30

### Added

- `scarp coverage` counts every place of the checked Ruby files that gives a value (calls, reads of locals, parameters, constants, literals and so on) and how many of them have a type, hold an `untyped`, are `untyped`, or were not checked. Literals are counted apart, and a file that could not be checked is named. `scarp check --format=json --values` lists the places. [docs/coverage.md](docs/coverage.md) says what is counted

### Changed

- `scarp check --narrow-values` also takes away a refusal that the text disproves: a place of a list or a key of a hash written there holds one class (`pair = ["x", 3]; pair[1] + 1`, `[{ name: "a", size: 1 }].sum { |row| row[:size] + 1 }`), and a place of a String that is long enough is no nil (`"#{name}!"[0].upcase`, `"abc"[number.to_i % 3].upcase`). It also finds a key that none of the rows in a list holds, and one given to `values_at`

### Fixed

- `scarp check --every-overload` no longer loses what is refused inside the list of a splat: `mail.deliver("hello", *customer.adresses)` names the misspelled `adresses` again
- With `--every-overload` or `--split-arguments`, a call with a block, a `&:name`, or a block among its arguments is no longer typed by each member of a union argument, since only what the block does with the first member was kept
- `scarp check --every-overload` no longer refuses `order.note ? label.clean(order.note).upcase : ""`, where `clean` gives nil only for a nil, and finds the overload that makes code right where one call stands twice in a method

## [0.4.10] - 2026-12-30

### Added

- `scarp check --every-overload` leaves out a refusal that stands only on the overload that an untyped argument chose, where another overload that takes the call makes the code around it right. `v = box.at(x); v.upcase` with `(Integer) -> Integer | (String) -> String` and an untyped `x` is no longer refused, and `v.upcase; v.abs` still is, since one value is not both
- `scarp check --split-arguments` types a call that no overload takes for an argument of a union type by each member of the union, and gives it the union of what those overloads return. `box.at(c ? 1 : "s")` is `Integer | String` in place of an `UnresolvedOverloading`
- [docs/extensions.md](docs/extensions.md) lists the flags that go beyond Steep. Without them the output is the same as before
- `scarp check --narrow-values` reports a method called on the nil that a read gives for sure, where the text shows the value: a key that a frozen constant does not hold (`RATES[:lwo] + 1`), a key of the wrong class (`{ "a" => 1 }[:a] + 1`), a place outside a list, `dig`, `merge`, `index`, and an element of an empty literal (`[].max + 1`). It also reports a division of an Integer by the literal 0. Steep says nothing of these, so the flag is off by default, and without it nothing changes

## [0.4.9] - 2026-12-27

### Fixed

- With `--exact-joins`, `x&.name && y` holds the nil of an `x` that may be nil. Steep gives the falsy value of a safe call the type of the call on a value that is there, so the nil was left out: `x&.name && 1` was `String | Integer`

### Changed

- A check takes less time, with the same output: 30% less on 172,000 lines, and 15 to 25% less on small projects. The binary allocates with mimalloc and hashes its tables with rustc-hash

## [0.4.8] - 2026-12-25

### Fixed

- With `--exact-joins`, `a || (b || (c && 1))` has every value that the inner parts give. Steep takes a condition inside a condition for a `bool`, which left the 1 out

### Changed

- A signature file that holds a record type is parsed once in place of twice. Where such files make up most of the project's signatures, 5 MB of them, a check of a few files went from 340 to 285 milliseconds.
- The signature files of a project are parsed on up to four threads. With the change above, a check of the example app took 260 milliseconds in place of 340, and one of Campfire 2.6 seconds in place of 3.0.

## [0.4.7] - 2026-12-25

### Fixed

- `--results` leaves out no exit and no write of code that Steep takes as untyped without a look inside, such as a branch of `case ... in`: a `return`, an instance variable's write, or a local's write there is a row of the type `untyped`. The document had no row for them, so a method that returned 1 from such a branch and `"s"` at its end read as one that gives a String.

### Changed

- The check of a class's mixins against the interface that a module asks of its self (`module A : _View`) is faster where the interface has many methods. On a Rails app whose view classes include such modules more than 1,100 times, a whole check went from 4.0 to 3.0 seconds with the same output.

## [0.4.6] - 2026-12-25

### Changed

- With `--exact-joins`, `x ||= y` and `x &&= y` on a local that holds a value have the type of `x || y` and `x && y`, and the write is one of the document's `locals`. Steep types them as `x = y`, which leaves out the value that `x` keeps.
- `chosen_by_untyped` of a result says whether the value the body ends with may come from a call that took an overload by an untyped argument. It was true too where such a call stood in a statement that says nothing of that value, as `Array(x)` on a line of its own.

## [0.4.5] - 2026-12-24

### Fixed

- `--exact-joins` keeps both types of a join where each is untyped in a place the other is not, as `{ a: untyped, b: String }` and `{ a: Integer, b: untyped }`. The join was `untyped`, so `.fetch(:a)` or any other call on it lost its method.
- With `--exact-joins`, `[1].inject(left) { right }` is untyped where `right` is untyped in a place that `left` is not, however much `left` leaves open elsewhere. Its type was that of `left`, so `[1].inject(left) { right }[:b]` was a `String` that the block did not give.

## [0.4.4] - 2026-12-24

### Added

- `--untyped-answers` takes a class by its absolute name, as in `html_safe:::ActiveSupport::SafeBuffer`: a call by that name on an untyped value then gives an object of the class. The class has no type parameter.
- The JSON output names the methods of a refused call too (`method_decls` with `"kind":"error"`), so that a reader can tell which method the arguments did not fit.

### Fixed

- With `--untyped-answers=is_a?:bool`, `x` is a String after `raise unless x.is_a?(String)`, as it is without the flag. The type that the flag gave the call took the test away. The same holds for `kind_of?`, `instance_of?`, `nil?`, `!`, and `===`.

## [0.4.3] - 2026-12-23

### Fixed

- `--results` with `--with-fixes` marks a value with `chosen_by_untyped` where a `**options` of the call may fill a type parameter that the result is made of. `first(1, **options)` on `[T] (T, ?or: T) -> T` is solved from the `1` alone, and `options` may hold a String. `Box.new(1, **options)` on a generic class is marked in the same way.
- It also weighs a call that passes a block, as in `load(x) { 1 }`. Such a call was never marked, whatever its untyped argument chose.

## [0.4.2] - 2026-12-23

### Fixed

- A call on a union of many classes no longer joins the overloads of the method in every combination before it looks at the call. `where(id: 1)` on 16 classes with five overloads each took all memory; it now takes 0.1 s, with the answer Steep would give. A call that no combination takes still lists them all, as Steep does.
- `--results` marks the value of `super(x)` with `chosen_by_untyped` where an untyped `x` decides which overload of the method above it takes, as it marks any other call. Without the mark, a reader of the document took the first overload's type for the only one.

## [0.4.1] - 2026-12-23

### Added

- `scarp check --untyped-answers=NAME:TYPE,...` gives a call by a listed name on an untyped receiver the type that the caller names: `bool`, `bool?`, `String`, or `Integer`. It is for a tool that has read every body that may answer the name, as sigfactory does. Without the flag nothing changes.

## [0.4.0] - 2026-12-23

### Added

- `scarp check` takes the options of `steep check` it did not know: `--with-expectations`, `--format=github`, `--format=code`, and `-e` (`--expression`). `--daemon` and `--no-daemon` are read and change nothing.

### Fixed

- A public method of `A & B` is found where `B` has a private method of the same name, as every module has `select`, `open`, and `format` of Kernel. Scarp said that the type does not have the method.
- `--save-expectations` with explicit paths clears the entries of the signature files that are not named, as Steep does.

### Changed

- Scarp reports what Steep 2.2.0 reports, where it followed Steep 2.1.0. There is no mode for 2.1. The changes a project notices are those of Steep 2.2:
  - The value of `next` counts in the type of a block, and the value of `break` in the type of the call. `Ruby::ImplicitBreakValueMismatch` is gone; a Steepfile that still sets its level gets Steep's warning.
  - A generic call takes the type of its block's value where a hint stood in for it.
  - `shape[:kind] == :circle` and `case shape[:kind]` narrow a union of records or tuples by the key.
  - `def obj.name` and `class << self` type `self`, `instance`, and `class`, also where `obj` is untyped.
  - A module can have `singleton(C)` as its self type.
  - A type name that nothing declares is `untyped` after its one diagnostic.
- The gem depends on rbs 4.3.0, which Steep 2.2 needs. A project whose lock names rbs 4.4.0 is checked with the signatures and the rules of 4.4.
- `scarp stats` lists one row per file, sorted by path, as Steep 2.2 does.
- With more than one job, the numbers of fresh type variables, such as `T(12)`, follow the order in which Steep 2.2 hands out files when every worker is equally fast. Steep's own numbers differ from run to run there; with `--jobs=1` both print the same.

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
