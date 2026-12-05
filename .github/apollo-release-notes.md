## What's in apollo 0.1.2

This patch release keeps the client and companion on the herdr 0.9.5 protocol. In `apollo-server`, programs can now report working, idle or blocked status through OSC 7501; these reports do not by themselves restore saved agent names. The companion also recognizes current Copilot CLI working and permission prompts. Stock herdr installations and SSH endpoints are unchanged.

This release separates PowerShell startup from the exit deadline in the Windows bridge test; the bridge itself is unchanged. The rename acceptance test now recognizes the displayed agent name under the C locale as well as UTF-8. The keyboard and sidebar features below shipped in [v0.1.1](https://github.com/ForYouzi/apollo-tui/releases/tag/apollo-v0.1.1).

Use the keyboard to open menus, rearrange workspaces, adjust the sidebar, and open web links. These are client-side shortcuts; they work with stock herdr 0.9.5. The default prefix is `Ctrl+B`. Where a shortcut starts with the prefix, press and release the prefix, then press the listed key. Your configured bindings take precedence over the new prefix shortcuts.

### Workspace and agent navigation

- **Choose the sidebar edge.** The desktop sidebar starts on the right. Set `sidebar_side = "left"` in `[apollo.ui]` to move it back; stock herdr is unchanged.
- **Read the workspace tree.** Agents appear beneath their workspace and machine. Rows show the agent’s name, title, state and how long this client has observed it; folded branches report counts and the most urgent state. Workspace rows show branch and ahead/behind counts when available.
- **Navigate before changing focus.** `prefix+w` previews tree rows with the arrows. `Enter` acts on the displayed selection; `Esc` cancels. Selecting a workspace or renaming an agent need not redirect pane input.
- **Search commands.** `prefix+p` opens the command palette. Search by name, group or binding, then run the highlighted command with its usual prompts. Recent commands belong to the endpoint and server boot.
- **Name a local agent.** On a verified Local connection on macOS or Linux, `prefix+a` renames the focused agent; `r` renames the selected agent in the tree. Other attached clients see the name. The optional companion can recover an unmanaged alias only when a live agent of the same kind reports in the same restored pane, with a matching native session reference if one was saved. This does not resume a conversation. Stock herdr can lose that alias on a cold restart.
- **Look up the keys you actually use.** `prefix+?` shows effective bindings, including pane swaps. The English and Chinese wiki tables share one generated reference for built-in defaults.

### Keyboard controls

| Action | How to use it |
| --- | --- |
| Open a menu | After the prefix, press `F10` for the global menu, `F7` for the focused workspace, `F8` for the tab, or `F9` for the pane. Choose with the arrows and `Enter`. |
| Reorder workspaces | After the prefix, press `Shift+Up` or `Shift+Down`. A parent and its linked worktrees move together, without changing focus. |
| Adjust the sidebar | With the desktop sidebar expanded, press the prefix, then `Ctrl+Left` or `Ctrl+Right` to change the width by one column, or `Ctrl+Home` to reset it. Prefix then `F6` switches between grouped and priority agent order unless the server supplies a custom agent view. |
| Fold a machine | With the desktop sidebar expanded, open the navigator (default `prefix+g`), select the machine header and press `Space` to hide or show its workspaces. Input stays in the original pane. |
| Open a web link | Enter copy mode (default `prefix+[`), move the cursor onto the link and press `o`. Copy mode stays active. |

The [English wiki](https://github.com/ForYouzi/apollo-tui/wiki/Home) and [简体中文 wiki](https://github.com/ForYouzi/apollo-tui/wiki/Home-zh-CN) cover installation, configuration, shortcuts and remote use.

## Install or update

Use the zip for your machine: `apollo-0.1.2-macos-aarch64.zip`, `apollo-0.1.2-macos-x86_64.zip`, `apollo-0.1.2-linux-aarch64.zip`, or `apollo-0.1.2-linux-x86_64.zip`. Download `SHA256SUMS` alongside the zip and run `shasum -a 256 -c SHA256SUMS --ignore-missing`; confirm that your chosen zip reports `OK` before extracting it. Extract into a new empty directory, not over a running executable. Each zip contains both `apollo` and `apollo-server`. Keep them side by side and run `apollo --version` and `apollo-server --version`: both should report 0.1.2, base herdr 0.9.5 and the same release commit.

A client-only install still works: install just `apollo` in a separate directory and keep stock herdr 0.9.5 on `PATH` for local autostart. Existing compatible listeners remain in place. Only a missing sibling falls back to stock; `--remote` never deploys the companion. Neither binary self-updates. To switch an existing session, follow the [backup and rollback instructions](https://github.com/ForYouzi/apollo-tui/wiki/Install#switch-or-roll-back) first: stopping the named server ends live pane processes, and a stock save may discard optional v3 alias evidence.
