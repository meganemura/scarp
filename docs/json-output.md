# `scarp check --format=json`

`scarp check --format=json` writes the diagnostics of `steep check` as one JSON document, for a tool that would otherwise run Steep's `TypeCheckService` in its own process and read the typing.
For each diagnostic that sits on a method call, it also writes what Steep's `Typing` holds about that call.

```sh
scarp check --format=json                      # the document on standard output
scarp check --format=json --output=check.json  # the document in a file (also `--output PATH`)
scarp check --format=json --severity-level=hint
```

The other options of `scarp check` apply as they do to the console report.
The document holds the diagnostics that `--severity-level` keeps (default `warning`), the same diagnostics that `--save-expectations` writes.
With `--save-expectations` as well, both files are written.
The exit status is that of the console report: 0 when no diagnostic is kept, 1 when one is, and 2 when the check cannot run (the message is on standard error and no document is written).

## The document

The text is UTF-8.
Strings are escaped as RFC 8259 requires: `"`, `\`, and the control characters; other characters are written as they are.
The document is one JSON value; a parser reads it whole (`JSON.parse(File.read(path))` in Ruby).
Each file and each diagnostic starts a new line, but the line breaks carry no meaning.

```json
{"version":1,"files":[
{"path":"app/models/user.rb","kind":"ruby","diagnostics":[
 {"code":"Ruby::NoMethod","severity":"error","start":{"line":3,"column":24},"end":{"line":3,"column":29},"header":"Type `singleton(::User)` does not have method `order`","message":"Type `singleton(::User)` does not have method `order`","call":{"method_name":"order","receiver_type":"self","return_type":"untyped","arguments":[{"node":"sym","type":"::Symbol"}],"keywords":{},"keyword_splats":[],"self_type":"singleton(::User)"}},
 {"code":"Ruby::NoMethod","severity":"error","start":{"line":10,"column":4},"end":{"line":10,"column":11},"header":"Type `::User` does not have method `publish`","message":"Type `::User` does not have method `publish`","call":{"method_name":"publish","receiver_type":"self","return_type":"untyped","arguments":[],"keywords":{"at":"::Time","by":"self"},"keyword_splats":[],"self_type":"::User"}}]},
{"path":"sig/model.rbs","kind":"signature","diagnostics":[]}
]}
```

### Top level

| Field | Value |
| --- | --- |
| `version` | `1`. A change that removes or renames a field, or changes what one means, raises it. A new field does not. |
| `files` | Every file that `--save-expectations` considers (the Ruby and signature files of each target's own patterns), with or without diagnostics, sorted by path. |

### A file

| Field | Value |
| --- | --- |
| `path` | Relative to the Steepfile's directory, as Steep prints it. |
| `kind` | `"ruby"` or `"signature"`. |
| `diagnostics` | In the order `--save-expectations` writes them: by start, end, code, severity, and message. |

### A diagnostic

| Field | Value |
| --- | --- |
| `code` | `Ruby::NoMethod`, `RBS::UnknownTypeName`, and so on. |
| `severity` | `"error"`, `"warning"`, `"information"`, or `"hint"`, as the target's diagnostic configuration gives it. |
| `start`, `end` | `{"line": L, "column": C}`. `line` counts from 1 and `column` from 0, in characters (code points), as the console report and `--save-expectations` count them. |
| `header` | The first line of the message, Steep's `header_line`. |
| `message` | The full message, Steep's `full_message`: the header and any detail lines, joined by `\n`. |
| `call` | Present only on a Ruby diagnostic whose node is a call: a `send`, a `csend`, or a block (`block`, `numblock`, `itblock`) on one. Other diagnostics, such as `Ruby::ArgumentTypeMismatch`, whose node is an argument, have none. |

### A call

Each type is the string Steep's `to_s` gives (`::Integer`, `singleton(::User)`, `(::String | nil)`, `untyped`, `self`).
Where Steep keeps a test's `Logic::Env` instead of a type, the value type of the test is written.

| Field | Value |
| --- | --- |
| `method_name` | `typing.call_of(node:).method_name`. `null` (with the next two) when the typing holds no call for the node. |
| `receiver_type` | `call_of(node:).receiver_type`. A call without a receiver has `self`; its meaning is `self_type`. |
| `return_type` | `call_of(node:).return_type`. |
| `arguments` | Each argument of the call except the keyword arguments and the block pass, in order: `{"node": <node type>, "type": <typing.type_of(node:)> or null}`. `node` is the parser gem's node type (`int`, `lvar`, `hash`, `splat`, ...). A braced hash is a positional argument. |
| `keywords` | The keyword arguments (`kwargs`) whose key is a symbol literal: name to `type_of` the value, or `null`. A pair with any other key is left out. |
| `keyword_splats` | The type of each `**value` among the keyword arguments, or `null`. |
| `block_pass` | Present when the call passes `&value`: its type, or `null` (also for a bare `&`). |
| `self_type` | Present only on a call without a receiver: the self type of the innermost context at the start of the call (the `begin_pos` of the call node), as `typing.cursor_context.context.self_type` gives it after a `TypeCheckService.type_check` with that cursor. Inside a lambda in a class body, it is the class's singleton type. |

`null` for a type means the typing has none for the node: Steep's `type_of` raises `UnknownNodeError` there.

## What is compared with Steep

`test/support/steep_json.rb` drives Steep 2.1.0 the way an embedding tool does: `TypeCheckService.new(project:)`, `update(changes:)` with every file, `typecheck_source(path:, target:)` for each Ruby file, then `call_of`, `type_of`, and a second `type_check` with a cursor for each self type.
It prints the Ruby files of this document.
`tests/json_output_parity.rs` compares it, diagnostic by diagnostic, with `scarp check --format=json --jobs=1 --severity-level=hint` on Steep's smoke projects and `test/fixtures/json_output`.

Fresh type variables (`T(12)`) are numbered as one `steep check` worker numbers them.
Steep driven in-process numbers them on from wherever its counter stands, so a message that names one can carry another number there.

## Cost

The self type of a receiverless call comes from a second type check of its file with a cursor, as it does in Steep; each distinct call start costs one more check of the file.
On Steep's own repository at `--severity-level=hint` (3117 diagnostics, 208 of them on a receiverless call), one worker took 5.0 s for `--save-expectations` and 7.1 s for `--format=json`.
