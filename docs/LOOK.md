# The look

Approved by the owner on a drawn sample on 2026-12-22; everything new is drawn by it. Where a plan differs in how a thing
looks, this page wins. The choice is recorded in [the decision](decisions/2026-12-22-graphite-and-grounds.md).

## Rules

- One bright control in a place: near white in the dark, black in the light. Everything else is a quiet grey.
- A color only where it means something: waits, runs, good, bad, code.
- A picked row or tab is a fill and nothing more: no outline, no colored bar, no ring.
- Buttons in a header are mostly quiet. Few separators, and soft ones. Space parts groups before a line does.
- Color, an outline and a shadow never come together on one control.
- Text is Inter 13 on a line of 20; a chat is 14 on 23; code is JetBrains Mono 12.5 on 21; small words are 12.
- Icons are Lucide at 15 with a stroke of 1.3; 14 inside a button, 12 for a chevron.

## Shapes

| Thing | Shape |
| --- | --- |
| Button | 28 high, 12 beside the words, 14 px icon and a gap of 6, weight 500, round ends |
| Icon button | a circle of 28 |
| Split button | two halves 1 px apart, corners of 3 where they meet |
| Tab | a button without an edge, 11 beside the words; the picked one has the `sel` fill |
| Row of the menu | 30 high, corners of 8, 8 at the sides, a gap of 9 |
| File, check, process | 28 high, corners of 8 |
| Card, code, my message | corners of 14; my message has 9 and 14 inside |
| Message box | corners of 22, up to 688 wide, words from 16 and 13; the bar under them has 9 around it |
| Send | a circle of 32 with an icon of 17 |
| Tag in a message | 22 high, round ends |
| Popover, menu, sheet | corners of 16, 12 inside a popover |
| Switch | 32 by 19, a knob of 15 |
| Window | corners of 14 where the app draws them |
| Menu on the left | 250 wide, straight on the ground |
| Chat and panel | 8 from the window's edge, outer corners of 12, a line of 1 between them |
| Panel on the right | 348 wide at first; its strip and the chat's head are 48 high |
| Text of a chat | 664 wide, 16 between blocks |

**A mission's mark** is a ring of 16 with a stroke of 1.6: it waits for you: half a ring and a dot, amber; it runs: part
of a ring, blue; it is ready: a full green disc with a tick; it is quiet: a dotted ring.

**Buttons.** The main one is filled with `pri`, its words `onpri`, no edge or shadow. An ordinary one is `lift` with an
inner edge of 1 px `ring`, `lift2` under the pointer, `sel` when pressed. A quiet one has no fill, `t2` words, `hov`
under the pointer. A harmful one is an ordinary one with `bad` words. A switch that is on is `tog` with a `knob`.

## Graphite, the first theme

| Token | Dark | Light | What |
| --- | --- | --- | --- |
| bg | `0a0a0b` | `f3f3f4` | the window and the menu |
| pane | `121214` | `ffffff` | the chat, the panel, a page |
| card, code | `17171a` | `ffffff`, `f7f7f8` | an ask, a block of code |
| bub | `1d1d20` | `f1f1f2` | my message, the message box (white in the light) |
| t1, t2, t3 | `ededef`, `a3a4ab`, `7e8088` | `17171a`, `57585f`, `6c6d75` | words, second words, small words |
| line, ring | white 7%, 8% | black 7%, 9% | separators; the edge of a button |
| lift, lift2 | white 5%, 9% | `ffffff`, `f6f6f7` | an ordinary button; under the pointer |
| hov, sel, at | white 4%, 7%, 8% | black 4%, 6%, 5% | a row under the pointer; picked; a tag |
| pri, pri2, onpri | `ededef`, `ffffff`, `131315` | `1b1b1e`, `34343a`, `ffffff` | the main button |
| good, bad | `5cc489`, `ee7b78` | `1a7f4b`, `c2403c` | |
| wait, run | `e6b455`, `8fa4f5` | `c98a12`, `5468d4` | marks; words in them are a step darker in the light |
| kw, ty, fn | `b7a5f0`, `7cc4d8`, `e3c58b` | `6b4fc4`, `16708a`, `8a5a0a` | code |
| tog, knob, off | `ededef`, `131315`, white 14% | `1b1b1e`, `ffffff`, black 15% | a switch |

Stillness gives its place to Graphite and opens as it. Fleet, Dracula and Catppuccin keep their hues in the same shapes:
their greys take the same steps, their main button is near white or near black, their accent stays in marks and code.

## Grounds

What is behind the window's content. The menu stands straight on it; the chat and the panel are a mist over it.

| Ground | Dark | Light |
| --- | --- | --- |
| None | `0a0a0b` | `f3f3f4` |
| Depth | `0e151d`; (8, −6, 1000, 700, `335d7d`, .92), (104, 108, 900, 620, `247078`, .85) | `e2eaf1`; (8, −6, 1000, 700, `a9cde8`, 1), (104, 108, 900, 620, `ffd6c2`, .9) |
| Aurora | `0a1216`; (26, −14, 980, 580, `1f735f`, .92), (78, −16, 940, 540, `2b6f98`, .9), (2, 110, 700, 420, `1b4a5c`, .8) | `e6f0ee`; (22, −12, 980, 560, `a4e0c9`, 1), (78, −16, 940, 520, `b1daf0`, 1), (2, 108, 700, 420, `cfe9f2`, .9) |
| Sunset | `10141c`; (100, 112, 1050, 640, `c4694a`, .8), (52, 122, 1050, 560, `a04a4c`, .7), (6, −10, 1000, 640, `2c4866`, .9) | `f3eeec`; (100, 112, 1050, 640, `ffb58d`, 1), (52, 122, 1050, 560, `ffc4bd`, .9), (6, −10, 1000, 640, `c3d7ea`, 1) |
| Snow | `0d141d`; (30, −20, 1300, 800, `33506f`, .95), (60, 120, 1300, 520, `4a6178`, .6) | `d3dee8`; (30, −20, 1300, 800, `aec4d8`, 1), (60, 120, 1300, 520, `eef3f8`, 1) |
| Night snow | `000000`, no glows, the flakes of Snow | Snow |
| Your picture | a file of the owner's, cut to fill, under the same mist | the same |

- A base, then glows: center x and y in percent, radii x and y in px on a window of 1440 by 900 (they grow with it), color,
  strength. The first glow is on top. A glow fades by the steps 0: 1, .14: .93, .28: .78, .42: .58, .56: .37, .7: .19,
  .84: .06, 1: 0. GPUI has no radial gradient, so a ground is a picture made once per size, theme and choice, with a
  little noise against bands.
- **Aurora drifts** by −40 to 50 px over 26 and 34 seconds. **Snow** is 150 soft flakes of 3, 5 and 8 px, alpha .6, .75
  and .85, falling through the window in 30, 21 and 14 seconds, swaying 8 to 26 px over 3 to 6 seconds; it is dimmed under
  text (the menu .35, the text of a chat .5, the panel .6) and full at the edges and in the empty lower part.
- Motion stops when the window is not seen or the system asks for less motion ([decision](decisions/2026-12-24-motion-while-seen.md)).
- With a ground other than None the colors change:

| | t1, t2, t3 | line, ring | lift, lift2 | hov, sel, at | bub, code, card | box, popover |
| --- | --- | --- | --- | --- | --- | --- |
| Dark | `f2f3f5`, `c2c6ce`, `a3a8b3` | white 8%, 11% | white 8%, 13% | white 6%, 11%, 12% | white 9%, `0b0c0f` 72%, `1c1f24` 90% | `212429`, `1d2025` |
| Light | `17171a`, `474a52`, `565a64` | `0b1b2b` 8%, 12% | white 85%, 100% | `0b1b2b` 5%, white 72%, black 5% | `0b1b2b` 6%, white 65%, white 92% | `ffffff`, `ffffff` |

- The menu's words: t2 `dde1e7`, t3 `bfc5ce` in the dark, `363a42`, `444954` in the light.
- The mist is `121419` in the dark, white in the light: over the chat .42 (light .5) at its sides rising to
  .66 (.8) from 16% to 84% of its width, over the panel .66 (.8). A tab picked in the panel is `0b1b2b` 7% in the light.
- Words are at least 4.5 to 1 on every ground in both modes; a test holds it.

**Choosing.** A button with a picture in the foot of the menu, left of Settings, opens a popover 296 wide, `Background`:
tiles three in a row, None, Depth, Aurora, Sunset, Snow, Night snow (dark themes only), Your picture; the picked one has a ring of 2 px, 2 px away. Under
a line two switches: `Motion`, dim for a ground that does not move, and `Behind the chat`, whose off makes the chat and
the panel solid. The same choice stands in Settings, Appearance. In the last week of December and the first of January
the popover offers Snow once; nothing turns on by itself.

## The mission's screen

As drawn: the menu, the chat, the panel, one line over them. It settles these points of
[the mission](decisions/2026-12-22-mission-chat.md):

- **The panel starts with Mission, Changes and Files**; `+` adds Terminal, Team, Checks, Processes, Log, Docs and the rest.
- **Mission** is everything about it in one place, from the top: the next step as a card, with a button when there is
  something to press (`!482 lint failed`, `Fix it` with its arrow) and never `Merge`, changed files by repository, Checks, Tasks, Team, Services. Each group is there only
  when it has something. The card stands in place of a foot of the panel.
- **The line over the window**, [one on every system](decisions/2026-12-26-one-line-over-the-window.md): the icon that
  hides the menu, the workspace, the mission's name, its repositories dim, `…`; in the middle the search; at the right
  `New`, `Terminal` as an ordinary button, and an icon that hides the panel.
- **The menu**, under that line: Today, Repositories, Machines, History, More; the missions in one list, two lines each; in the foot the machine,
  the background and Settings as icons.
- **The message box:** `+` for a file, the model with its effort, how it works (`On its own`), Send as a circle.
- An ask: a question in weight 500, one dim line why, the exact command in mono, then `Allow once`, `Always allow`,
  `Not now`.
