# Themes

A theme is a JSON file in `themes/` in the config directory (Settings › Appearance › Open themes
folder). Settings lists each file by its `name`; an edit shows in the running app within a second.
A file that does not load keeps the theme in use and says why. Opening the folder the first time
puts `my-theme.json` there, an editable copy of Graphite that extends it.

```json
{
  "name": "My theme",
  "extends": "Graphite",
  "font": "Inter",
  "mono_font": "JetBrains Mono",
  "light": { "accent": "#3574f0" },
  "dark": { "accent": "#5b8ff9", "syntax": { "keyword": "#c792ea" } }
}
```

- `extends` names a bundled theme; omitted tokens come from it. Without `extends`, Graphite.
- `font`, `mono_font`: family names. Inter and JetBrains Mono come with the app; leaving them out
  uses the system's.
- `light`, `dark`: the tokens for each appearance, the system's or the one Settings › Appearance ›
  Mode forces. Colors are `#rrggbb` or `#rrggbbaa`.

| Theme | Light | Dark |
| --- | --- | --- |
| [Graphite](../crates/app/themes/graphite.json) (default) | calm greys, color only for signals and code | the same at night |
| [Fleet](../crates/app/themes/fleet.json) | cool greys, blue accent | the same at night |
| [Dracula](../crates/app/themes/dracula.json) | white with GitHub's colors, purple accent | Dracula |
| [Catppuccin](../crates/app/themes/catppuccin.json) | Latte, mauve accent | Mocha, mauve accent |

Stillness, Indigo, Slate and Classic are gone: a setting or an `extends` that names one gets Graphite.

Dracula uses the MIT-licensed [Dracula palette](https://github.com/dracula/dracula-theme) in the dark and
GitHub's MIT-licensed [Primer colors](https://github.com/primer/primitives) in the light. Catppuccin uses
the MIT-licensed [Catppuccin palette](https://github.com/catppuccin/palette). Words in all of them are a
step darker or lighter than the palette where it is hard to read: a unit test in
`crates/ui/src/theme/tests.rs` holds 4.5:1 for words, on the sheets and on the grounds behind the window.
The bundled files hold every token with its value.

| Tokens | What they color |
| --- | --- |
| `ground`, `panel`, `panel_line`, `code`, `popup`, `input`, `scrim` | The window, panes and their edge, code views, menus, fields, the backdrop of dialogs |
| `card`, `card_hover`, `card_inset` | Cards, a card under the pointer, an inset surface inside a card |
| `fg`, `muted`, `faint`, `line` | Text, secondary text, small words such as a time, separators |
| `accent`, `accent_fg`, `primary`, `primary_hover`, `primary_fg` | Highlights and the main button |
| `lift`, `lift_hover`, `ring` | An ordinary button, under the pointer, and its edge |
| `bubble`, `tag` | Your message in a chat, a tag |
| `hover`, `selected`, `selected_inactive`, `hit` | Rows under the pointer, picked rows and tabs, search hits |
| `selected_ring` | The ring of what has the keyboard |
| `error`, `warning`, `success` | Messages |
| `wait`, `ready`, `fail`, each with `_dot` and `_bg` | Signals: waits for you, ready to accept, failed |
| `run`, `run_dot` | Signal: at work |
| `added`, `added_bg`, `modified`, `deleted`, `deleted_bg`, `conflict`, `untracked` | Change status |
| `line_highlight`, `text_selection` | The editor's cursor line and selection |
| `panel_shadow`, `shadow` | Lists of `{ "x", "y", "blur", "spread", "color", "inset" }`; `[]` for none |
| `ansi` | 16 terminal colors |
| `lanes` | 8 colors for the log graph |
| `syntax` | `keyword`, `string`, `type`, `function`, `number`, `comment`, `constant` |

A file without a newer token keeps its own color in that place: `faint` follows `muted`, `ring` follows
`line`, `lift` and `bubble` follow `card`, `lift_hover` follows `card_hover`, `tag` follows `selected`,
`primary_hover` follows `primary`, `run` follows `modified`.

With a ground behind the window (Settings › Appearance), the greys of every theme are those of
`Theme::over_ground` in `crates/ui/src/theme/ground.rs`; its accent, signals and code keep their colors.

Enabled global folder plugins can add theme files listed in their manifests. Your files win over
bundled themes, then plugin themes in plugin id order.
