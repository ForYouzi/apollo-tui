# Agents

[简体中文](Agents-zh-CN)

Apollo TUI and the Apollo app know the same coding agents, and say the same about them. This page is the contract between the two, the hooks and apollo-core. The code for it is the crate `crates/apollo-agents`. It reads no file and calls nobody: a client gives it what it needs and does what comes out. The files in its folder `examples` show what comes out. Each client can read them in its own tests.

## Agents

An agent has one word, its label. Labels, reports, documents and commands use only this word. Other spellings are read, never written.

| Agent | Label | Hook tells the state | Comes back in its conversation |
| --- | --- | --- | --- |
| Pi | `pi` | yes | yes |
| Claude Code | `claude` | no | yes |
| Codex | `codex` | no | yes |
| Gemini | `gemini` | no hook | no |
| Cursor | `cursor` | no | yes |
| Devin | `devin` | no | yes |
| Antigravity | `agy` | no | yes |
| Cline | `cline` | no hook | no |
| oh-my-pi | `omp` | yes | yes |
| Mastra Code | `mastracode` | yes | yes |
| OpenCode | `opencode` | yes | yes |
| Copilot | `copilot` | no | yes |
| Kimi | `kimi` | yes | yes |
| Kiro | `kiro` | no hook | no |
| Droid | `droid` | no | yes |
| Amp | `amp` | no hook | no |
| Grok | `grok` | no | yes |
| Hermes | `hermes` | no | yes |
| Kilo Code | `kilo` | yes | yes |
| Qoder | `qodercli` | no | yes |
| Qwen Code | `qwen` | no | yes |
| Letta | `letta` | no | yes |
| Maki | `maki` | no hook | no |
| Muse | `muse` | no hook | no |

`examples/agents.json` has the name, the icon, the color and the command of each. An agent that is not in this list keeps its own word.

## Which agent runs

The processes of a terminal say which agent it has. Core gives them with `terminal.processes`. The agent is in front, behind a shell or gone. When the list is not whole, nothing is known, and a client changes nothing. An agent is its process with its start time: a later process with the same number is another agent.

What a screen says is read with rules, one file for each agent. A person can have rules of their own, and a client can load newer ones. Oh-my-pi and Mastra Code have none, because their hooks tell the state.

## Labels

These labels are on the terminal of the agent.

| Label | Value | Written by |
| --- | --- | --- |
| `apollo.conversation` | `<agent>/<id>`, for example `claude/98eb3f24-ff28-46d9-b8ef-923a94959ad1`. Pi and oh-my-pi have the path of a file as id | The hook |
| `apollo.conversation-pid` | The process that has it open | The hook, in the same call |
| `apollo.conversation-folder` | What `CLAUDE_CONFIG_DIR` or `CODEX_HOME` says for this process | The hook, in the same call |
| `apollo.resume` | How this process starts again | The first client that sees the agent |
| `apollo.name` | The name that a person gave the agent | A client, from `apollo.names` |
| `apollo.name-kind` | The agent that the name belongs to | A client, from `apollo.names` |

- `apollo.conversation` and its folder count only while the process of `apollo.conversation-pid` is in the terminal. So an old label never counts for a new agent.
- Core drops an empty label. The label of this process without a folder means the default folder. Without the label of this process, the folder is not known. Then a client that can't read the environment of the process does not write `apollo.resume`.

## Reports

A hook tells the state with `apc report <state> --app <agent> --source apollo.<agent>`. The state is `working`, `idle` or `blocked`. A text for the person comes with `--message=`. Only the agents with "yes" in the list above do this. What the others do is known from their screen and from what the program itself reports.

## Hooks

A hook is a small script or plugin in the folder of the agent. The settings of the agent start it.

- A hook needs only `apc`, from `PATH` or from the place where core is installed. It needs no program of a client.
- It does nothing outside of a terminal of core, that is without `APC_TERMINAL_ID`.
- It prints nothing that the agent reads, never fails, and never keeps the agent waiting for more than a second.
- An agent inside of another agent tells no conversation: the terminal belongs to the outer one.

Install, check and remove only make a plan: which files to write, to change and to remove, in this order. The client reads and writes the files, on this computer or through the core of another one. A file of a person is changed only when it still is what the plan was made from. Its order, its form and its comments stay. A hook with another version, or one that is only partly there, is out of date. Installing it again replaces it.

`examples/hooks` has the settings of a person for each agent, and what is in them after installing and removing.

## Conversation and way back

Core starts an agent again when its terminal was lost, with the command from `terminal.resume`. Its key is the text of `apollo.conversation`. It has at most 256 bytes; of a longer path it is the end. One key has one command, so a conversation comes back once. When two terminals have the same conversation, the newer one keeps it.

`apollo.resume` is JSON, with the fields in this order:

```json
{"agent":"claude","pid":812,"started_ms":1798610951200,"argv":["claude","--model","opus","--resume","{conversation}"]}
```

1. The first client that sees the agent looks at its options, and writes the command without the conversation. `{conversation}` is its place.
2. The hook puts its conversation there and calls `terminal.resume`. It does so only when `agent`, `pid` and `started_ms` are those of its own process. So this works when no client is open, and also when a person opens another conversation.
3. When the label is about another process, or has an empty `argv`, the hook makes core forget its command. So a new agent never starts with the options of the one before it.
4. A client that is open calls `terminal.resume` itself when it wrote `apollo.resume` or when `apollo.conversation` changes. It is the same command, so it does no harm twice. An agent without a hook comes back only this way.

The rules about options are only in the crate:

- An agent comes back with its options, above all those about permissions, and without its first message.
- It never gets more rights than it had. With an option that is not known, `argv` is empty, and the person gets a shell.
- The options of Claude Code and Codex are known. The other agents come back when they were started without options, or only with those that pick a conversation.
- An agent whose folder was moved by a variable comes back with it. On Windows it gets a shell.

`examples/resume` has options, labels and commands. The hooks are tested with the same files.

## Names

The names that people give to agents are the document `apollo.names` in core.

| Part | What it has |
| --- | --- |
| `live` | By name: `terminal`, `kind`, and if known `session`. `starting_until_ms` while the agent is being started |
| `dormant` | By terminal: the `name` of an agent that does not run now, with its `kind` and `session` |
| `cleared` | By terminal: the label of a name that a person took away |

- A name belongs to one running agent. The terminal that had it first keeps it. The next one gets the name with a number, such as `api 2`.
- When the agent ends, its name is hidden. It is back when the same kind of agent runs there again, with the same conversation if one is known. Meanwhile another agent can take the name.
- The labels follow the document. A name that another client wrote only as a label is taken over.
