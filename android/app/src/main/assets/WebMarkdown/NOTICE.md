# Third-party code in this folder

`markdown-it.min.js` and `mermaid.min.js` are the unmodified distribution files of the npm packages
named in `VERSIONS.txt`, the same ones the Mac app uses. They are copied here by
`ios/Tools/web-markdown/sync.sh`.

- **markdown-it** (MIT): see `LICENSE-markdown-it.txt`. https://github.com/markdown-it/markdown-it
- **Mermaid** (MIT): see `LICENSE-mermaid.txt`. https://github.com/mermaid-js/mermaid
  The minified file also contains the code of Mermaid's own dependencies (the `dependencies` of the
  package at the version in `VERSIONS.txt`); each of them keeps its own license.
- **@pierre/highlights** (Apache-2.0): core WASM lexer and `github-dark-default` /
  `github-light-default` themes are bundled into `codeHighlight.js` from `src/lib/codeHighlight.ts`
  by `ios/Tools/web-markdown/build-code-highlight.mjs` (see `LICENSE-pierre.txt`). The GitHub
  Default theme palettes derive from MIT-licensed upstream themes: Copyright (c) 2020 Primer;
  Zed port Copyright (c) 2025 Pyae Sone Aung (MIT terms as in `LICENSE-markdown-it.txt`).

`annotations.js` is AskHuman's own annotation engine, built from `src/lib/annotations.ts` (the file the Mac popup
imports) by `ios/Tools/web-markdown/build-annotations.sh`; its first line names the source it was built from.

`index.html`, `style.css`, `render.js` and `notes.js` are part of AskHuman.

`link-icons.css` is shared with the desktop Markdown renderer. It contains a subset of
[«Pierre» Trees](https://trees.software/) 1.0.0-beta.6 file icons, adapted for inline use
(Apache-2.0, see LICENSE-pierre.txt), and the 7 Agent brand badges generated from
`ios/Tools/agent-logos/*.svg` (LobeHub Icons MIT / Pi official mark, see `ios/Tools/agent-logos/NOTICE.md`).
The light and dark palette is based on [T3 Code](https://github.com/pingdotgg/t3code) 0.1.11 (MIT, see LICENSE-t3.txt).
