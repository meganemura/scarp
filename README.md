# scarp

A Ruby type checker, written in Rust, that aims to report exactly what [Steep](https://github.com/soutaro/steep) 2.1.0 reports.

`scarp check` reads the same `Steepfile` and signatures as `steep check` and reports the same diagnostics: the same files, ranges, severities, codes, and messages. `--save-expectations` writes the same YAML as Steep's.

## Status

Every number below compares `scarp check` with `steep check` run on the same checkout.

| Corpus | Steep's diagnostics | scarp matches | scarp reports extra |
| --- | --- | --- | --- |
| Steep's 44 smoke projects (v2.1.0) | 303 | 303 | 0 |
| Steep's own repository (v2.1.0), default level | 11 | 11 | 0 |
| Steep's own repository (v2.1.0), `--severity-level=hint` | 3117 | 3117 | 0 |

The layers under the checker are held to the reference on their own:

| Layer | Compared with | Result |
| --- | --- | --- |
| Ruby tree | Steep's parser on every bundled gem and Prism's fixtures | Same tree, except two fixtures with a non-UTF-8 magic comment |
| RBS tree | the rbs gem on every core and stdlib file | Same tree |
| RBS definitions | the rbs gem's `DefinitionBuilder` on core and every stdlib library | 72043 of 72043 names |
| Steep's types and shapes | Steep's `Factory` and `Interface::Builder` | 11692 of 11692 types, 1558 of 1558 shapes |

Known gaps: RBS inline declarations in Ruby files, and Ruby source with non-ASCII text in a multibyte encoding other than UTF-8 and the Japanese ones (Shift_JIS, Windows-31J, EUC-JP, eucJP-ms, CP51932).

## Usage

```sh
scarp check                       # like `steep check`
scarp check --save-expectations   # like `steep check --save-expectations`
scarp check --jobs=2              # number fresh type variables as Steep does with 2 workers
scarp check --format=json         # the diagnostics, with the call each sits on, as JSON
scarp check --format=json --calls # and every call of every Ruby file with its types
scarp stats                       # like `steep stats --format=csv`
```

`--format=json` is for tools that would otherwise run Steep in their own process: see [docs/json-output.md](docs/json-output.md).

scarp reads the rbs gem's core and stdlib signatures from an installed rbs 4.2.0 gem (`SCARP_RBS_DIR` overrides the directory).

## Development

```sh
bundle install                 # steep 2.1.0 and rbs 4.2.0, the reference implementation
test/support/fetch-corpora     # Steep and Prism sources the parity tests read
cargo test --release
cargo build --release && bundle exec ruby test/compat/run.rb   # the smoke numbers above
bundle exec ruby test/compat/run.rb --real --severity-level hint   # Steep's own repository
```

See [docs/design.md](docs/design.md) for how scarp is built and how compatibility is measured.

[日本語](README.ja.md)
