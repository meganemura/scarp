# The Scarp gem

Scarp is an experiment, not ready for real use; see the warning at the top of the [README](../README.md).

Scarp ships as a Ruby gem with a prebuilt binary, in the shape of tailwindcss-ruby: one gem per platform, each with the binary for that platform, and one gem of the `ruby` platform with no binary.
Parsing, type checking, and diagnostics stay in the binary.
The gem's Ruby code finds and runs the binary, and reads its JSON.
There is no C extension: Ruby talks to Scarp through a process.

## Platforms

| Gem platform | Rust target | Built on |
| --- | --- | --- |
| `arm64-darwin` | `aarch64-apple-darwin` | `macos-15` |
| `x86_64-linux-gnu` | `x86_64-unknown-linux-gnu` | `ubuntu-22.04` (glibc 2.35) |
| `aarch64-linux-gnu` | `aarch64-unknown-linux-gnu` | `ubuntu-22.04-arm` (glibc 2.35) |

Each binary is built on a runner of its platform, not with a cross toolchain, so the C parsers of `ruby-prism-sys` and `ruby-rbs-sys` are compiled by the platform's own compiler.
Only macOS on Apple silicon and Linux with glibc have a build: Intel macOS, musl Linux (such as Alpine), and Windows do not.
RubyGems picks the gem of the local platform; on any other platform it installs the `ruby` gem, whose `scarp` stops with exit status 127 and names the platforms that have a binary.

`script/build-platform-gem PLATFORM BINARY` builds one platform gem into `pkg/`, and `script/build-platform-gem ruby` the `ruby` gem.
`script/smoke-gem GEM` installs a gem into a scratch `GEM_HOME` and runs it on `test/fixtures/json_output`.
CI's `native` jobs run both for each platform, and keep the gems as artifacts that `release.yml` publishes.

## What the Ruby layer holds

- `exe/scarp` finds the binary (`Scarp.executable`) and replaces itself with it, passing every argument.
- `Scarp.check` runs `scarp check --format=json` and returns `Scarp::Result`, built from the document of [json-output.md](json-output.md) as `Data` values. It needs only the `json`, `open3`, and `tempfile` libraries of Ruby.
- `sig/scarp.rbs` types that API. CI checks `lib/` against it with Steep (`bundle exec steep check`, with the `Steepfile` at the root) and with Scarp.
- `Scarp.command_env` passes the binary what this Ruby knows about installed gems.

`SCARP_EXECUTABLE` names another binary, such as one built with `cargo build --release`.

## What the gem passes to the binary

Scarp reads core and stdlib from the locked rbs gem and the `sig/` directory of each gem a Steepfile's `library` names (`src/rbs/gems.rs`).
Run alone, the binary starts a `ruby` to ask for `Gem.path` and the rbs gem's directory (`src/check.rs`, `library_sources` and `rbs_dir`).
Run from the gem, it would ask the `ruby` on `PATH`, which may not be the Ruby the person runs.
So `exe/scarp` and `Scarp.check` set these, unless they are set already:

| Variable | Value |
| --- | --- |
| `SCARP_DEFAULT_RBS_DIR` | `Gem::Specification.find_by_name("rbs", "4.3.0").full_gem_path`, when this Ruby sees that gem and the caller has not set `SCARP_RBS_DIR`. |
| `SCARP_GEM_PATH` | `Gem.path`. |
| `SCARP_RUBY_VERSION` | `RbConfig::CONFIG["ruby_version"]`, with which the binary adds the directory of a bundle installed with `bundle config set path` to `Gem.path`, as it does with what it asks a Ruby for. |

Under `bundle exec`, this Ruby sees the bundle, as Steep does.
The lockfile itself is still read by the binary.

The gem depends on the rbs gem 4.3.0, pinned exactly, so a bundle that has Scarp has that rbs.
When Scarp runs outside the bundle, the binary looks for the checked project's locked rbs (4.2.0, 4.3.0, or 4.4.0) after changing to the directory passed to `Scarp.check`.
If the locked version is unsupported or unavailable, the check stops with exit status 2.
Only a project without a lock on rbs uses the default 4.3.0.
An explicit `SCARP_RBS_DIR` takes precedence over both sources.

## The Steepfile

The binary interprets a subset of Steepfile Ruby; [steepfile.md](steepfile.md) lists it and an option to evaluate the Steepfile in Ruby instead.
