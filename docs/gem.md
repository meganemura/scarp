# The scarp gem

scarp ships as a Ruby gem with a prebuilt binary, in the shape of tailwindcss-ruby: one gem per platform, each with the binary for that platform, and one gem of the `ruby` platform with no binary.
Parsing, type checking, and diagnostics stay in the binary.
The gem's Ruby code finds and runs the binary, and reads its JSON.
There is no C extension: Ruby talks to scarp through a process.

## Platforms

| Gem platform | Rust target | Built on |
| --- | --- | --- |
| `arm64-darwin` | `aarch64-apple-darwin` | `macos-15` |
| `x86_64-darwin` | `x86_64-apple-darwin` | `macos-15-intel` |
| `x86_64-linux-gnu` | `x86_64-unknown-linux-gnu` | `ubuntu-22.04` (glibc 2.35) |
| `aarch64-linux-gnu` | `aarch64-unknown-linux-gnu` | `ubuntu-22.04-arm` (glibc 2.35) |
| `x86_64-linux-musl` | `x86_64-unknown-linux-musl` | `ubuntu-24.04`, static, with `musl-gcc` |
| `aarch64-linux-musl` | `aarch64-unknown-linux-musl` | `ubuntu-24.04-arm`, static, with `musl-gcc` |

Each binary is built on a runner of its platform, not with a cross toolchain, so the C parsers of `ruby-prism-sys` and `ruby-rbs-sys` are compiled by the platform's own compiler.
Windows has no build.
RubyGems picks the gem of the local platform; on any other platform it installs the `ruby` gem, whose `scarp` stops with exit status 127 and names the platforms that have a binary.

`script/build-platform-gem PLATFORM BINARY` builds one platform gem into `pkg/`, and `script/build-platform-gem ruby` the `ruby` gem.
`script/smoke-gem GEM` installs a gem into a scratch `GEM_HOME` and runs it on `test/fixtures/json_output`.
CI's `native` jobs run both for each platform, and keep the gems as artifacts that `release.yml` publishes.

## What the Ruby layer holds

- `exe/scarp` finds the binary (`Scarp.executable`) and replaces itself with it, passing every argument.
- `Scarp.check` runs `scarp check --format=json` and returns `Scarp::Result`, built from the document of [json-output.md](json-output.md) as `Data` values. It needs only the `json`, `open3`, and `tempfile` libraries of Ruby.
- `sig/scarp.rbs` types that API. CI checks `lib/` against it with Steep (`bundle exec steep check`, with the `Steepfile` at the root) and with scarp.
- `Scarp.command_env` passes the binary what this Ruby knows about installed gems.

`SCARP_EXECUTABLE` names another binary, such as one built with `cargo build --release`.

## What the gem passes to the binary

scarp reads library signatures from installed gems: the core and stdlib signatures of the rbs gem 4.2.0, and the `sig/` directory of each gem a Steepfile's `library` names (`src/rbs/gems.rs`).
Run alone, the binary starts a `ruby` to ask for `Gem.path` and the rbs gem's directory (`src/check.rs`, `library_sources` and `rbs_dir`).
Run from the gem, it would ask the `ruby` on `PATH`, which may not be the Ruby the person runs.
So `exe/scarp` and `Scarp.check` set these, unless they are set already:

| Variable | Value |
| --- | --- |
| `SCARP_RBS_DIR` | `Gem::Specification.find_by_name("rbs", "4.2.0").full_gem_path`, when this Ruby sees that gem. |
| `SCARP_GEM_PATH` | `Gem.path`. |
| `SCARP_RUBY_VERSION` | `RbConfig::CONFIG["ruby_version"]`, with which the binary adds the directory of a bundle installed with `bundle config set path` to `Gem.path`, as it does with what it asks a Ruby for. |

Under `bundle exec`, this Ruby sees the bundle, as Steep does.
The lockfile itself is still read by the binary.

The rbs gem 4.2.0 is not a dependency of the gem: the person's Ruby must have it installed (`gem install rbs -v 4.2.0`, or in the bundle).
A check without it stops with exit status 2 and says so.

## The Steepfile

The binary interprets a subset of Steepfile Ruby; [steepfile.md](steepfile.md) lists it and an option to evaluate the Steepfile in Ruby instead.
