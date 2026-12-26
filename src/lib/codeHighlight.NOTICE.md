# Markdown code syntax highlighting notices

The shared Markdown syntax highlighter (`src/lib/codeHighlight.ts`, bundled into the Desktop
distribution and into `ios/AskHuman/Resources/WebMarkdown/codeHighlight.js`) incorporates:

- **@pierre/highlights** (Apache License 2.0): the core WASM lexer and the `github-dark-default`
  theme. See `ios/AskHuman/Resources/WebMarkdown/LICENSE-pierre.txt` (copied into Desktop builds
  as `dist/THIRD-PARTY-NOTICES.txt`).
- **GitHub Default themes** (`github-light-default` and `github-dark-default` base palette, MIT
  License): Copyright (c) 2020 Primer; Zed port Copyright (c) 2025 Pyae Sone Aung (included in
  `dist/THIRD-PARTY-NOTICES.txt` and `ios/AskHuman/Resources/WebMarkdown/NOTICE.md`).
