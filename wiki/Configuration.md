# Configuration

[简体中文](Configuration-zh-CN)

## File

apollo reads the `[apollo.ui]` table in `~/.config/apollo/config.toml`, or `%APPDATA%\apollo\config.toml` on Windows. Every key is optional. `apollo --default-config` lists the settings outside this table. Apollo defaults to a right-hand desktop sidebar; set `sidebar_side = "left"` for the left edge. For example:

```toml
[apollo.ui]
link_detect = "urls_and_paths"
host_hyperlinks = "always"
tab_label = " {icon} {name}{zoom} "
tab_bar_left = [{ type = "session", pad = 1 }]
tab_bar_right = [{ type = "datetime", format = "%H:%M", pad = 1 }]

[apollo.ui.tab_style.active]
fg = "#141617"
bg = "#83a598"
bold = true
```

- Unknown keys under `[apollo]` are ignored, each with an `unknown config key` warning.
- A value of the wrong type or shape rejects the whole `[apollo]` table, with an `invalid apollo config` warning: at startup apollo uses its defaults, on a live reload it keeps its current settings. Stock settings are kept.
- A bad colour falls back to the default colour, with a warning naming its `apollo.ui.*` key. Colours take the forms the theme accepts, such as `#83a598`, `#fff` or `rgb(131, 165, 152)`.
- A pill's `pad` is clamped to 0–16, with a warning.

`tab_style` holds four tables, `active` `inactive` `activity` `bell`, and the pill types are `session` `datetime` `text` `zoom`.

The expanded Apollo sidebar defaults to 40 columns (resize bounds: 18–64). Set `sidebar_width`, `sidebar_min_width`, and `sidebar_max_width` under `[ui]` to override these. A saved manual width still takes precedence; `prefix+Ctrl+Home` resets it to your configured width.

Fresh installs use the portable dot-configs setup: Ctrl+Q prefix, Gruvbox colors, bottom tabs, no outer pane borders or gaps, and a collapsed hidden sidebar. Existing settings override these defaults, including partial configs. `apollo --default-config` prints the shipped setup without changing your file. The palette is `prefix+p`, agent rename is `prefix+a`, agents use `prefix+Up/Down`, and tabs use `prefix+Left/Right`.

An absent or empty `[theme]` uses `name = "gruvbox"`, `auto_switch = false`, and the custom palette in the reference config. Without an explicit `name`, and with auto-switch off, a partial `[theme.custom]` overrides only its listed tokens; omitted tokens keep the shipped custom colors. An empty custom table keeps all of them. Set a color to `"reset"` to use the host terminal's default color.

Setting `name` explicitly, including `"gruvbox"`, uses that built-in theme's own colors unless you also supply `[theme.custom]`. Setting `auto_switch = true` also leaves out the shipped custom palette, even without an explicit name, so its dark colors do not cover the light theme. In either case, only your listed custom tokens override the selected base theme. Apollo's tab and pill colors are separate `[apollo.ui]` settings.

## Keys

| Key | Values | Default |
| --- | --- | --- |
| `sidebar_side` | Desktop sidebar edge: `"right"` or `"left"`. You can also choose it in the `sidebar` section of Settings (`prefix+shift+s`). Invalid values warn and fall back to the right. | `"right"` |
| `host_hyperlinks` | `"without_mouse_capture"` sends links to your terminal only while mouse capture is off; `"always"` sends them with it on too | `"always"` |
| `rename_agent_key` | Prefix shortcut for Rename agent. An empty string disables only the shortcut; an invalid chord warns and uses the default. Occupied bindings and the palette opener take precedence. | `"prefix+a"` |
| `command_palette_key` | A prefix shortcut for the command palette. An empty string disables it; an invalid shortcut warns and falls back to the default. | `"prefix+p"` |
| `link_detect` | `"off"`, `"urls"`, or `"urls_and_paths"` for URLs and file paths that exist on the machine of the pane | `"urls_and_paths"` |
| `host_cwd` | `"off"`, or `"osc7"` to report the focused local pane's folder (macOS and Linux) | `"osc7"` |
| `tab_label` | template with `{number}`, `{icon}`, `{name}`, `{zoom}` and `{status}` | `" {icon} {name}{zoom} "` |
| `tab_zoom_text` | what `{zoom}` expands to on a zoomed tab | `" ZOOM"` |
| `tab_caps` | two strings: the left and right caps drawn around each tab; the sidebar's workspace pills use them too | `["", ""]` |
| `tab_separator` | text between tabs. The first tab keeps the same distance from the left pills, as blank space. Use `" "` for a one-cell gap | `""` |
| `tab_bar_new_tab_button` | show the `+` new-tab button | `false` |
| `tab_icons` | maps CLI kind to icon; overrides the notebook mark for that CLI (empty hides it). `default` covers tabs with no known agent | `claude = ""`, `copilot = ""`, `default = ""` |
| `sidebar_group_by` | how the sidebar arranges what runs: `"machine"` or `"workspace"`. A choice made in a window is kept there and comes before this one; see [Usage](Usage#group-by-machine-or-workspace) | `"machine"` |
| `sidebar_icons` | table of sidebar glyph overrides: `folder_open`, `folder_closed`, `terminal`, `local` and `remote`. The last two mark this machine and the other machines. An omitted key keeps its built-in glyph. Use `"[-]"` and `"[+]"` for plain text folders. An empty string hides that icon; an empty folder icon also removes its mouse fold target, and keyboard folding still works | built-in Nerd Font folders, laptop and server, and `>_` |
| `tab_style` | tables `active`, `inactive`, `activity` and `bell`; see Tab styles | colors listed below |
| `tab_bar_left` | pills drawn left of the tabs; see Pills | one styled `session` pill |
| `tab_bar_right` | pills drawn right of the tabs; replaces `[ui].tab_bar_right` | one styled `datetime` pill |

See [Usage](Usage#tabs) for the label tokens and [Usage](Usage#links) for links. The default caps and icons need a font with those glyphs. Set `tab_caps = ["", ""]` to remove the caps from the tabs and the sidebar. A supplied `tab_icons` table changes only the keys it lists; omitted keys keep the built-in icons. Set an icon to an empty string to hide it.

## Tab styles

Each of `[apollo.ui.tab_style.active]`, `inactive`, `activity` and `bell` accepts `fg` (text color), `bg` (background color), and `bold` (`true` or `false`). Omitted tables and fields use these defaults:

| Table | `fg` | `bg` | `bold` |
| --- | --- | --- | --- |
| `active` | `"#141617"` | `"#83a598"` | `true` |
| `inactive` | `"#d5c4a1"` | `"#504945"` | unset |
| `activity` | `"#ffa598"` | `"#504945"` | `true` |
| `bell` | `"#141617"` | `"#fb4934"` | `true` |

The focused tab takes `active`. Other tabs take `inactive`, then `bell` while their agent is blocked or `activity` while it works. A partial style table changes only its listed fields. For example, setting only `active.fg` keeps the default blue background and bold text. Use `bold = false` to turn bold off, or `fg = "reset"` / `bg = "reset"` for the host terminal's default colors. The `{status}` mark uses `bell` `bg` when blocked and `activity` `fg` when working.

## Pills

`tab_bar_left` and `tab_bar_right` are lists of pills. A supplied list replaces that side's defaults; `[]` removes its pills. With neither right-side list set, Apollo shows the default client pills below. An explicit `[ui].tab_bar_right` instead shows its own segments, including an empty list, if `[apollo.ui].tab_bar_right` is omitted. When both are explicit, the Apollo list wins; `[]` hides the right-side content rather than restoring those of `[ui].tab_bar_right`. These rules apply at startup and on reload.

| Side | Type | Text or format | `fg` | `bg` | `bold` | `pad` |
| --- | --- | --- | --- | --- | --- | --- |
| left | `session` | hostname | `"#141617"` | `"#fabd2f"` | `true` | `1` |
| right | `datetime` | `format = "%H:%M"` | `"#d5c4a1"` | `"#141617"` | unset | `1` |

Each pill you define accepts these keys. Field defaults below apply to new pills, not to the shipped list above:

| Key | Values | Default |
| --- | --- | --- |
| `type` | `"session"`, `"prefix"`, `"datetime"`, `"text"` or `"zoom"` | required |
| `text` | the text of a `text` pill; replaces `ZOOM` on a zoom pill; cut at 64 cells | — |
| `format` | strftime-style time format of a `datetime` pill; an invalid format falls back to the default | `"%H:%M"` |
| `fg` | text colour | — |
| `bg` | background colour | — |
| `bold` | `true` or `false` | — |
| `pad` | spaces on each side of the text, from 0 to 16 | `0` |

What each type shows:

- `session`: the short hostname of the machine on screen, not the session name, up to 19 cells. In [control mode](Keybindings#control-mode) it reads `Control Mode`; the pill grows or shrinks to fit its text, and the tabs move with it. A saved machine that is not connected, or whose hostname is unknown, shows its name in the sidebar; an unknown host with `--remote` shows `Remote`;
- `prefix`: the old mode label. Existing configs still load, but it draws nothing;
- `datetime`: the current time in `format`;
- `text`: its `text`;
- `zoom`: `ZOOM` while the focused tab is zoomed.

Unset colours keep the stock look.

## Log

`log` at the top of `config.toml` chooses how much Apollo writes to its [log](Usage#logs): `"error"`, `"info"` (the default) or `"debug"`.

```toml
log = "debug"
```

Open windows take a new value when they read the settings again, with `prefix+r` or `apollo server reload-config`. Any other word is a warning, and counts as `"info"`. `APOLLO_LOG=debug apollo` sets the level for one start, whatever the setting says.

## After a restart

When the computer restarts, or apollo-core ends, apollo-core brings every pane back in its folder as soon as it runs again. No window has to be open for that. A plain pane gets a new shell: `[terminal] default_shell` and `shell_mode` apply, as they were when the pane was made. If the folder of a pane is gone, the pane says so and waits. It starts by itself when the folder is there again. apollo-core looks at the folder of a pane about once a second, so after a crash the last `cd` can be missing.

- `[session] resume_agents_on_restore` (default `true`): an agent whose conversation is known goes on with it. When two panes had the same conversation, only the newer one does; the other gets a shell. Set it to `false` to get a shell everywhere. While a window is open, a change counts a few seconds after you save the file, and after at most about 30 seconds for agents on another machine. Otherwise it counts when the next window opens. `apollo server reload-config` applies it sooner. For agents on another machine, the file there counts. apollo-core knows only what it was told, so agents can still come back if you change it while no window is open. A core that runs as root, or elevated on Windows, keeps no such commands: there every pane gets a shell.
- Claude Code and Codex come back with the options that they were started with, such as the permission mode, the sandbox and the model, but without their first message. If one of these options is not known to Apollo, the pane gets a shell, so that no agent comes back with more rights. Other agents come back only when they were started without options, or when they report their own command. If not, the pane gets a shell.

To see the old text above the new shell, set `restore_screen = true` in the config of apollo-core, `~/.config/apollo-core/config.toml`. The default is `false`, and an agent that goes on with its conversation never shows it. `[experimental] pane_history` did this before. It has no effect any more; Apollo tells you to remove it.

## Reference config

[crates/apollo-app/tests/fixtures/dot_configs_apollo.toml](https://github.com/apollo-dev-tools/apollo-tui/blob/master/crates/apollo-app/tests/fixtures/dot_configs_apollo.toml) records the portable dot-configs settings used for Apollo's shipped defaults and as the base for README screenshots. It includes the custom palette, keybindings, and `[apollo.ui]` tables. Tests compare it with startup and reload defaults. The capture script sets `sidebar_width = 40` for the gallery; the built-in default is 40 columns. Captures use a safe icon-only copy of current appearance settings and Rec Mono St.Helens. The script does not read live configuration. It also uses a fixed `apollo` label instead of the host name and disables managed SSH config inside the disposable demo.
