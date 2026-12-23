# The Steepfile Scarp reads

A Steepfile is Ruby. Steep evaluates it with `instance_eval`, so a Steepfile can hold any Ruby code.
Scarp does not run Ruby: `src/project/steepfile.rs` interprets the subset of Ruby that Steepfiles use.
When a Steepfile holds anything outside that subset, `scarp check` stops with exit status 2 and a message that names the line, such as ``Steepfile:4: scarp does not read `puts` in a Steepfile yet``.
Scarp never reads a Steepfile differently from Steep without a message.

This holds for the gem too: the gem's Ruby layer starts the binary, and the binary reads the Steepfile.

## What Scarp reads

The target DSL:

- `target :name do ... end`, one level deep.
- `check`, `ignore`, `signature`, and `ignore_signature`, with strings, symbols, `Pathname`s, and arrays of them. `check "lib", inline: true` (RBS inline declarations) stops with the message `scarp does not read inline RBS yet`.
- `group :name do ... end` inside a target, with its own patterns and `configure_code_diagnostics`.
- `library`, `repo_path`, `stdlib_path core_root: ..., stdlib_root: ...`, `collection_config`, and `disable_collection`, at the top level and in a target.
- `configure_code_diagnostics(Steep::Diagnostic::Ruby.<preset>)`, with or without a block, and `hash[Steep::Diagnostic::Ruby::<Name>] = :error` (or another severity, or `nil`) in that block. The presets are those of Steep 2.2.0 (`default`, `strict`, `lenient`, `silent`, `all_error`, ...). A hash argument, `configure_code_diagnostics(Steep::Diagnostic::Ruby::NoMethod => :error)`, edits the target's configuration.
- `unreferenced!` and `implicitly_returns_nil!`.

The Ruby around it:

- `require` and `require_relative` (they do nothing), local variables, constants, string and symbol literals, `true`, `false`, `nil`, and arrays.
- `if`, `unless`, `else`, and the safe navigation operator `&.`.
- `Pathname(...)`, `Pathname.pwd`, `Pathname.glob(...)` with `each`, and `Pathname#+`, `join`, `basename`, `exist?`, `directory?`, `file?`, `delete`, `unlink`, `make_symlink`, `to_s`; `FileUtils.mkpath` and `mkdir_p`. These cover the Steepfiles that prepare a directory before they name it.
- `Bundler::Definition.build(...)` with `dependencies`, `name`, `source`, and `path`, read from the bundle's lockfile, not from Bundler.
- `is_a?`, `kind_of?`, `nil?`, `!`, `empty?`, `any?`, `all?`, `none?`, `find`, `detect`, `to_s`, `to_str`, `to_sym`.

A relative path in this Ruby code is relative to the working directory, as it is for Steep.
The patterns and library paths of the DSL are relative to the Steepfile's directory.

## What Scarp does not read

Everything else: method definitions, other classes and their methods, string interpolation, `ENV`, loops other than the `each` above, and gems the Steepfile requires for their effect.
Each stops the check with a message that names its line.

## Another option: evaluate the Steepfile in Ruby

The gem runs in Ruby, so it could evaluate the Steepfile there, with Steep's own `Steep::Project::DSL`, and hand the binary the result (the targets, their patterns, libraries, and diagnostics configuration) as JSON.
Every Steepfile would then be read exactly as Steep reads it.
The cost is a runtime dependency on the steep gem, at the version Scarp follows, and a second way into the binary that has to stay equal to the first.
Scarp keeps its interpreter for now: a binary run without Ruby reads the same Steepfiles as one run from the gem, and the Steepfiles measured so far stay inside the subset.
