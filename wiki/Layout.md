# Layout

[简体中文](Layout-zh-CN)

Apollo TUI and the Apollo app show the same workspaces, tabs and splits when they use the same apollo-core. Close one, open the other, and go on. This page is the contract between the two. The code for it is the crate `crates/apollo-layout`, which is the same in both repositories. The files in its folder `examples` show what a change or a repair makes of a layout.

## Where it is

The layout is the document `apollo.layout` in apollo-core. Each machine has one, in its own core, so everybody who looks at a machine sees the same. Core keeps the document with a version, tells every client about a new one, and does not read it.

| Shared, in the document | Private, in each window |
| --- | --- |
| Workspaces: order, name, folder, worktree | Which workspace, tab and pane is in front |
| Tabs: order, name | Zoom, scroll position, selection |
| Splits: the tree, its order and ratios | Sidebar, theme, colors |
| Panes: program, name, number, folder | How small a pane is drawn |
| Agents without a pane | |

The place of each pane is the same everywhere. Its size can differ a little, as a window draws with its own smallest size. A client does not write only because its own rounding differs.

## Format

| Part | Fields |
| --- | --- |
| Layout | `schema`, `next_ws`, `workspaces`, `detached`, `moved`, `pending`, `closing`, `ended` |
| Workspace | `id`, `name`, `cwd`, `worktree`, `next_tab`, `next_pane`, `tabs`, `asked_for` |
| Tab | `id`, `name`, `automatic`, `root`, `layout`, `panes`, `asked_for` |
| Split | `split` (`right` or `down`), `ratio`, `first`, `second` |
| Pane | `terminal`, `number`, `label`, `cwd`, `argv`, `resume`, `plugin`, `right_click`, `app` |

- An id is `w1` for a workspace, `w1:t2` for a tab and `w1:p3` for a pane. The document counts them, and none is used twice. A pane that moves to another workspace gets a new id. `moved` finds it by the old one.
- `ratio` is the part of the first side, from 0.001 to 0.999, with up to six digits. More than two panes in a row are splits inside splits.
- `number` is the smallest free one in the workspace. A pane keeps it until it closes or leaves the workspace. Its default name is `<workspace> #<number>`.
- An empty name, `null` and no name mean the same: each client shows its own automatic name. `automatic` says that a client named the tab after what it started. A name given by a person ends that.
- A pane without a `terminal` has `app`: something that only one client can show. The other one keeps it, does not show it, and gives its place to the neighbour. A tab with only such panes is not listed there.
- Every part keeps fields that a client does not know. `app` on a split or on a pane in the tree is for how one client draws that part.
- Times are those of the core that has the document.
- A client that reads a higher `schema` than it knows never writes.

## Changes

A change is an intent, such as "close this pane" or "move this tab to place 2". The client reads the document, applies the intent, and writes with the version that it read. When somebody else wrote meanwhile, it reads again and applies the same intent again. The last action wins. No action needs a lock.

A change in one client is in the other within half a second, plus the time of the line to the machine. A client reads as soon as core tells it. It does not ask again and again, and it does not wait before it writes. While a border is dragged it writes at most every 100 ms, and once at the end.

## Programs

A program is never ended or lost because a client died in between. This is why some steps are written first.

| Step | Written before | Then |
| --- | --- | --- |
| Start | `pending`: the pane, its place, and who starts it | The program starts with the labels `apollo.pane` and `apollo.op`, then the pane is written |
| Close | The pane is gone, `closing` has its program | The program ends, then its entry goes |
| A program ended by itself | The pane is gone. `ended` has its place if there was an error | Core keeps the terminal for a minute. If it was a shutdown, core gives the program back, and the pane is where it was |

- When a process dies between two steps, the next client that repairs finishes them. It does so at once when it can tell that the process is gone, else after a minute.
- A client repairs when it starts, when its connection comes back, and when it missed something. Two that repair at the same moment do no harm: the second write is refused, and that client then finds nothing left to do. Labels that a program lacks are given again.
- A pane goes when its program exited or was killed, never because core lost it.
- Closing a pane ends its program. What a person put in the background there goes on.
- A program that somebody started with the label `apollo.space` gets a pane in that workspace, and with `apollo.tab` in that tab. A name that is no id makes a new one, and the next program with this name finds it.

## Labels

| Label | Meaning |
| --- | --- |
| `apollo.pane` | The pane of the program. Without it, and without a place in the layout, a program belongs to somebody else |
| `apollo.op` | The start that it belongs to |
| `apollo.detached` | An agent that runs without a pane |
| `apollo.by` | Who started it: `app` or `tui` |
| `apollo.pane-name`, `apollo.space-name`, `where` | Names for the lists and messages of core |

The crate gives the labels to change after each write. A program that leaves the layout and goes on loses all of them.
