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
  "light": { "primary": "#3574f0" },
  "dark": { "primary": "#5b8ff9", "syntax": { "keyword": "#c792ea" } }
}
```

- `extends` names a bundled theme; omitted tokens come from it. Without `extends`, Graphite.
- `font`, `mono_font`: family names. Inter and JetBrains Mono come with the app; leaving them out
  uses the system's.
- `light`, `dark`: the tokens for each appearance, the system's or the one Settings › Appearance ›
  Mode forces. Colors are `#rrggbb` or `#rrggbbaa`.

| Theme | Light | Dark |
| --- | --- | --- |
| [Graphite](../crates/kit/themes/graphite.json) (default) | calm greys, color only for signals and code | the same at night |
| [Fleet](../crates/kit/themes/fleet.json) | cool greys, blue for what is at work | the same at night |
| [Dracula](../crates/kit/themes/dracula.json) | white with GitHub's colors, purple for what is at work | Dracula |
| [Catppuccin](../crates/kit/themes/catppuccin.json) | Latte, mauve for what is at work | the same in Mocha |

Stillness, Indigo, Slate and Classic are gone: a setting or an `extends` that names one gets Graphite.

Dracula uses the MIT-licensed [Dracula palette](https://github.com/dracula/dracula-theme) in the dark and
GitHub's MIT-licensed [Primer colors](https://github.com/primer/primitives) in the light. Catppuccin uses
the MIT-licensed [Catppuccin palette](https://github.com/catppuccin/palette). Words in all of them are a
step darker or lighter than the palette where it is hard to read: a unit test in
`crates/kit/src/theme/tests.rs` holds 4.5:1 for words, on the sheets and on the grounds behind the window.
The bundled files hold every token with its value.

| Tokens | What they color |
| --- | --- |
| `ground`, `panel`, `code`, `popup` | The window, panes, code in a chat or a document, menus and fields |
| `card` | Cards in the dark; in the light a card is of `popup` with an edge |
| `fg`, `muted`, `faint`, `line` | Text, secondary text, small words such as a time, separators |
| `primary`, `primary_hover`, `primary_fg` | The main button and a switch that is on |
| `lift`, `lift_hover`, `ring` | An ordinary button, under the pointer, and its edge |
| `bubble`, `tag` | Your message in a chat, a tag |
| `hover`, `selected` | Rows under the pointer, picked rows and tabs |
| `error`, `success` | Failed or deleted, done or added |
| `wait`, `wait_dot` | Signal: waits for you, in words and in marks |
| `run`, `run_dot` | Signal: at work, in words and in marks |
| `ansi` | 16 terminal colors |
| `lanes` | 8 colors for the log graph |
| `data` | 6 colors that tell the lines of a chart apart, an agent each |
| `syntax` | `keyword`, `string`, `type`, `function`, `number` |

Other tokens, those of older files among them, are ignored.

A file without a newer token keeps its own color in that place: `faint` follows `muted`, `ring` follows
`line`, `lift` and `bubble` follow `card`, `lift_hover` follows `card_hover`, `tag` follows `selected`,
`primary_hover` follows `primary`, `run` follows `modified`, and `primary` follows `accent` of files from before 0.11.

With a ground behind the window (Settings › Appearance), the greys of every theme are those of
`Colors::over_ground` in `crates/kit/src/theme.rs`; its main button, signals and code keep their colors.

Enabled global folder plugins can add theme files listed in their manifests. Your files win over
bundled themes, then plugin themes in plugin id order.
