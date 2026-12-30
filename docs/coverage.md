# `scarp coverage`: which places have a type

`steep stats` counts method calls. A project also has parameters, locals, constants, and literals, and a share that leaves them out says little about how much of the code has a type.
`scarp coverage` counts every place in the text that gives a value, and says how much the checker knows of each.

```sh
scarp coverage                          # a table over the files of the Steepfile
scarp coverage app/models               # over some of them
scarp coverage --format=json            # the same counts as JSON
scarp check --format=json --values      # each place, with its type
```

It takes the options of `scarp check`. It reports no diagnostic, and exits with 0 when it could count and with 2 when the check cannot run.

## What is a place

A place is where the text makes, reads, or binds a value. Each such value is one place, however many nodes of the tree it passes through.
The places are chosen from the text alone, before any type is looked up. So code that the checker skipped is still counted, and no share grows because the checker gave up.

| Kind | What is counted |
| --- | --- |
| `call` | A call, with its block if it has one. `super`, `yield`, and an operator such as `a + b` are calls. |
| `local_read` | A read of a local or of a parameter. |
| `instance_variable_read` | A read of `@x`. |
| `global_read` | A read of `$x`, `@@x`, or `$1`. |
| `constant` | A read of a constant. Most are names of classes. `A::B` is one place. |
| `self` | `self`, where the text writes it. |
| `operator_write` | The value of `x += 1`, `@x \|\|= y`, and `x &&= y`, which is neither side alone. |
| `other` | A shell command in backticks, `defined?`, `x in pattern`, and a flip-flop. |
| `parameter` | A named parameter of a method, with the type it has in the body. |
| `block_parameter` | A named parameter of a block or a lambda. |
| `binding` | A name that gets a value no expression of its own gives: `a, b = pair`, `rescue => e`, `for x in xs`, and a name in a pattern. |
| `literal` | A number, a string, a symbol, a regexp, `true`, `false`, or `nil`. |
| `collection_literal` | `[...]`, `{...}`, keyword arguments, and a range. |
| `lambda_literal` | `-> { }` and `lambda { }`. |

The last three are the literals. Their class is written in the text, so the table adds them up apart, and `without literals` is the number to look at.
A `literal` is always `typed`, with the class that the text shows, also where its place asks for a wider type (`:items` in `includes(:items)`). A list, a hash, or a lambda is `partial` where something in it has no type, as `[x]` with an untyped `x`.
Names of classes are nearly as sure, so read the row `constant` beside that number too.

## What is not counted twice

What only hands on a value that is a place already is no place:

- a write: `y = f(x)` is `f(x)` and `x`; so is `a.b = v`, which gives `v`;
- parentheses, a sequence, `if`, `case`, `and`, `or`, a loop, `return`, and a splat;
- the symbol key of a pair, which is a name;
- the text around `#{}` in a string, which is part of the literal. The code inside is counted.

What gives no value at run time is no place either: the name after `def`, `class`, and `alias`, the operand of `defined?`, an unnamed `*`, and a block's local (`|a; b|`).

A call counts even when nothing reads its result, as `has_many :orders` in a class body.

## What the columns say

| Column | Meaning |
| --- | --- |
| `typed` | The type holds no `untyped`. An interface counts here, though it names methods and no class. |
| `partial` | The type says something and holds an `untyped`, as `Array[untyped]` does. |
| `untyped` | `untyped`, or a union with `untyped` in it, which lets every call through. |
| `void` | `void` or `top`: no caller may use the value. |
| `unchecked` | The checker has no type for the place. |

`typed %` is `typed` over all places of the row, rounded down, so 100 means every one. `partial`, `void`, and `unchecked` stay in the count and never count as typed.

A file that could not be checked, as one with a syntax error, has no tree to count in. The last lines name each such file with the reason, and the shares above them say nothing of it.
Where the signatures of a target do not load, that is every file.

## What the numbers do not say

- A type can be wrong. A signature that claims too much makes a place `typed`.
- Steep takes the first overload that fits an untyped argument, and the call then has that overload's type. It counts as `typed`.
- Steep leaves out the untyped arm where two branches join, so `c ? "s" : x` with an untyped `x` counts as `String`. With `--exact-joins` it counts as `untyped`. Give that flag when the number should be a careful one.
- Steep does not look at `case ... in`. Its places, the subject included, are `unchecked`.
- A type alias counts by its name, also when it stands for `untyped`.

`tests/coverage.rs` holds short pieces of Ruby with the places a person counted in each.
