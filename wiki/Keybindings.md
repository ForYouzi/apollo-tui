# Keybindings

[简体中文](Keybindings-zh-CN)

## Where bindings live

Keybindings live in the `[keys]` table of `~/.config/apollo/config.toml`. The prefix is `ctrl+q` when `keys.prefix` is unset or invalid. The shipped defaults match the portable [reference config](https://github.com/apollo-dev-tools/apollo-tui/blob/master/crates/apollo-app/tests/fixtures/dot_configs_apollo.toml). Explicit user bindings take precedence.

The table describes this source revision. Older releases may have different defaults; check your build with `apollo --version`.

In apollo, press the prefix, then `F10`, to open the global menu even with the sidebar hidden. Use the arrow keys to select, `Enter` to open, or `Esc` to close. If your config already binds `prefix+F10`, that binding wins. Without the prefix, `F10` keeps its normal behavior.

With the prefix, `F7` opens the focused workspace menu, `F8` the focused tab menu, and `F9` the focused pane menu. They are the same menus as right-click: use `Up` or `Down` to choose, `Enter` to activate, and `Esc` to cancel. A configured binding takes precedence over any of these shortcuts.

To move the focused workspace one place earlier or later without switching focus, press the prefix, then `Shift+Up` or `Shift+Down`. A parent and its linked worktrees move together. A linked child cannot be moved on its own. At either end of the list the workspace stays put. Configured bindings take precedence.

With the desktop sidebar expanded, press the prefix, then `Shift+Left` or `Shift+Right` to make it one column narrower or wider. `Ctrl+Left` and `Ctrl+Right` work too, but macOS uses them to switch Spaces by default, so they may not reach the terminal. `prefix+Ctrl+Home` restores the configured width. `prefix+F6` switches agent ordering between `in order` and `priority`, unless a script or plugin set an agent view of its own. `prefix+m` switches the list [between machines and workspaces](Usage#group-by-machine-or-workspace). These controls also work with mouse capture off. Configured bindings take precedence.

To hide or show one machine’s workspaces without switching machines, open the navigator (default `prefix+g`) with the desktop sidebar expanded. Select the machine header with `Up` or `Down` and press `Space`. The navigator closes and focus stays in your original pane. In the search field, `Space` still types a space.

In the navigator, `Enter` opens the highlighted row after Apollo has drawn it. If you move and press `Enter` before the highlight moves on screen, wait for the highlight, then press `Enter` again. If the selected machine reconnects, use an arrow key or change your search to choose a pane or workspace again. Press `Enter` once the result is highlighted.

Press `prefix+Up` for the previous agent or terminal and `prefix+Down` for the next agent or terminal in the order the sidebar draws them. Items in folded workspaces are skipped, and the step reveals the target row in the sidebar. These shortcuts change focus directly and wrap within the pinned workspace when `Focus workspace` is active. Set `keys.previous_agent` and `keys.next_agent` to remap or disable them. To skip terminals and step through agents only, use **Previous agent** and **Next agent** in the command palette, or bind `keys.previous_agent_only` and `keys.next_agent_only` (unbound by default).

Press `prefix+Alt+Down` or `prefix+Alt+Up` to preview another agent in the index without redirecting typing. Press `prefix+w` to select a tree row. `Up` and `Down` preview without moving the focus. `Left` folds a branch and `Right` expands it; `h` and `l` keep their pane-focus bindings. `>` and the selection highlight mark the preview while the active row uses its focus highlight. Press `Enter` after the preview is drawn to focus that workspace or agent. Inside the tree selector, bare `r` renames the selected workspace on the active machine without switching focus. Outside the selector, the default `prefix+r` reloads the config, and `prefix+Shift+R` opens pane resize mode. Workspace commands such as `W` (rename), `D` (close), and `Shift+N` (new workspace) use that displayed workspace, including through confirmation. `r` on an agent renames that agent without focusing its pane. Switch machines before acting on a workspace on another machine. Pane commands require the focused context. If a selected row disappears, use `Up` or `Down` to choose a nearby row and wait for its highlight before pressing `Enter`. `Esc` or the prefix cancels. On a small screen or with a compact or hidden sidebar, selection is temporary and does not change your sidebar preference.

## Control mode

Press the prefix to enter control mode. The whole tab bar turns red, and the hostname at its left becomes `Control Mode`. The active tab gets a light background, and a tab with a blocked agent is bold and underlined. Free space shows how to go back to typing and how to list the keys. Every key is now a command, and you stay in control mode until you press `Esc`. For example, press `ctrl+q`, then `Shift+Left` several times to narrow the sidebar, then `Esc` to type again. Screens call typing `Normal Mode`.

`prefix+x` in these pages and in `config.toml` means: `x` in control mode. Press the prefix, then `x`; once control mode is on, `x` alone is enough. The command palette says when each key works: `Control Mode + x`, or `ctrl+v in Normal Mode` for a key that works while you type. Keybinding help shows just `x`, and marks the keys that work in Normal Mode.

- Every command keeps control mode on, including splits, new tabs and closes. Press `Esc` before you type in a new pane.
- You don't have to wait for a new tab, split, workspace or popup. All keys that you press meanwhile, shortcuts too, wait for the new pane and act there in order. They are dropped if the pane doesn't start, if you go elsewhere, or after 10 seconds.
- A key without a command does nothing.
- Prompts, menus and the command palette return to control mode when they close.
- Copy mode, resize mode and the workspace tree have their own keys. Leaving resize mode or the tree returns to typing, and so does leaving copy mode. A popup command also returns to typing. If you enter control mode from copy mode, `Esc` goes back to copy mode.
- A left click or a paste returns to typing. The paste goes to the pane.
- After a command, pressing the prefix again keeps you in control mode. To send the prefix key itself to a pane, press it twice with no other key between.
- When the terminal reports held keys, holding a key repeats commands that move, resize or step. It does not repeat commands that create, close, open or toggle.
- `prefix+x` and `prefix+&` close at once when they are the first key after the prefix. After any other key, Apollo asks first, because the key may be text you meant to type. Set `confirm_close = false` under `[ui]` to turn off all close questions.
- A close key does nothing for one second after the pane or popup in front ended by itself, so it does not close the next one by accident.

If the hostname is not on the tab bar, free space there shows `Control Mode`. When there is no room for the full label, a red bar on the bottom row shows it instead.

## Command palette

Press `prefix+p` to search by command, group, or shortcut. Words can be in any order; case does not matter. Select with `Up` / `Down` or `Ctrl+p` / `Ctrl+n`, then press `Enter` or click the displayed row. `Esc` clears the query first and closes the palette when the query is empty. Actions use the usual prompts and confirmations. Recent commands are kept for each machine, also after you close the window.

Every action has a line here, with its keys beside it. A line that can't run now says why. These have no key:

| Line | What it does |
| --- | --- |
| `Send agent to background` | Closes the focused pane and keeps its agent running |
| `Bring back agent · <name>` / `Stop background agent · <name>` | Shows an [agent from the background](Usage#background-agents) in a tab again, or ends it |
| `Send back to <agent>` | Closes the focused pane; its agent goes back below the one that started it |
| `Rename agent · <name>` | Names an agent that has no pane |
| `Close tab (keep agents)` | Closes the tab; its agents go to the background |
| `Go to newest alert` | Goes to the agent that last asked for you or finished unseen |
| `Move pane to tab · <tab>` / `Move pane to new tab` | Moves the focused pane within its workspace |
| `Move pane to workspace · <workspace>` / `Move pane to new workspace` | Moves the focused pane to a new tab there |
| `Move tab to tab · <tab>` | Puts the focused tab [into another one](Usage#move-tabs-and-panes), at its right |
| `Move pane...` | Chooses a [place beside another pane](Usage#move-tabs-and-panes) |
| `Swap pane with · <pane>` | Trades places with another pane of the tab |
| `Clear pane name` | Shows the pane without the name you gave it |
| `Send right-clicks to pane` / `Use Apollo right-click menu` | Says who gets a right-click in the pane |
| `Collapse worktrees` / `Expand worktrees` | Folds the worktrees below a workspace |
| `Focus workspace` / `All workspaces` | Shows one workspace in this window, or all |

The search also finds a line by other common words, such as `empty terminal` for `clear pane` or `history editor` for `edit scrollback`.

Choose `Connect to remote` to [add another machine](Remote#add-a-machine), or to [go to, reconnect, edit, turn off or remove a saved one](Remote#manage-machines). Typing a machine name or an address such as `you@devbox` finds it too. Choose `Rename machine` to change only the name of another machine. `Add machine`, `Disconnect machine`, `Remove machine` and `Update apollo-core` do [one thing at once](Remote#manage-machines).

With the default tab bindings, Apollo uses `prefix+Left` for the previous tab and `prefix+Right` or `prefix+n` for the next. Explicit remaps, disabled tab bindings, and occupied arrow shortcuts take precedence. Set `command_palette_key` in `[apollo.ui]` to move or disable the palette.

Use `prefix+a` if unoccupied, or select `Rename agent` in the palette, to [rename the focused agent](Usage#agent-names). Set `rename_agent_key` to change the chord; an empty string leaves only the palette entry.

Choose [About Apollo](Usage#about-apollo) to see diagnostics. Use `Up` / `Down`, `PageUp` / `PageDown`, `Home` or `End` to scroll, `c` to copy the full report, and `Esc` to close.

## Copy mode

Press the prefix, then `[` (the default copy-mode binding). Move the cursor onto a web link with the arrows and press `o` to open it. This keeps copy mode active. Holding `o` opens the link only once; move the cursor before opening it again. While typing a search, `o` is just text.

## Over --remote

With `apollo --remote <host>`, `--remote-keybindings local` (the default) keeps the keybindings from your local config, and `--remote-keybindings server` uses those of the remote machine. See [Remote](Remote#keybindings).

## Binding table

The table lists the built-in `[keys]` settings and their defaults. A dash means unbound. Your own bindings and custom commands can differ: open keybinding help (default `prefix+?`) to look them up. The Apollo-specific shortcuts described above are not `[keys]` settings.

`move_pane_left`, `move_pane_down`, `move_pane_up` and `move_pane_right` were called `swap_pane_left` and so on. Apollo still reads the old names. With both, the new one counts.

The legacy `[keys.indexed]` table takes modifiers rather than full shortcuts. For example, `tabs = "ctrl"` binds `ctrl+1` through `ctrl+9` directly instead of the default `prefix+1..9`. For new configs, prefer `switch_tab`, `switch_workspace`, and `focus_agent` in `[keys]`.

<!-- BEGIN GENERATED: keybindings -->
| Group / availability | Action | Effective Apollo default |
| --- | --- | --- |
| Agents | `focus_agent` | — |
| Agents | `next_agent_only` | — |
| Agents | `next_agent` | `prefix+down` |
| Agents | `previous_agent_only` | — |
| Agents | `previous_agent` | `prefix+up` |
| Apollo (adjacent workspace group) | `workspace_earlier` | `prefix+shift+up` |
| Apollo (adjacent workspace group) | `workspace_later` | `prefix+shift+down` |
| Apollo (agent in the card over the tab) | `end_agent` | `prefix+shift+e` |
| Apollo (agent in the card over the tab) | `keep_agent` | `prefix+t` |
| Apollo (agents of this machine) | `start_agent` | `prefix+shift+c` |
| Apollo (connected endpoint) | `global_menu` | `prefix+f10` |
| Apollo (control mode) | `command_palette` | `prefix+p` |
| Apollo (copy mode, visible link) | `copy_link` | `o` |
| Apollo (expanded agent index) | `index_next` | `prefix+alt+down` |
| Apollo (expanded agent index) | `index_previous` | `prefix+alt+up` |
| Apollo (expanded desktop sidebar) | `sidebar_narrower` | `prefix+shift+left` / `prefix+ctrl+left` |
| Apollo (expanded desktop sidebar) | `sidebar_wider` | `prefix+shift+right` / `prefix+ctrl+right` |
| Apollo (expanded sidebar, no custom agent view) | `agent_order` | `prefix+f6` |
| Apollo (focused agent) | `rename_agent` | `prefix+a` |
| Apollo (focused pane) | `pane_menu` | `prefix+f9` |
| Apollo (focused tab) | `join_tab` | `prefix+shift+t` |
| Apollo (focused tab) | `tab_menu` | `prefix+f8` |
| Apollo (focused workspace) | `workspace_menu` | `prefix+f7` |
| Apollo (global menu, release notes) | `whats_new` | `Enter` |
| Apollo (list in the sidebar) | `group_by` | `prefix+m` |
| Apollo (manual sidebar width) | `sidebar_reset` | `prefix+ctrl+home` |
| Apollo (navigator machine header) | `machine_fold` | `Space` |
| Apollo (selected or focused pane) | `inspect_sidebar` | `prefix+i` |
| Apollo (tree selector) | `tree_expand` | `Right` |
| Apollo (tree selector) | `tree_fold` | `Left` |
| Apollo (working agent) | `interrupt_agent` | `prefix+shift+i` |
| Global | `detach` | `prefix+d` |
| Global | `help` | `prefix+?` |
| Global | `open_notification_target` | `prefix+shift+o` |
| Global | `prefix` | `ctrl+q` |
| Global | `reload_config` | `prefix+r` |
| Global | `settings` | `prefix+shift+s` |
| Legacy indexed | `indexed.agents` | — |
| Legacy indexed | `indexed.tabs` | — |
| Legacy indexed | `indexed.workspaces` | — |
| Navigation | `goto` | `prefix+g` |
| Navigation | `navigate_pane_down` | `j` |
| Navigation | `navigate_pane_left` | `h` |
| Navigation | `navigate_pane_right` | `l` |
| Navigation | `navigate_pane_up` | `k` |
| Navigation | `navigate_workspace_down` | `down` |
| Navigation | `navigate_workspace_up` | `up` |
| Navigation | `workspace_picker` | `prefix+w` / `prefix+s` |
| Panes | `clear_pane` | — |
| Panes | `close_pane` | `prefix+x` |
| Panes | `copy_mode` | `prefix+v` / `prefix+[` |
| Panes | `cycle_pane_next` | `prefix+o` |
| Panes | `cycle_pane_previous` | `prefix+shift+tab` |
| Panes | `edit_scrollback` | `prefix+e` |
| Panes | `focus_pane_down` | `prefix+j` |
| Panes | `focus_pane_left` | `prefix+h` |
| Panes | `focus_pane_right` | `prefix+l` |
| Panes | `focus_pane_up` | `prefix+k` |
| Panes | `last_pane` | `prefix+tab` / `prefix+;` |
| Panes | `move_pane_down` | `prefix+alt+j` |
| Panes | `move_pane_left` | `prefix+alt+h` |
| Panes | `move_pane_right` | `prefix+alt+l` |
| Panes | `move_pane_up` | `prefix+alt+k` |
| Panes | `rename_pane` | `prefix+shift+p` |
| Panes | `resize_mode` | `prefix+shift+r` |
| Panes | `resize_pane_down` | `prefix+shift+j` |
| Panes | `resize_pane_left` | `prefix+shift+h` |
| Panes | `resize_pane_right` | `prefix+shift+l` |
| Panes | `resize_pane_up` | `prefix+shift+k` |
| Panes | `split_horizontal` | `prefix+-` |
| Panes | `split_vertical` | `prefix+|` |
| Panes | `zoom` | `prefix+z` |
| Remote | `remote_image_paste` | `ctrl+v` |
| Sidebar | `toggle_sidebar` | `prefix+b` |
| Tabs | `close_tab` | `prefix+&` / `prefix+shift+x` |
| Tabs | `move_tab_next` | — |
| Tabs | `move_tab_previous` | — |
| Tabs | `new_tab` | `prefix+c` |
| Tabs | `next_tab` | `prefix+right` |
| Tabs | `previous_tab` | `prefix+left` |
| Tabs | `rename_tab` | `prefix+n` / `prefix+,` |
| Tabs | `switch_tab` | `prefix+1..9` |
| Workspaces | `close_workspace` | `prefix+shift+d` |
| Workspaces | `new_workspace` | `prefix+shift+n` |
| Workspaces | `new_worktree` | `prefix+shift+g` |
| Workspaces | `next_workspace` | — |
| Workspaces | `open_worktree` | — |
| Workspaces | `previous_workspace` | — |
| Workspaces | `remove_worktree` | — |
| Workspaces | `rename_workspace` | `prefix+$` / `prefix+shift+w` |
| Workspaces | `switch_workspace` | — |
<!-- END GENERATED: keybindings -->
