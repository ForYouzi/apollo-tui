# Configuration

[简体中文](Configuration-zh-CN)

## File

apollo reads the `[apollo.ui]` table in herdr's `config.toml`. Every key is optional. Apollo defaults to a right-hand desktop sidebar; set `sidebar_side = "left"` for the stock placement. For example:

```toml
[apollo.ui]
link_detect = "urls_and_paths"
host_hyperlinks = "always"
tab_label = " {icon} {name}{zoom} "
tab_bar_left = [{ type = "session", pad = 1 }]
tab_bar_right = [{ type = "prefix" }, { type = "datetime", format = "%H:%M", pad = 1 }]

[apollo.ui.tab_style.active]
fg = "#141617"
bg = "#83a598"
bold = true
```

- Unknown keys under `[apollo]` are ignored, each with an `unknown config key` warning.
- A value of the wrong type or shape rejects the whole `[apollo]` table, with an `invalid apollo config` warning: at startup apollo uses its defaults, on a live reload it keeps its current settings. Stock settings are kept.
- A bad colour falls back to the stock colour, with a warning naming its `apollo.ui.*` key. Colours take the forms herdr's theme accepts, such as `#83a598`, `#fff` or `rgb(131, 165, 152)`.
- A pill's `pad` is clamped to 0–16, with a warning.

`tab_style` holds four tables, `active` `inactive` `activity` `bell`, and the pill types are `session` `prefix` `datetime` `text` `zoom`.

The expanded Apollo sidebar defaults to 40 columns (resize bounds: 18–48). Set `sidebar_width`, `sidebar_min_width`, and `sidebar_max_width` under `[ui]` to override these. A saved manual width still takes precedence; `prefix+Ctrl+Home` resets it to your configured width. Stock herdr keeps its 26-column default.

## Keys

| Key | Values | Default |
| --- | --- | --- |
| `sidebar_side` | Desktop sidebar edge: `"right"` or `"left"`. Invalid values warn and fall back to the right; stock herdr stays on the left. | `"right"` |
| `host_hyperlinks` | `"without_mouse_capture"` sends links to your terminal only while mouse capture is off; `"always"` sends them with it on too | `"without_mouse_capture"` |
| `rename_agent_key` | Prefix shortcut for Rename agent. An empty string disables only the shortcut; an invalid chord warns and uses the default. Occupied bindings and the palette opener take precedence. | `"prefix+a"` |
| `command_palette_key` | A prefix shortcut for the command palette. An empty string disables it; an invalid shortcut warns and falls back to the default. | `"prefix+p"` |
| `link_detect` | `"off"`, `"urls"`, or `"urls_and_paths"` for URLs and file paths that exist on this machine | `"off"` |
| `host_cwd` | `"off"`, or `"osc7"` to report the focused local pane's folder (macOS and Linux) | `"off"` |
| `tab_label` | template with `{number}`, `{icon}`, `{name}`, `{zoom}` and `{status}`; unset keeps the stock label | — |
| `tab_zoom_text` | what `{zoom}` expands to on a zoomed tab | `" ZOOM"` |
| `tab_caps` | two strings: the left and right caps drawn around each tab | — |
| `tab_separator` | text between tabs | `" "` |
| `tab_bar_new_tab_button` | show the `+` new-tab button | `true` |
| `tab_icons` | maps CLI kind to icon; overrides the notebook mark for that CLI (empty hides it). `default` covers tabs with no known agent | — |
| `tab_style` | tables `active`, `inactive`, `activity` and `bell`; see Tab styles | — |
| `tab_bar_left` | pills drawn left of the tabs; see Pills | — |
| `tab_bar_right` | pills drawn right of the tabs; when set, they replace the server's right-hand segments | — |

See [Usage](Usage#tabs) for the label tokens and [Usage](Usage#links) for links.

## Tab styles

Each of `[apollo.ui.tab_style.active]`, `inactive`, `activity` and `bell` takes these keys:

| Key | Values | Default |
| --- | --- | --- |
| `fg` | text colour | — |
| `bg` | background colour | — |
| `bold` | `true` or `false` | — |

The focused tab takes `active`. Other tabs take `inactive`, then `bell` while their agent is blocked or `activity` while it works. Unset keys fall through to the layer below. Tabs with a custom label template or caps use the theme’s teal for inactive text unless its color is set explicitly; unconfigured tabs keep the stock style. The `{status}` mark uses `bell` `bg` when blocked and `activity` `fg` when working, red and yellow when unset.

## Pills

`tab_bar_left` and `tab_bar_right` are lists of pills. Each pill takes these keys:

| Key | Values | Default |
| --- | --- | --- |
| `type` | `"session"`, `"prefix"`, `"datetime"`, `"text"` or `"zoom"` | required |
| `text` | the text of a `text` pill; replaces `PREFIX` or `ZOOM` on a prefix or zoom pill; cut at 64 cells | — |
| `format` | strftime-style time format of a `datetime` pill; an invalid format falls back to the default | `"%H:%M"` |
| `fg` | text colour | — |
| `bg` | background colour | — |
| `bold` | `true` or `false` | — |
| `pad` | spaces on each side of the text, from 0 to 16 | `0` |

What each type shows:

- `session`: the session's name, at most 19 cells; a longer name ends in `…`;
- `prefix`: `PREFIX` while the prefix key waits for the next key;
- `datetime`: the current time in `format`;
- `text`: its `text`;
- `zoom`: `ZOOM` while the focused tab is zoomed.

Unset colours keep the stock look.

## Reference config

[tests/fixtures/dot_configs_herdr.toml](https://github.com/ForYouzi/apollo-tui/blob/master/tests/fixtures/dot_configs_herdr.toml) is the full config the README screenshots use. It sets every `[apollo.ui]` table.
