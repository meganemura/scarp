# `scarp check --format=json`

`scarp check --format=json` writes the diagnostics of `steep check` as one JSON document, for a tool that would otherwise run Steep's `TypeCheckService` in its own process and read the typing.
Beside the diagnostics, it writes what that tool would read from Steep:

- for each diagnostic on a method call, what `Typing` holds about the call, and for each diagnostic on an argument, the call around it;
- for each diagnostic the type checker reported, the context at its start: the self type, the class, and the method;
- for each Ruby file, whether Steep kept a typing for it, the code it did not check, and its calls counted as `steep stats` counts them;
- with `--calls`, every method call of every Ruby file, with its receiver type, its arguments, the methods it resolved to, and for a call on an `untyped` receiver the type of every node along the receiver chain and the context where the type was lost;
- with `--values`, every place of every Ruby file that gives a value, with its type;
- for each target of the Steepfile, its files, the library directories it loads, and the state of its rbs collection.

```sh
scarp check --format=json                      # the document on standard output
scarp check --format=json --output=check.json  # the document in a file (also `--output PATH`)
scarp check --format=json --severity-level=hint
scarp check --format=json --calls              # every call of every Ruby file, too
scarp check --format=json --values             # the type of every place that gives a value
scarp stats                                    # `steep stats --format=csv`
```

The other options of `scarp check` apply as they do to the console report.
The document holds the diagnostics that `--severity-level` keeps (default `warning`), the same diagnostics that `--save-expectations` writes.
With `--save-expectations` as well, both files are written.
The exit status is that of the console report: 0 when no diagnostic is kept, 1 when one is, and 2 when the check cannot run (the message is on standard error and no document is written).

## The document

The text is UTF-8.
Strings are escaped as RFC 8259 requires: `"`, `\`, and the control characters; other characters are written as they are.
The document is one JSON value; a parser reads it whole (`JSON.parse(File.read(path))` in Ruby).
Each file, each diagnostic, each call, and each target starts a new line, but the line breaks carry no meaning.

```json
{"version":1,"files":[
{"path":"app/broken.rb","kind":"ruby","status":"syntax_error","unchecked":[{"reason":"syntax_error","start":{"line":4,"column":0},"end":{"line":4,"column":3},"message":"SyntaxError: unexpected 'end'; expected a `)` to close the parameters"}],"stats":null,"diagnostics":[
 {"code":"Ruby::SyntaxError","severity":"error","start":{"line":4,"column":0},"end":{"line":4,"column":3},"header":"SyntaxError: unexpected 'end'; expected a `)` to close the parameters","message":"SyntaxError: unexpected 'end'; expected a `)` to close the parameters"}]},
{"path":"app/chain.rb","kind":"ruby","status":"typed","unchecked":[],"stats":{"typed_calls":0,"untyped_calls":6,"error_calls":0},"diagnostics":[]
,"calls":[
  {"method_name":"order","node":"send","start":{"line":4,"column":4},"end":{"line":4,"column":51},"kind":"untyped","receiver_type":"untyped","return_type":"untyped","receiver":{"node":"send","type":"untyped"},"receiver_chain":[{"node":"send","start":{"line":4,"column":4},"end":{"line":4,"column":32},"type":"untyped"},{"node":"lvar","start":{"line":4,"column":4},"end":{"line":4,"column":9},"type":"untyped","context":{"self_type":"singleton(::Post)","class_name":"::Post","method_name":"recent","method_signature":{"files":["sig/invalid.rbs"],"method_type":true}}}],"arguments":[{"node":"sym","type":"::Symbol"}],"keywords":{},"keyword_splats":[]},
  {"method_name":"where","node":"send","start":{"line":4,"column":4},"end":{"line":4,"column":32},"kind":"untyped","receiver_type":"untyped","return_type":"untyped","receiver":{"node":"lvar","type":"untyped"},"receiver_chain":[{"node":"lvar","start":{"line":4,"column":4},"end":{"line":4,"column":9},"type":"untyped","context":{"self_type":"singleton(::Post)","class_name":"::Post","method_name":"recent","method_signature":{"files":["sig/invalid.rbs"],"method_type":true}}}],"arguments":[],"keywords":{"published":"bool"},"keyword_splats":[]}]},
{"path":"app/room.rb","kind":"ruby","status":"typed","unchecked":[],"stats":{"typed_calls":22,"untyped_calls":21,"error_calls":6},"diagnostics":[]
,"calls":[
  {"method_name":"find","node":"send","start":{"line":31,"column":4},"end":{"line":31,"column":16},"kind":"typed","receiver_type":"singleton(::Room)","return_type":"::Room","receiver":{"node":"const","type":"singleton(::Room)"},"arguments":[{"node":"int","type":"::Integer"}],"keywords":{},"keyword_splats":[],"method_decls":["::Room.find"]},
  {"method_name":"+","node":"send","start":{"line":23,"column":13},"end":{"line":23,"column":23},"kind":"typed","receiver_type":"::Integer","return_type":"::Integer","built":true,"method_decls":["::Integer#+"]},
  {"method_name":"score=","node":"send","start":{"line":24,"column":4},"end":{"line":24,"column":16},"kind":"untyped","receiver_type":"untyped","return_type":"untyped","built":true},
  {"method_name":"schedule","node":"super","start":{"line":57,"column":4},"end":{"line":57,"column":17},"kind":"typed","receiver_type":"::Stage","return_type":"nil","method_decls":["::Room#schedule"]}]},
{"path":"app/user.rb","kind":"ruby","status":"typed","unchecked":[],"stats":{"typed_calls":8,"untyped_calls":0,"error_calls":9},"diagnostics":[
 {"code":"Ruby::NoMethod","severity":"error","start":{"line":3,"column":24},"end":{"line":3,"column":29},"header":"Type `singleton(::User)` does not have method `order`","message":"Type `singleton(::User)` does not have method `order`","call":{"method_name":"order","receiver_type":"self","return_type":"untyped","start":{"line":3,"column":24},"end":{"line":3,"column":42},"arguments":[{"node":"sym","type":"::Symbol"}],"keywords":{},"keyword_splats":[],"self_type":"singleton(::User)"},"context":{"self_type":"singleton(::User)","class_name":"::User","method_name":null}},
 {"code":"Ruby::ArgumentTypeMismatch","severity":"error","start":{"line":8,"column":19},"end":{"line":8,"column":24},"header":"Cannot pass a value of type `::String` as an argument of type `bool`","message":"Cannot pass a value of type `::String` as an argument of type `bool`\n  ::String <: bool\n    ::String <: (true | false)\n      ::String <: true","context":{"self_type":"::User","class_name":"::User","method_name":"greet"},"enclosing_call":{"method_name":"save","start":{"line":8,"column":4},"end":{"line":8,"column":25},"arguments":[],"keywords":{"validate":"::String"},"keyword_splats":[]}},
 {"code":"Ruby::NoMethod","severity":"error","start":{"line":10,"column":4},"end":{"line":10,"column":11},"header":"Type `::User` does not have method `publish`","message":"Type `::User` does not have method `publish`","call":{"method_name":"publish","receiver_type":"self","return_type":"untyped","start":{"line":10,"column":4},"end":{"line":10,"column":35},"arguments":[],"keywords":{"at":"::Time","by":"self"},"keyword_splats":[],"self_type":"::User"},"context":{"self_type":"::User","class_name":"::User","method_name":"greet"}}]},
{"path":"sig/invalid.rbs","kind":"signature","diagnostics":[
 {"code":"RBS::UnknownTypeName","severity":"error","start":{"line":2,"column":38},"end":{"line":2,"column":51},"header":"Cannot find type `::UnknownRecord`","message":"Cannot find type `::UnknownRecord`"}]}
],"targets":[
{"name":"app","source_files":["app/broken.rb","app/chain.rb","app/room.rb","app/user.rb"],"signature_files":["sig/invalid.rbs","sig/model.rbs","sig/room.rbs"],"libraries":[{"name":"core","version":null,"path":"/gems/rbs-4.2.0/core"},{"name":"stringio","version":null,"path":"/gems/rbs-4.2.0/stdlib/stringio/0"}],"library_error":null,"collection":null}
]}
```

This is `test/fixtures/json_output` with `--calls`, shortened: each list keeps some of its entries, and the library paths are shortened.

### Top level

| Field | Value |
| --- | --- |
| `version` | `1`. A change that removes or renames a field, or changes what one means, raises it. A new field does not. |
| `files` | Every file that `--save-expectations` considers (the Ruby and signature files of each target's own patterns), with or without diagnostics, sorted by path. |
| `targets` | Each target of the Steepfile, in the Steepfile's order. |

### A file

| Field | Value |
| --- | --- |
| `path` | Relative to the Steepfile's directory, as Steep prints it. |
| `kind` | `"ruby"` or `"signature"`. A path that any target's `signature` patterns match is a signature file, even when a `check` pattern matches it too, as Steep reads it. |
| `status` | Ruby files only. The state of Steep's `TypeCheckService::SourceFile`: `"typed"` (`with_typing`), `"syntax_error"` (`with_syntax_error`: the file or a type annotation in it does not parse), or `"no_data"` (no typing and no error). |
| `unchecked` | Ruby files only. The code the type checker did not check, each `{"reason", "start", "end", "message"}`; empty when it checked everything. See below. |
| `stats` | Ruby files only. With a typing, `{"typed_calls", "untyped_calls", "error_calls"}`, the counts `steep stats` prints for the file; `null` without a typing, where `steep stats` prints an `error` row. |
| `diagnostics` | In the order `--save-expectations` writes them: by start, end, code, severity, and message. A signature file's diagnostics are those `TypeCheckService#validate_signature` gives it (`RBS::UnknownTypeName`, `RBS::DuplicatedMethodDefinition`, ...), and Steep reports each as an error. |
| `calls` | Ruby files with a typing, and only with `--calls`: every call of the file. See below. |
| `values` | Ruby files with a typing, and only with `--values`: every place that gives a value, in the order they start, each `{"kind", "name", "start", "end", "type", "state"}`. `type` is `null` where the checker has none. [coverage.md](coverage.md) says what a place is, and what each `kind` and `state` means. |

### Unchecked code

| `reason` | Where | `start`, `end` | `message` |
| --- | --- | --- | --- |
| `syntax_error` | The Ruby file does not parse; status `syntax_error`. | The error's range. | The `Ruby::SyntaxError` header. |
| `annotation_syntax_error` | A type annotation (`@type`, `@implements`, ...) does not parse, and Steep keeps no typing for the whole file; status `syntax_error`. | The annotation's range. | The `Ruby::AnnotationSyntaxError` header. |
| `unexpected_error` | In a typed file: the check of a node raised (as for `super(...)` in a `define_method` block of a class body, where Steep finds no method context), and the node and its descendants are `untyped` (`Ruby::UnexpectedError`). In a file without data: the check of the whole file raised. | The node's range, or `null` for the whole file. | The `Ruby::UnexpectedError` header, or `null`. |
| `encoding_error` | The file is not UTF-8; status `no_data`. | `null` | `null` |
| `signature_error` | The target's signatures did not load, so Steep checked none of its Ruby files; status `no_data`. The signature files carry the reason. | `null` | `null` |

These are listed whatever the severity configuration does with the diagnostics, which can hide `Ruby::UnexpectedError` and the syntax errors.

### A diagnostic

| Field | Value |
| --- | --- |
| `code` | `Ruby::NoMethod`, `RBS::UnknownTypeName`, and so on. |
| `severity` | `"error"`, `"warning"`, `"information"`, or `"hint"`, as the target's diagnostic configuration gives it. |
| `start`, `end` | `{"line": L, "column": C}`. `line` counts from 1 and `column` from 0, in characters (code points), as the console report and `--save-expectations` count them. |
| `header` | The first line of the message, Steep's `header_line`. |
| `message` | The full message, Steep's `full_message`: the header and any detail lines, joined by `\n`. |
| `call` | Present only on a Ruby diagnostic whose node is a call: a `send`, a `csend`, or a block (`block`, `numblock`, `itblock`) on one. Other diagnostics, such as `Ruby::ArgumentTypeMismatch`, whose node is an argument, have none. |
| `context` | Present on a Ruby diagnostic the type checker reported (one in `typing.errors`): the context at the diagnostic's start, as `typing.cursor_context.context` gives it after a `TypeCheckService.type_check` with that cursor. `{"self_type", "class_name", "method_name"}`: the self type; `module_context.class_name`, the class or module whose body the position is in (`::Object` at the top level); and `method_context.name`, the bare name of the method being defined (`greet`, also for `def self.greet`), or `null` outside a method. The diagnostics Steep adds around the typing (`Ruby::SyntaxError`, `Ruby::AnnotationSyntaxError`, the ignore comment diagnostics) have none. |
| `enclosing_call` | Present on a Ruby diagnostic whose node is no call (so it has no `call`) and sits in the argument list of one, such as `Ruby::ArgumentTypeMismatch` on a keyword value: the innermost `send` or `csend` whose arguments (its children from the third on) hold the diagnostic's node, reached through receivers and argument expressions but not out of the body of a block, a method, a class, or a module. `{"method_name", "start", "end", "arguments", "keywords", "keyword_splats"}`, with `block_pass` when the call passes one: the send's name and range, and its arguments as in `call`. A diagnostic on a node Steep built (see below) has none. A diagnostic on a call, such as `Ruby::UnresolvedOverloading`, has the call's arguments in `call`. |

### A call

Each type is the string Steep's `to_s` gives (`::Integer`, `singleton(::User)`, `(::String | nil)`, `untyped`, `self`).
Where Steep keeps a test's `Logic::Env` instead of a type, the value type of the test is written.

| Field | Value |
| --- | --- |
| `method_name` | `typing.call_of(node:).method_name`. `null` (with the next two) when the typing holds no call for the node. |
| `receiver_type` | `call_of(node:).receiver_type`. A call without a receiver has `self`; its meaning is `self_type`. |
| `return_type` | `call_of(node:).return_type`. |
| `start`, `end` | The range of the send, without a block on it, as `enclosing_call` and a call of `--calls` give it. |
| `arguments` | Each argument of the call except the keyword arguments and the block pass, in order: `{"node": <node type>, "type": <typing.type_of(node:)> or null}`. `node` is the parser gem's node type (`int`, `lvar`, `hash`, `splat`, ...). A braced hash is a positional argument, and it has `entries` too: each of its pairs whose key is a symbol literal, name to `type_of` the value node or `null`, as `keywords` gives them. `where({state: "draft", count: 1})` has `"entries":{"state":"::String","count":"::Integer"}`, where the hash's own type joins the values as `(::String \| ::Integer)`. A pair with any other key, and a `**value` in the braces, are left out. |
| `keywords` | The keyword arguments (`kwargs`) whose key is a symbol literal: name to `type_of` the value, or `null`. A pair with any other key is left out. |
| `keyword_splats` | The type of each `**value` among the keyword arguments, or `null`. |
| `block_pass` | Present when the call passes `&value`: its type, or `null` (also for a bare `&`). |
| `self_type` | Present only on a call without a receiver: the self type of the innermost context at the start of the call (the `begin_pos` of the call node), as `typing.cursor_context.context.self_type` gives it after a `TypeCheckService.type_check` with that cursor. Inside a lambda in a class body, it is the class's singleton type. |

`null` for a type means the typing has none for the node: Steep's `type_of` raises `UnknownNodeError` there.


### A call of `--calls`

Every `send` and `csend` node of the file, in the order of their start (an outer call before the calls inside it), whether or not a diagnostic sits on it.
Then every other call the typing records (`typing.method_calls`), by start: the call of a `super` (or of a block on one), and the calls of the nodes Steep builds around the tree's nodes (see below).

| Field | Value |
| --- | --- |
| `method_name` | The method name the node calls; for a call that is no send of the tree, `call_of(node:).method_name`. |
| `node` | The node `call_of` is asked about: `"send"` or `"csend"`, or the block (`"block"`, `"numblock"`, `"itblock"`) when the call has one, since Steep records such a call on the block. For the other calls, the type of the node the typing records the call on: `"super"`, `"block"`, or for a built node `"send"`. |
| `start`, `end` | The send's range, without its block. For the other calls, the range of the node the call is recorded on; a built node has the range of the tree node Steep built it from (see below). |
| `kind` | The class of `call_of(node:)`: `"typed"` (`Typed`, `Special`), `"untyped"` (`Untyped`: the receiver is `untyped`), `"no_method"` (`NoMethodError`), or `"error"` (`Error`: the arguments or the block do not fit). `null`, with the next two, when the typing holds no call for the node, as in a branch Steep does not type. |
| `receiver_type` | `call_of(node:).receiver_type`; `self` for a call without a receiver. |
| `return_type` | `call_of(node:).return_type`. |
| `receiver` | Sends of the tree only. `{"node": <node type>, "type": <type_of(node:)> or null}` of the receiver, or `null` for a call without one. |
| `built` | `true` on a call recorded on a node Steep built, which a tool cannot reach from the tree. Absent otherwise. |
| `receiver_chain` | Present when the receiver's type is `untyped`: the receiver, its receiver, and so on, each `{"node", "start", "end", "type"}`, until a node that is not a call or has no receiver. It says where along `a.b.c.d` the type was lost. The root, the last link of the leading run of `untyped` links, also has `context` and, for an `ivar`, `in_type_env`; see below. |
| `arguments`, `keywords`, `keyword_splats`, `block_pass` | Sends of the tree only. The send's arguments, as a diagnostic's `call` gives them. |
| `method_decls` | Present when `kind` is `"typed"` or `"error"`: the name of each method the call resolved to, whether an overload takes it or not, `method_decls.map { _1.method_name.to_s }` with each name once, as Steep prints a `MethodName` (`::Room#current_act`, `::Room.find`, `::Kernel#require` for a method a module defines). |
| `self_type` | Present on a send of the tree without a receiver: the self type at its start, as a diagnostic's `call` has it. |

The context of a chain's root is the context at the root's start, as a cursor check gives it (as for a diagnostic's `context`), or `null` where no context holds the position:

| Field | Value |
| --- | --- |
| `self_type`, `class_name`, `method_name` | As in a diagnostic's `context`. |
| `method_signature` | `null` outside a method. In one, `{"files", "method_type"}` of `method_context`: `files`, the buffer name of the member of each of `method_context.method.defs` (`sig/room.rbs`, an absolute path for a library), or `null` when the method has no definition in the signatures; `method_type`, whether `method_context.method_type` is set, by a definition or by a `@type method` annotation. A method with `"files": null, "method_type": false` is not declared at all. |
| `in_type_env` | On an `ivar` root only: whether `context.type_env[name]` holds a type for the instance variable, from the class's signature or an annotation. |

The untyped calls `steep stats` counts are the calls whose `kind` is `"untyped"`, and the calls of each kind, the sends of the tree and the others together, are what `stats` counts.
A tool that counts untyped calls per file and method name the way it reads Steep's `typing.method_calls` gets the same counts from `calls`.

A Rails application has hundreds of thousands of calls, so the list is left out unless `--calls` asks for it.

### A target

| Field | Value |
| --- | --- |
| `name` | The target's name. |
| `source_files` | The Ruby files the target type checks, sorted: each is the first target's whose `check` patterns (or a group's) match it, and no target's `signature` patterns match it. |
| `signature_files` | The signature files the target owns, sorted: the first target's whose `signature` patterns match them. |
| `libraries` | The directories the target's environment loader reads, in its order (`Target#new_env_loader`, then `EnvironmentLoader#each_dir` after `load` adds `stringio`): `{"name", "version", "path"}`, with the name `"core"` for the core directory, and `"version"` as the library was asked for (`null` when no version was named). Each path is absolute. `null` when a library cannot be found. |
| `library_error` | `null`, or the message of `EnvironmentLoader::UnknownLibraryError` (`Cannot find type definitions for library: name (version)`). |
| `collection` | `null` without an rbs collection configuration. Otherwise `{"config", "lockfile", "status", "message", "directory"}`: the configuration and its lockfile (absolute), the state `Options#load_collection_lock` leaves, the first line of the error `steep` prints for it, and where the collection is installed (`Lockfile#fullpath`) when the lockfile could be read. |

The states of a collection:

| `status` | `message` |
| --- | --- |
| `installed` | `null` |
| `config_missing` | ``rbs-collection configuration is missing: `<config>` `` |
| `lockfile_missing` | ``Run `rbs collection install` to generate missing lockfile: `<lockfile>` `` |
| `broken` | `rbs-collection setup is broken:` (the lockfile does not parse) |
| `not_installed` | ``Run `rbs collection install` to set up RBS files for gems``. `steep check` installs the collection then; Scarp does not reach the network. |

A target whose collection is not `installed` loads no collection library, as Steep does.

## `scarp stats`

`scarp stats` prints what `steep stats --format=csv` prints: a row for each Ruby file each target could check, with its typed, untyped, and erroneous calls (`Typed`, `Untyped`, and `Error` or `NoMethodError` method calls of its typing), the total, and the typed percentage; a file without a typing is an `error` row.
Rows come in the order `steep stats` collects them from its workers, so `--jobs` (and `CI`) change the order as they do for Steep.
`--format=csv` is accepted; the table that `steep stats` prints on a terminal is not.

## What is compared with Steep

`test/support/steep_json.rb` drives Steep 2.2.0 the way an embedding tool does: `TypeCheckService.new(project:)`, `update(changes:)` with every file, `typecheck_source(path:, target:)` for each Ruby file and `validate_signature(path:, target:)` for each signature file, then `call_of`, `type_of`, `method_calls`, and a second `type_check` with a cursor for each context and self type; the targets come from `Project::Target`.
It prints the same document.
`tests/json_output_parity.rs` compares it, line by line, with `scarp check --format=json --calls --jobs=1 --severity-level=hint` on Steep's smoke projects and `test/fixtures/json_output`.
The backtrace of a `Ruby::UnexpectedError` is one known difference: Steep's `message` lists the frames of the Ruby exception it rescued, which are lines of Steep's own source files, and Scarp's `message` is the header line alone. The test compares the header lines of those messages.
`Logic::Env` types inside another type are the other known difference: Steep prints such a type as `(nil | #<Steep::AST::Types::Env @type=bool, @truthy=..., @falsy=...>)` (the type of `a && (b == c)`), and Scarp, which keeps a test's environment only at the top of a node's type, prints `(nil | bool)`.
`tests/stats_parity.rs` compares `scarp stats --jobs=2` with `steep stats --format=csv --jobs=2` on the same projects.

Fresh type variables (`T(12)`) are numbered as one `steep check` worker numbers them.
Steep driven in-process numbers them on from wherever its counter stands, so a message that names one can carry another number there.

Steep builds some nodes around the nodes of the tree, and types them as calls of their own:

| Code | Built call | `method_name` | Range |
| --- | --- | --- | --- |
| `when pattern` | `pattern === value` | `===` | the pattern's |
| `x += 1` (`x` a variable) | `x + 1` | `+` | the right-hand side's |
| `a.b += 1` | `a.b + 1`, and `a.b=(...)` | `+`, `b=` | the right-hand side's, the left-hand side's |
| `a.b \|\|= v`, `a.b &&= v` | `a.b=(v)` | `b=` | the whole assignment's |

The built node shares the tree's nodes; Scarp's built node holds copies of them.
So the typing holds the copies, and `--calls` and `stats` find a tree node's call and type through a copy that is equal to it, range included, and count a call recorded on two copies once, as Steep counts it on the one shared node.
A recorded node equal to no node of the tree is a built node, a call of its own.

## Cost

The contexts come from a second type check of a file with a cursor at each position, which answers every position of the file in one pass; Steep needs one type check per cursor.
On Steep's own repository at `--severity-level=hint` (3117 diagnostics), one worker took 2.8 s for `--save-expectations`, 4.6 s for `--format=json`, and 5.5 s with `--calls`, which writes 26 MB: the self types of receiverless calls and the contexts of chain roots put a cursor check on most files.
