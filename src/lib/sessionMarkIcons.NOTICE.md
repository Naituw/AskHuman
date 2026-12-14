# Session mark icons

The icons a person can pick as the corner glyph of a session mark (`src/lib/sessionMarkIcons.ts`).

| Icons | Source |
|---|---|
| circle, square, triangle, diamond | Drawn for AskHuman |
| star, heart, bolt, flag, bookmark, bug, wrench, code, terminal, rocket, flask, book, chat, shield, gear, globe, phone, chart, fire, moon | [Material Symbols](https://github.com/google/material-design-icons) by Google: the Rounded style, Fill on, weight 600 (`@material-symbols/svg-600`), under the Apache License 2.0 |

The Material outlines are used as published. The only change is the `viewBox` of each icon, tightened
to the bounds of the shape so that every icon fills its chip alike. The icons are inlined as SVG paths, so
no font is shipped.

AskHuman's icon names map to Material Symbols names as follows: `heart` is `favorite`, `bug` is `bug_report`,
`wrench` is `build`, `code` is `code_blocks`, `rocket` is `rocket_launch`, `flask` is `science`, `chat` is
`chat_bubble`, `gear` is `settings`, `globe` is `public`, `phone` is `mobile`, `chart` is `bar_chart`, `fire` is
`local_fire_department` and `moon` is `dark_mode`; the others keep their names.

The license text is in `LICENSE-material-symbols.txt` next to this file.
