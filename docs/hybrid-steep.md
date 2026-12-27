# A hybrid of Steep and Scarp

The question: instead of replacing `steep check` with `scarp check`, can Steep be patched so that only its slowest part runs in scarp?
This note measures where `steep check` spends its time, weighs four cut points, and reports a prototype of the most promising one.

The prototype is `src/serve.rs` (`scarp serve`) and the Ruby scripts named below, which were removed after the study; they are in the history at commit f3c3a51bf290, under `prototype/hybrid-steep/`.
It is a prototype: it has no automated test, and its protocol and options can change or go away.

## How it was measured

- Project: Steep v2.1.0's own repository (215 Ruby files, 226 signature files, three targets), a copy of the compatibility corpus, with `BUNDLE_GEMFILE` set to Scarp's Gemfile (steep 2.1.0, rbs 4.2.0) and `LANG=C.UTF-8`.
- Command: `bundle exec steep check --severity-level=hint --save-expectations=...`, which writes 3117 diagnostics.
- Machine: 4 vCPUs (Xeon 2.1 GHz), Ruby 3.3.6. Other jobs shared the machine during every run: the one-minute load average was 3 to 8 before each run. Wall times therefore vary by 20 % or more between runs of the same command; each comparison below was run in alternation, and CPU times are given where they are steadier.
- No profiler gem is installed, and none was added. `profile.rb`, loaded with `-r` through `RUBYOPT`, prepends timing wrappers onto Steep and RBS methods once `require "steep"` returns. It charges thread CPU time to the innermost wrapped method (exclusive), so the rows of one process add up to its CPU time, and it also keeps the time of the outermost call of each category (inclusive). Each process, the master and every forked worker, writes one JSON file at exit; `report.rb` prints them.
- `inprocess.rb` runs what a worker does through `Steep::Services::TypeCheckService` in one process.

The wrappers cost about 10 % in the fine mode, which also wraps the hot calls inside the type construction (a `--jobs=1` run took 72.3 s plain, 80.5 s fine, 82.5 s coarse; the coarse run being slower than the fine one shows the noise is as large as the overhead).

## 1. Where `steep check` spends its time

### One worker (`--jobs=1`), fine mode

Total: 78.3 s of CPU (master 4.1 s, worker 74.2 s), 80.5 s wall.

| Phase | Process | CPU s | Share |
| --- | --- | ---: | ---: |
| Ruby start, RubyGems, `bundle exec`, until the profiler loads | master | 0.06 | 0.1 % |
| `require "steep"` (Steep, RBS, parser, prism, LSP gems) | master | 0.53 | 0.7 % |
| Steepfile and collection lock | both | 0.02 | 0.0 % |
| RBS environment load and resolve, three targets, to list library files | master | 2.43 | 3.1 % |
| RBS environment load and resolve, three targets | worker | 3.12 | 4.0 % |
| `TypeCheckService#update` (all file texts, signature update) | worker | 0.87 | 1.1 % |
| RBS definition building (`DefinitionBuilder`, `AncestorBuilder`; 202579 calls) | worker | 5.45 | 7.0 % |
| Signature validation (226 files) | worker | 2.48 | 3.2 % |
| Ruby parse and annotation parse (`Source.parse`, 215 files) | worker | 2.91 | 3.7 % |
| Type construction, of which: | worker | 59.00 | 75.3 % |
| - `Interface::Builder#shape` (53057 calls) | | 20.71 | 26.4 % |
| - method call resolution (`type_send`, `type_method_call`, `try_method_type`; 155878 calls) | | 14.11 | 18.0 % |
| - the rest of `TypeConstruction` (`synthesize` and what it calls) | | 12.84 | 16.4 % |
| - `Subtyping::Check#check` (117661 calls) | | 9.52 | 12.2 % |
| - `Factory` conversions (`type`, `type_1`, `method_type`, `method_type_1`; 650057 calls) | | 1.82 | 2.3 % |
| Diagnostics: ignore comments, LSP formatting, job dispatch | worker | 0.30 | 0.4 % |
| Master and worker IPC (JSON generate, write, parse; 891 messages read by the master) | both | 0.14 | 0.2 % |
| Output (`print_typecheck_result`, the YAML) | master | 0.29 | 0.4 % |
| Not covered by a wrapper (master threads, LSP handling) | master | 0.70 | 0.9 % |

Inclusive times: the type check of the 215 files (`typecheck_source`) is 65.9 s, 84 % of the CPU; shapes 23.7 s, subtyping 11.0 s, method call resolution 48.7 s (it contains the arguments' own synthesis).

The type construction is not one hot spot: shapes, call resolution, the node walk, and subtyping each hold 12 to 26 %. Definition building, the environment, parsing, and the plumbing together are under 25 %.

### Four workers (the default on this machine), coarse mode

A run of 61.7 s wall (load 4.3) used 143 s of CPU: master 5.8 s, workers 31.4, 33.6, 28.1, and 43.7 s.
On the wall clock:

| Wall s | What |
| --- | --- |
| 0 to 0.7 | `require "steep"` |
| 1.0 to 4.5 | master loads and resolves the three environments, only to list library signature files |
| 4.7 to 12 | each of the four workers loads and resolves the same three environments (2.1 + 2.7 s CPU each, slower on the wall because the four compete for the cores) |
| 12 to 18 | each worker's `update`: signature update, another resolve, file texts (3.6 to 4.1 s inclusive) |
| 18 to 44..60 | the type check; one worker ends at 60 s because it drew `lib/steep/type_construction.rb`, 10.1 s on its own |
| 60.7 to 61.6 | output |

Four workers repeat work one worker does once: environment load and resolve cost about 6 s of CPU per worker, and definition building 5.0 to 6.1 s per worker (21 s in total, against 5.7 s with one worker).
So 18 of the 62 wall seconds pass before the first Ruby file is checked, and the slowest file bounds the end.

### In one process

`inprocess.rb` through `TypeCheckService` (no IPC, one process): environment load 2.9 s, update 2.9 s, validation of 226 signature files 7.0 s, type check of the 215 files 86.9 s cold and 68.8 s warm (the same files again, with definitions and shapes cached).
The median file took 0.169 s cold and 0.129 s warm; `lib/steep/type_construction.rb` took 9.3 s cold and 10.2 s warm.
Warm caches save only 21 %: an editor's re-check of one file costs about what the first check costs.
(This run also had the subtyping bridge estimate below switched on, which adds to its times.)

## 2. The cut points

### (a) All of `steep check` in Scarp

Exists: `scarp check` writes the same YAML. 1.7 to 2.0 s wall in the runs below, against 52 to 87 s for Steep under the same load.
Cost: none of Steep's runtime remains, so the LSP, `steep stats`, `steep annotations`, and the rest are not covered, and every behavior has to be ported.

### (b) Per file: the worker asks Scarp for a file's diagnostics

Patch `Steep::Services::TypeCheckService#typecheck_source` (and optionally `#validate_signature`) in each worker so that it sends the file's current text to a resident `scarp serve` and builds Steep diagnostic objects from the answer. Steep keeps its master, Steepfile, job assignment, LSP messages, severity configuration, formatter, and output.

What crosses per file: the path, the target name, and the text (one write), and the diagnostics as JSON (one line). That is 441 round trips per run, against tens of thousands of type check calls inside each file.

What it cannot hand back: the `Typing` (the type of every node, the contexts, the method call records). Steep's language server reads the typing for hover, completion, signature help, and go-to. In Steep those requests go to the interaction worker, which type checks the file again itself, and the definition, implementation, and type definition requests read the typecheck worker's signature service, not the Ruby typing. With only the Ruby type check patched, all of these keep working at Steep's speed. A thin worker that no longer loads Steep's environment (the `worker` level below) answers diagnostics only; definition queries on such a worker would need Steep's environment back, or Scarp answers.

The fresh type variables (`T(356)` in a message) are numbered per worker process in the order its jobs run. One `scarp serve` per worker, fed that worker's files in that worker's order, numbers them the same way; that is the reason the server is started after the fork.

Gain: measured below, 3 to 9 times on `steep check` and 10 times on an editor's re-check.

### (c) Fine-grained: one call at a time from Ruby

Candidates: `Subtyping::Check#check`, `Interface::Builder#shape`, `Factory` conversions, definition building.
Per full run, from the profile: 117661 subtyping checks (about 550 per file) at 93 µs each on average (inclusive), 53057 shapes at 450 µs, 650057 Factory conversions at 2.8 µs, 202579 definition builder calls (most of them cache hits) at 27 µs.

The cost of one crossing, measured:

- The pipe round trip of an empty request to `scarp serve`, with the JSON answer parsed in Ruby, is 16.9 µs wall and 9.6 µs of Ruby CPU (`ping.rb`, 20000 calls).
- Writing a subtyping relation's two types as text costs 17.4 µs in Ruby, and reading two types back through `RBS::Parser.parse_type` and `Factory#type`, as the answer's types would have to be read, costs 86.6 µs (sampled on every tenth of 234791 checks).
- 526 of 46958 types (1.1 %) do not read back at all: Steep types without RBS syntax, such as fresh variables (`T(356)`) and logic types.

So one subtyping crossing costs about 120 µs on the Ruby side alone, more than the 93 µs the check costs in Ruby now. A shape answer is larger still: method types with overloads, each read back at the cost above. A Factory conversion is cheaper in Ruby (2.8 µs) than the bare round trip.

A native extension would remove the pipe (17 µs to well under 1 µs), but not the conversion: each call would still walk a Steep type into Scarp's types and the answer back into Ruby objects. It also needs a Ruby C API binding crate (such as `magnus` or `rb-sys`), a new dependency that needs the owner's approval; none was added.

State also has to agree on both sides at this grain: the fresh variable counter (the constraint solver makes fresh variables during subtyping, and the counter decides printed names), the subtyping cache and the shape caches (keyed by Steep objects, compared by identity in places), and the substitutions a check returns. Each would be kept twice and synchronized per call.

Verdict: no gain at this grain; it is slower than Ruby before any of the synchronization is written.

### (d) Environment only: load, resolve, definitions from a cache

The bound of the gain: with one worker, environment and definitions are 3.1 + 4.0 + 1.1 + 7.0 = 15 % of the CPU (master and worker); with four workers about 49 s of the 143 s of CPU, and 18 s of wall before the first file is checked on this loaded machine.
But Steep needs the environment as Ruby objects: a cache would still materialize every declaration in Ruby, and `Marshal.dump` of a resolved `RBS::Environment` fails (`no _dump_data is defined for class RBS::Location`; `RBS::Location` is a C extension type). Building it from Scarp's output means parsing RBS text again in Ruby, which is most of what the load costs now.
A cheaper fix for the same waste stays inside Steep: load the environment once and fork the workers after it, as `steep langserver --refork` does; `steep check` does not.
Verdict: at most 15 % (one worker) to roughly a third (four workers) of the CPU, with no clear way to deliver it; not worth a bridge on its own.

### How Scarp would be called

- A subprocess per file: each start would load the environment again (Scarp loads all three targets in about 1 s), 441 times. Rejected.
- A resident process speaking a line protocol over its standard input and output: one environment load per worker, 17 µs per round trip, no new dependency. Used by the prototype.
- A native extension: the only way to make (c) cheap enough to consider, and it needs a new dependency; for (b), with 441 crossings per run, it would save about 7 ms.

## 3. The prototype: cut (b)

### Pieces

- `scarp serve [--steepfile=PATH]` (`src/serve.rs`): loads every target of the Steepfile once, then answers requests on standard input until it closes. A request is `ruby <target> <path> <bytes>` followed by the text, `signature <target> <path>`, or `ping`; each answer is one JSON line, `{"diagnostics":[{"code":..,"message":..,"start":{..},"end":{..}}]}`. One server numbers fresh variables from 0 and keeps one definition table, shape cache, and subtyping cache per target, as one worker process does.
- `scarp_typecheck.rb`, loaded with `RUBYOPT=-r...`: once `require "steep"` returns, it prepends onto `TypeCheckService` (and, at the `master` level, onto `TypeCheckController#load`). Each worker starts its server when it builds its `TypeCheckService`, after the fork. The answer becomes instances of Steep's own diagnostic classes (allocated, with the message and range Scarp computed), so Steep's `LSPFormatter` applies the target's severity configuration and tags as before.
- Levels:
  - default: Ruby files go to Scarp; the worker still loads Steep's environment, and signature files stay with Steep unless `SCARP_SIGNATURES=1`.
  - `SCARP_LEVEL=worker`: signature files go to Scarp too, and the worker does not load Steep's environment at all.
  - `SCARP_LEVEL=master`: as `worker`, and the master skips the three environment loads it makes only to list library signature files, which `steep check` does not validate.

### `steep check` on Steep's repository

Wall seconds, `--severity-level=hint --save-expectations`, two runs in alternation each:

| Command | Runs (wall s) | YAML identical to plain Steep |
| --- | --- | --- |
| plain `steep check` | 51.7, 51.8 (load 4); 86.8, 67.1 (load 5.5 to 7.3) | (reference) |
| hybrid, Ruby files only | 17.8, 22.0 | yes, 2 of 2 |
| hybrid, Ruby and signature files (`SCARP_SIGNATURES=1`) | 17.7, 16.9; 25.7, 17.1 | yes, 4 of 4 |
| hybrid, `SCARP_LEVEL=worker` | 7.9, 10.1 | yes, 2 of 2 |
| hybrid, `SCARP_LEVEL=master` | 5.6, 7.1, 5.8 | yes, 3 of 3 |
| `scarp check` | 2.0, 1.7 | (Scarp's own) |

"Identical" is `cmp` of the YAML file against the one plain Steep wrote with its default four workers: the same diagnostics, messages (including the fresh variable numbers), and order.

Where the time goes in the hybrid (profiled):

- At the default level (25.6 s in a profiled run), the type check itself, from the first file to the last, takes under 2 s of wall. The rest is Steep's environment work: the master's three loads (1.5 to 5.5 s), then each worker's own load and `update` (6 to 23 s), 7.1 to 7.6 s of CPU per worker, four workers at once.
- At the `master` level (5.8 s in a profiled run), the Ruby side is 1.8 s of master CPU (0.6 s `require`, 0.4 s output, the rest the master's own loop) and 0.1 to 0.2 s per worker. Results arrive between 2.9 and 5.1 s. The remaining time is the four `scarp serve` processes, each loading all three targets on its own and each starting two `ruby` processes (0.25 s of CPU each) to find the gem paths, then checking its share.

### `steep langserver`, time to diagnostics

`lsp_bench.rb` starts `steep langserver --jobs=4`, opens one file, waits for its diagnostics, then appends a comment line three times and waits for the new diagnostics each time.

| File | Server | First diagnostics after start | After each edit |
| --- | --- | --- | --- |
| `lib/steep/type_construction.rb` | plain Steep | 40.2 s | 7.7, 5.4, 5.4 s |
| | hybrid, Ruby and signature files | 18.0 s | 0.53, 0.61, 0.57 s |
| | hybrid, `SCARP_LEVEL=worker` | 4.8 s | 0.54, 0.51, 0.54 s |
| `lib/steep/source.rb` | plain Steep | 15.9 s | 0.90, 1.41, 0.93 s |
| | hybrid, `SCARP_LEVEL=worker` | 4.4 s | 0.32, 0.32, 0.32 s |

The diagnostic counts agreed (12 and 6). Hover and completion were not measured; they go to Steep's interaction worker, which the patch does not touch.

### What the prototype does not do

- It never tells `scarp serve` that a signature file changed: the server checks against the signatures it loaded at start. A language server session that edits an `.rbs` file reports stale diagnostics. An `update` request that reloads the changed files is the missing piece.
- Inline RBS declarations in Ruby files (`TypeCheckInlineCodeJob`) stay with Steep at the default level and are not handled at the `worker` and `master` levels; Scarp does not support them.
- Library signature files are not validated at the `worker` and `master` levels (`steep check` validates none by default).
- A target whose signatures fail to load keeps Steep's own report only at the default level.
- Each worker's server loads the environment again; one server with a session per worker would load it once.
- `scarp serve` finds the gem paths by starting Ruby, as `scarp check` does; under `RUBYOPT` this also loads the patch into those processes, harmlessly.

## Recommendation

Cut (b), whole files, through a resident `scarp serve` per worker, is the one hybrid that pays: the type construction is 75 % of the CPU and is spread over shapes, call resolution, subtyping, and the node walk, so only a cut that takes all of it at once moves the total, and a file is the smallest unit whose crossing (one text out, one diagnostics line back) costs nothing next to its check. On Steep's repository it gave the same YAML as plain Steep in every run, at 17 to 22 s keeping Steep's environment and 5.6 to 7 s without it, against 52 to 87 s, and it brought an edit's re-check in the language server from 5 to 8 s down to about 0.5 s.

Cuts (c) and (d) are not worth building: a per-call crossing costs more than the Ruby work it would replace, and the environment share cannot be handed to Ruby more cheaply than Ruby builds it.

The `master` level is within 4 to 5 s of `scarp check` on the same machine, and most of that gap is four servers loading the same environment; for the command line alone, `scarp check` (cut a) stays the fastest. The hybrid is the way to keep Steep's language server and its other commands while taking Scarp's speed for diagnostics; making it a product needs the signature update request, one shared server, and a fallback to Steep for what Scarp does not support.

### Full checks after signature edits

The experimental command `scarp serve --checks` accepts one project at a time.
It prints `ready` and then reads three fields per line separated by tabs:
`group` or `skip` for validation, the absolute project directory, and an
absolute output file. Use a new output file for each request. Tabs and
newlines cannot occur in these paths. The response line is the exit status
of `check --format=json --calls --results --with-fixes --exact-joins`
with that validation mode. A missing response means failure. Discard any
partial output, restart the process or rerun a fresh check.

The server keeps up to two resolved libraries and the last successful
target environment. It reuses the latter only with the same library
sources and identical ordered application signature paths and contents.
When signatures change, the server can still reuse unresolved syntax trees
with identical file indices, paths and contents. It registers them again
and resolves names in the new environment, including nested names added
by other files. Keeping these trees increases resident memory.
A `skip` request can reuse the first target from the preceding `group`
request. This requires identical resolved signature inputs, Ruby paths,
bytes, diagnostic settings, implicit nil handling and per-worker order.
The server restores each worker’s fresh variable counters before checking
subsequent targets. Otherwise it rechecks all Ruby files. The current target
determines validation, file ownership and implicit nil handling. Close the
input on idle or on client exit. Restart for changes to the executable or
the environment. The original per-file protocol is unchanged.

For `skip` only, an optional fourth field gives the absolute path to a call
filter. Each UTF-8 line contains `path` and a project-relative Ruby path or
`name` and a qualified declaration name such as `::Cart#add`, separated by
a tab. Supply at least one of each. The server still checks the entire
project in the usual order. If every listed path has call data and no
listed file has a call whose `method_decls` contains any listed name, the
server replies `3` without writing a document. That response describes
only the absence of those declarations. It says nothing about errors or
calls without recorded declarations. In every other successful case the
server writes the full document and replies with the usual exit status.
