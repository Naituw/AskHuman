# Session mark icons

The icons a person can pick as the corner glyph of a session mark. They are the ones the desktop windows draw, so an icon
exists once: `src/lib/sessionMarkIcons.ts` holds the shapes, `make-mark-icons.mjs` turns them into the template-image
vector assets in `ios/AskHuman/Resources/Assets.xcassets/MarkIcons`, and `pnpm test` fails while the catalog is stale.

The sources and the license (Apache-2.0, for the Material Symbols the icons are taken from) are in
`src/lib/sessionMarkIcons.NOTICE.md` and `src/lib/LICENSE-material-symbols.txt`.
