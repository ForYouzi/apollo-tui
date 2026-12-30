# apollo-agents

What Apollo TUI and the Apollo app know about coding agents. It draws nothing, waits for nothing,
calls nothing and touches no file. The contract in words is the Wiki page `Agents`.

- `Agent` is the list: label, name, icon, color, and the command that starts each.
- `processes` finds the agent of a terminal in what `terminal.processes` answers.
- `rules` reads the state of an agent off its screen. It is behind the feature `screen`.
- `hooks` plans how the hook of an agent is installed, checked and removed.
- `resume` says how an agent comes back in its conversation, and has the names of the labels.
- `names` is the document `apollo.names`.
- `examples` has one file for each case. Both clients run them.

## Tests

`cargo test` runs all that needs no other program. With `UPDATE_EXAMPLES=1` it writes the examples
again: read the difference before you commit it.

- `APOLLO_TEST_CORE=<folder with apc> cargo test --test core` runs every hook in a real core, with a
  stand-in for each agent. It needs `bash`, `python3` and `bun`.
- `bun test ./src/hooks/assets/hooks.test.ts` runs every hook against a stand-in for `apc`. The other
  `*.test.ts` files there are about the plugins. Run each file alone.

It uses no other crate of its repository. License: Apache-2.0, see `LICENSE` and `NOTICE`.
