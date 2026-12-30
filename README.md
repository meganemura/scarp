# Scarp

> [!WARNING]
> Scarp is an experiment. It is not ready for real use: keep running Steep for the checks your project depends on.
> Its behavior, command-line options, JSON output, and Ruby API can change or break in any release, and the project may stop at any time.

A Ruby type checker, written in Rust, that aims to report exactly what [Steep](https://github.com/soutaro/steep) 2.2.0 reports.

`scarp check` reads the same `Steepfile` and signatures as `steep check` and reports the same diagnostics: the same files, ranges, severities, codes, and messages. `--save-expectations` writes the same YAML as Steep's.

## Status

Every number below compares `scarp check` with `steep check` run on the same checkout with one job each.
With more, Steep 2.2 gives a file to whichever worker is free, so the numbers in type variables such as `T(12)` differ from one run of Steep to the next.

| Corpus | Steep's diagnostics | Scarp matches | Scarp reports extra |
| --- | --- | --- | --- |
| Steep's 45 smoke projects (v2.2.0) | 307 | 307 | 0 |
| Steep's own repository (v2.2.0), default level | 11 | 11 | 0 |
| Steep's own repository (v2.2.0), `--severity-level=hint` | 3143 | 3143 | 0 |

The layers under the checker are held to the reference on their own:

| Layer | Compared with | Result |
| --- | --- | --- |
| Ruby tree | Steep's parser on every bundled gem and Prism's fixtures | Same tree, except two fixtures with a non-UTF-8 magic comment |
| RBS tree | the rbs gem on every core and stdlib file | Same tree |
| RBS definitions | the rbs gem's `DefinitionBuilder` on core and every stdlib library | 78007 of 78007 names |
| Steep's types and shapes | Steep's `Factory` and `Interface::Builder` | 12431 of 12431 types, 1584 of 1584 shapes |

Known gaps: RBS inline declarations in Ruby files, and Ruby source with non-ASCII text in a multibyte encoding other than UTF-8 and the Japanese ones (Shift_JIS, Windows-31J, EUC-JP, eucJP-ms, CP51932).
Where Steep fails on valid code and reports `Ruby::UnexpectedError` at the hint level, as on `tag.li(class: "a", **)` with an untyped `tag`, Scarp reports nothing.

## Install

Scarp is a gem with a prebuilt binary for macOS on Apple silicon and Linux (x86_64, aarch64, glibc 2.35 or later):

```ruby
# Gemfile
gem "scarp", require: false, group: :development
```

or `gem install scarp`.
The gem pins rbs 4.3.0. For a project locked to rbs 4.4.0, install Scarp outside the bundle and run `scarp check` from the project directory.
On another platform the gem installs, and `scarp` says which platforms have a binary; set `SCARP_EXECUTABLE` to a Scarp built with `cargo build --release`.
See [docs/gem.md](docs/gem.md) for how the gem is laid out.

## Usage

```sh
scarp check                       # like `steep check`
scarp check lib/shop.rb sig/shop.rbs # check just these files with all project signatures
scarp check --group=app.tests     # check the tests group of the app target
scarp check --no-type-check       # validate only the project signatures
scarp check --validate=skip       # check Ruby without validating the signatures
scarp check --save-expectations   # like `steep check --save-expectations`
scarp check --with-expectations   # like `steep check --with-expectations`
scarp check --format=github       # each diagnostic as a GitHub Actions annotation
scarp check -e '1.foo'            # check an expression against the libraries of the first target
scarp check --jobs=2              # number fresh type variables as 2 workers would
scarp check --format=json         # the diagnostics, with the call each sits on, as JSON
scarp check --format=json --calls # and every call of every Ruby file with its types
scarp stats                       # like `steep stats --format=csv`
scarp coverage                    # how many of the places that give a value have a type
```

Use `--group=app` for files owned directly by the target or `'--group=app.*'` to include its groups.
Repeat `--group` to select multiple groups.
As in Steep, explicit file paths take precedence over `--group`, `--no-type-check`, and `--validate`.
Without explicit paths, `--save-expectations` clears entries for files in the target patterns that these filters skip.
With them, it clears the entry of each signature file you do not name, as Steep does.

`--format=json` is for tools that would otherwise run Steep in their own process: see [docs/json-output.md](docs/json-output.md).
The flags that change what Steep would say, all off by default, are in [docs/extensions.md](docs/extensions.md).

Scarp reads core and stdlib signatures from the project's locked rbs gem (4.2.0, 4.3.0, or 4.4.0).
Without a lock on rbs it uses 4.3.0. A missing or unsupported locked version stops the check.
`SCARP_RBS_DIR` overrides the directory in either case.
The libraries a target loads (core, stdlib, gems, and an rbs collection), once parsed and resolved, are kept in `~/.cache/scarp` (`$XDG_CACHE_HOME/scarp`, or `SCARP_CACHE_DIR`), keyed by the text of their files, so the next run that loads the same files skips that work. `SCARP_CACHE=0` turns the cache off. Nothing it keeps changes what Scarp reports.

Scarp reads a Steepfile without running Ruby, so it reads the Ruby that Steepfiles use and stops with a message on anything else: see [docs/steepfile.md](docs/steepfile.md).

## Ruby API

A tool written in Ruby runs a check with `Scarp.check` and gets the document of `--format=json` as Ruby values (`Data`), typed in `sig/scarp.rbs`:

```ruby
require "scarp"

result = Scarp.check(dir: "path/to/project", calls: true)  # also steepfile:, severity_level:, jobs:
result.success?                                            # false when a diagnostic is kept
result.diagnostics.each do |d|
  puts "#{d.code} #{d.start.line}:#{d.start.column} #{d.header}"
  puts "  on #{d.call.method_name} of #{d.call.receiver_type}" if d.call
end
result.files.select(&:calls).each do |file|      # the Ruby files with a typing
  untyped = file.calls.select(&:untyped?)
  puts "#{file.path}: #{untyped.size} untyped calls"
end
```

The `jobs:` keyword accepts an integer or a string that Ruby's `Integer()` can parse, so `jobs: "2"` and `jobs: 2` give the same result.
Omit it or pass `nil` for the default. An invalid string raises `ArgumentError` before the binary starts.

`Scarp.check` raises `Scarp::CheckFailed` when the check cannot run (exit status 2), with what Scarp printed.
`Scarp.executable` is the path of the binary, for a tool that runs it itself, and `Scarp.command_env` the environment to run it with.

## Development

```sh
bundle install                 # steep 2.2.0 and rbs 4.3.0, the reference implementation
test/support/fetch-corpora     # Steep and Prism sources the parity tests read
cargo test --release
script/test-ruby               # the gem's Ruby API, with plain `ruby`
bundle exec steep check        # the Ruby API against sig/scarp.rbs
cargo build --release && bundle exec ruby test/compat/run.rb   # the smoke numbers above
bundle exec ruby test/compat/run.rb --real --severity-level hint   # Steep's own repository
```

See [docs/design.md](docs/design.md) for how Scarp is built and how compatibility is measured, and [docs/releasing.md](docs/releasing.md) for how the gems are released.

---

[Japanese](README.ja.md)
