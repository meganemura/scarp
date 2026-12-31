# Flags that go beyond Steep

Without a flag, Scarp reports what Steep reports. Each flag below changes that on purpose, and does nothing until it is given.

| Flag | What changes |
| --- | --- |
| `--with-fixes` | `--results` marks a value `chosen_by_untyped` in places where Steep's reading misses that an untyped argument chose the overload. |
| `--exact-joins` | A join keeps the untyped arm and the nil that Steep leaves out, as in `c ? "s" : untyped`, `x \|\|= y`, and `x&.name && y`. |
| `--untyped-answers=NAME:TYPE,...` | A call by a listed name on an untyped receiver has the type that the caller names. |
| `--every-overload` | A refusal goes when it stands only on the overload that an untyped argument chose, and another overload makes the code right, with every other use of the same value. A use behind a condition is not held against what follows it: `return v.upcase if text; v.abs` may be right. What is wrong further on is refused there: `at(x).map(&:name).frist` at `frist`. |
| `--split-arguments` | A call that no overload takes for a union argument is typed by each member of the union: `f(c ? 1 : "s")` with `(Integer) -> A \| (String) -> B` is `A \| B`. A call with a block keeps its refusal. |
| `--narrow-values` | A method called on the nil that a read gives for sure is refused where the text shows the value, as `{ a: 1 }[:b] + 1`, and so is an Integer divided by 0 (`Ruby::ZeroDivision`). A read has the one class that the text shows, as in `["x", 3][1] + 1`, so a refusal that the text disproves goes. |
| `--past-nil` | A call that is refused since the receiver may be nil keeps its refusal and is typed as the same call on the other classes: `user.name.upcsae` with `User?` is refused for the nil and for the misspelled name. The call stays untyped where another class of the receiver lacks the method too. What follows is read by Steep's own rules with the new type, so it can bring any diagnostic that the code has with `User`, and a refusal further on can go or name another type. |
| `--pattern-writes` | After `literal => name`, the local has the type of the integer, float, string, symbol, boolean or nil literal. Only simple straight-line code at the top level or in an ordinary method qualifies. Calls with arguments, blocks, branches, other pattern bindings and regexp capture assignments keep the default rules for that scope. |

`--results`, `--calls`, `--values`, `scarp check --format=json`, and `scarp coverage` only add output: see [json-output.md](json-output.md) and [coverage.md](coverage.md).

A new flag adds one row here, in the commit that adds the flag.
