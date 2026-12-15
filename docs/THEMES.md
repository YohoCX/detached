# Themes

A theme is a JSON file in `themes/` in the config directory (Settings › Appearance › Open themes
folder). Settings lists each file by its `name`; an edit shows in the running app within a second.
A file that does not load keeps the theme in use and says why. Opening the folder the first time
puts `my-theme.json` there, an editable copy of Stillness that extends it.

```json
{
  "name": "My theme",
  "extends": "Stillness",
  "font": "Inter",
  "mono_font": "JetBrains Mono",
  "light": { "accent": "#3574f0" },
  "dark": { "accent": "#5b8ff9", "syntax": { "keyword": "#c792ea" } }
}
```

- `extends` names a bundled theme; omitted tokens come from it. Without `extends`, Fleet.
- `font`, `mono_font`: family names. Inter and JetBrains Mono come with the app; leaving them out
  uses the system's.
- `light`, `dark`: the tokens for each appearance, the system's or the one Settings › Appearance ›
  Mode forces. Colors are `#rrggbb` or `#rrggbbaa`.

| Theme | Light | Dark |
| --- | --- | --- |
| [Stillness](../crates/app/themes/stillness.json) (default) | monochrome, color only for signals | the same at night |
| [Indigo](../crates/app/themes/indigo.json) | white cards, indigo accent | near-black with an indigo tint |
| [Slate](../crates/app/themes/slate.json) | cool blue-grays, azure accent | the same at night |
| [Fleet](../crates/app/themes/fleet.json) | neutral grays, blue accent | the same at night |
| [Classic](../crates/app/themes/classic.json) | translucent glass panes, indigo accent | the same at night |
| [Catppuccin](../crates/app/themes/catppuccin.json) | Latte, mauve accent | Mocha, mauve accent |

Catppuccin uses the MIT-licensed [Catppuccin palette](https://github.com/catppuccin/palette) with
darker Latte status colors. A unit test in `crates/ui/src/theme.rs` checks at least 4.5:1 contrast for text
and status colors in every bundled theme. The bundled files hold every token with its value.

| Tokens | What they color |
| --- | --- |
| `ground`, `panel`, `panel_line`, `code`, `popup`, `input`, `scrim` | The window, panes and their edge (as derived below), code views, menus, fields, the backdrop of dialogs |
| `card`, `card_hover`, `card_inset` | Cards, a card under the pointer, an inset surface inside a card |
| `fg`, `muted`, `line` | Text, secondary text, separators |
| `accent`, `accent_fg`, `primary`, `primary_fg` | Highlights and the main button |
| `hover`, `selected`, `selected_ring`, `selected_inactive`, `hit` | Rows under the pointer, selection, search hits |
| `error`, `warning`, `success` | Messages |
| `wait`, `ready`, `fail`, each with `_dot` and `_bg` | Signals: waits for you, ready to accept, failed |
| `added`, `added_bg`, `modified`, `deleted`, `deleted_bg`, `conflict`, `untracked` | Change status |
| `line_highlight`, `text_selection` | The editor's cursor line and selection |
| `panel_shadow`, `shadow` | Lists of `{ "x", "y", "blur", "spread", "color", "inset" }`; `[]` for none |
| `ansi` | 16 terminal colors |
| `lanes` | 8 colors for the log graph |
| `syntax` | `keyword`, `string`, `type`, `function`, `number`, `comment`, `constant` |

The window, panes, their edges, tab strips and menus are derived from `ground`, `panel`,
`panel_line`, `popup`, `fg`, `selected` and `accent` after a file's tokens apply, so a theme gets
them without naming them and cannot set them: `Theme::derive` in `crates/ui/src/theme.rs`.

Enabled global folder plugins can add theme files listed in their manifests. Your files win over
bundled themes, then plugin themes in plugin id order.
