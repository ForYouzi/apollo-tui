# Several Machines

[简体中文](Several-Machines-zh-CN)

A workspace can have programs on several machines: an agent on this computer, a build on `devbox`, a shell on `office`. They have one name, one tab bar and one place in the sidebar. Each program stays on its machine. Only its screen and your keys go over SSH.

[Saved machines](Remote#saved-machines) says how to add a machine. Every machine needs only apollo-core.

## See them together

Press `prefix+m`, or click the first heading of the sidebar and choose `Workspace` below `Group by`. Then each workspace lists all its agents and terminals, whichever machine they run on. What runs on another machine has the name of that machine at the right of its second line. [Group by machine or workspace](Usage#group-by-machine-or-workspace) has the details.

The tab bar has the tabs of all machines: those of this computer first, then those of the others in the order of your list of machines. A sign at the left of a tab means that something in it runs on another machine. The keys count all tabs from the left: `prefix+1` to `prefix+9`, and the ones for the next and the previous tab. A click on a tab of another machine goes there.

Without another machine, all looks as before.

## Start something on a machine

**An agent.** Open `Start an agent...`. With an empty search, `Left` and `Right` choose the machine, and a click on its name does too. The list shows what is installed there. The palette has the same for each machine that is not in front: `Start an agent on devbox...`.

**A terminal.** The palette has `New terminal on devbox`.

Both start in the workspace in front. When it has nothing on that machine yet, Apollo asks for the folder there. It proposes the folder of the workspace, as seen from your home folder. When that folder is not there, Apollo says so and asks again, and nothing starts. From then on the workspace is on that machine too, and the next start doesn't ask.

The window goes there when the terminal or the agent runs. What you type until then waits for it. If you choose another tab meanwhile, the window stays there.

`Ctrl+w` in the list starts the agent in a new workspace on that machine.

## Join and separate

Two workspaces on different machines can become one. Choose `Join with another workspace...` in the menu of a workspace or in the palette, then the other workspace. The one where you chose it gives its name, also when nobody named it: then all parts keep the name that it shows. Nothing is moved or stopped. Two workspaces that both have something on the same machine can't be joined, and the list says so.

`Separate devbox again` makes what is on `devbox` a workspace of its own again. The programs run on.

A new name for the workspace goes to all its machines. One that is away gets it when it is back.

## Panes of several machines in one tab

A tab can show programs of several machines side by side. Move them as [on one machine](Usage#move-tabs-and-panes):

- drag a tab from the tab bar onto a pane, or the row of a pane in the sidebar;
- hold it for half a second over another tab to bring that to the front;
- or press `prefix+shift+t`, which lists the tabs of all machines.

The program doesn't move to the other machine. Its pane there is shown in this tab instead, and its tab there is not in the tab bar while it has nothing else. `Move pane to new tab` gives it a tab of its own again.

A tab can't go as a whole to a machine that runs one of the programs in it. Apollo says which one, and nothing moves. Move that pane there first.

Such a tab has a line over each pane: the icon and the name of the program, its status, and the name of its machine when that is not this computer.

A pane from another machine works like every other one:

| What | Where it happens |
| --- | --- |
| Keys, paste, the mouse, scrolling, search, copy mode | In the program, on its machine |
| Dropped files and pasted pictures | They are copied to the machine of the program |
| `Rename pane`, the history in your editor | On the machine of the program |
| Links | In the browser of this computer |
| Split, resize, zoom, swap, move | In this tab |

A split beside such a pane starts a shell on the machine that has the tab, not on that of the pane.

Another window, the Apollo app, or an older Apollo can show the program in its own tab on its machine at the same time. It is the same program.

## When a machine is away

Its programs run on. What they showed last stays on the screen.

- At once its name has the sign `◐`. What you type now waits, and arrives when the line is back within 10 seconds.
- After 3 seconds its panes are dim. The last row says what happens next, such as `◐ devbox is away for 5m. Its programs run on. Apollo connects again by itself.` A click on it tries again at once.
- After 10 seconds nobody keeps what you type. Apollo says `Your keys were not sent` once, and they don't arrive later either.

What you type goes to the program that you chose, or to none. If that one can't get it, as its machine is away or a start or a move failed, Apollo says `Your keys were not sent`. The same happens when you type during a drag. The rest of that line is not sent either, also when another pane has the focus by then. A new line begins after `Enter` or a pause of a second.

When the machine needs you to sign in, or you disconnected it, that row says so. Click it, or press `Enter` in the pane.

A window also shows this after a start: it keeps what it saw last of each machine, and shows it dim until the machine answers. Nothing is named, closed or moved by it. It has the names that you gave, the kinds of the programs, their folders and states. It never has what a program was started with, or a title that a program gave itself. It is in the folder `client-shell` of the state folder, where only you can read it, and goes when you remove the machine.

Panes of other machines in the same tab go on all the time, also when the machine that has the tab is away. You can't go to another pane of that tab then, or change its panes.

## Close

| You close | Ends | Stays |
| --- | --- | --- |
| A pane | The program that you see there, also one of another machine | |
| A tab | The programs that you see in it, also those of other machines | A program of this tab that you moved into another tab |
| A tab, and keep its agents | The other programs in it | Agents, and what Apollo can't check in time |
| A workspace, its part on one machine, or a worktree | What belongs to it, also when you see it elsewhere | Programs of other workspaces that are only shown in it. They go back to their own tabs |

Before it closes a tab or a workspace with programs of several machines, Apollo asks and lists them. A list that is longer than the window scrolls with the arrow keys or the wheel, and `Enter` works once you saw its end. Programs of a machine that is away run on, and only their panes here go. Nothing closes while the machine that has the tab is away, or while nobody can say what one of its panes shows. When something changed by the time you say yes, nothing ends, and Apollo asks again.

An agent can start others on another machine. They stand below it in the sidebar and end with it. A click on one goes to its machine and opens it over the tab, where you can type to it. `prefix+t` gives it a tab of its own in the same workspace, and then it runs on without its starter. The question before a close lists those that end with it.

A workspace on several machines has two ways to close:

- `Close Shop on all machines...` in the palette, or `Close` in its menu, when the sidebar is by workspace.
- `Close on devbox...` ends only what runs there. Tabs with programs of other machines stay, and you stay in the workspace.

The question lists every program:

- **Ends now**: it is in reach.
- **Ends when devbox is back**: an agent there that an agent in this list started. It ends with its starter.
- **Runs on**: its machine is away, it only stood here, or you keep it. It is not closed later either.

What is still being started is in the list too.
