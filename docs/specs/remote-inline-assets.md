# Remote Inline Assets (Markdown Local Links & Inline Images)

## Overview

Agents frequently embed local filesystem references directly inside Markdown bodies—both clickable links (`[inline_links.rs#L45-L51](file:///Users/dev/project/src/inline_links.rs#L45-L51)`, `[notes.md](/abs/path/notes.md:10-20)`, `[README.md](README.md)`) and inline images (`![diagram](file:///tmp/arch.png)`). On a remote client (iOS or another paired Mac), local paths on the origin Mac cannot be read directly from disk.

This specification defines a cross-device sidecar mechanism (`inline_assets`) that resolves local Markdown references on the origin Mac, indexes them with deterministic keys, and serves them lazily over the existing `asset.get` / `asset.chunk` transport without altering the original Markdown text or breaking older clients.

## Capability Negotiation & Wire Protocol

- **Capabilities**:
  - Phone/peer `Hello` advertises `inline_assets: true` (omitted when false).
  - Mac `Caps` advertises `inline_assets: true` (omitted when false).
  - `SessionHistoryGet` and `HistoryExchangeGet` accept optional `inline_assets: true` (omitted when false) so historical exchanges also carry inline sidecars only when requested.
- **Sidecar field**:
  - `RequestView.inline_assets: Vec<InlineAssetRef>` (wire key `inline_assets`, omitted when empty).
  - `SessionExchange.inline_assets: Vec<InlineAssetRef>` (wire key `inline_assets`, omitted when empty).
- **`InlineAssetRef` schema**:
  - `ref_keys: Vec<String>` — one or more deterministic 20-character lowercase RFC 4648 base32 keys matching every raw href form that resolves to this target (e.g., `file:///...`, `/abs/path`, or relative `src/foo.rs`).
  - `status: InlineAssetStatus` — `"file" | "directory" | "missing" | "too_large"`.
  - `asset?: AssetRef` — populated only when `status == "file"`. Reuses the existing `AssetRef` model (`id`, `name`, `mime`, `size`, optional `thumb`, `preview_mime`, `preview_size`, etc.) so `asset.get` / `asset.chunk` and attachment annotations work identically to explicit `-f` attachments.
  - `name?: String` — optional display filename/basename when `asset` is absent (for directory/missing/too_large popovers).
- **Limits**:
  - At most `MAX_INLINE_ASSETS = 32` distinct targets per request/exchange (deduplicated by canonical filesystem path).
  - Files exceeding `MAX_ASSET_BYTES` (10 MiB) receive `status: "too_large"` with no `asset`.

## Relative links in Markdown attachments on iOS

[Project links in temporary reports](ios-temporary-markdown-links.md) extend this flow to absolute paths. The Mac sets the optional `projectFileLinks` flag on eligible Markdown assets. Older clients ignore it and an absent flag keeps relative-only behavior. The flag informs the UI. It does not authorize a path.

On a pending message, opening project Markdown from a link in the body or from the file list
uses the same viewer and link resolver. The Mac marks eligible project documents even if
the message has no attachments. Only an explicit attachment can qualify for the temporary
directory exception. History and confirmation views keep the resolver disabled.

Sending, opening, searching or scrolling a Markdown file never fetches the targets of
ordinary text links. The Mac builds no link list on send. The phone draws
file icons from the document itself. The per-connection `attachmentLinks` capability lets
the phone explain when the Mac needs an update.

1. A tap sends `asset.link.get` with `reqId`, the parent `assetId` and one normalized
   `refKey`. A line range stays on the phone. The phone never supplies a path to open.
2. The Mac looks up the pending question, checks the original Markdown digest and finds the
   matching authored link. Only an original Markdown attachment on this pending question
   may also live in the system temporary directory. The Mac checks its ID against the
   original file list, since the asset registry also contains files from message links
   and previous taps. Resolve a relative path from the document's own directory, with
   no fallback. Absolute paths name their targets directly. The final file must always
   be inside the project after resolving symlinks. For example,
   `docs/release-notes/README.md` can link to both `v0.21.0.md` and `../../cliff.toml`.
3. The Mac replies with `asset.link` containing the same `reqId` and one `asset` or a
   failure `reason`. The ordinary previewer and download cache handle the file. A nested
   document requires another tap. Returning to an open parent and selecting the same link
   reuses the successful lookup. Closing the request releases its registered files.

This applies to file links in the current question. It leaves history, browser
links and the existing message-body file map unchanged. The simulator test
`SimulatorLiveTests/testAttachmentLinksOnlyFetchOnTap` measures the reads at each step using
the installed Mac binary and a local broker.

### Document images

The `attachmentImages` capability adds an optional `image: true` to `asset.link.get`.
The phone sends this request only when a local image in an eligible document intersects
the native scroll viewport. The embedded WebView has the height of the entire document.
Its own viewport would include images far below the fold.

The resolver checks the same pending parent, digest and canonical project root as for
links. It matches image references separately from ordinary links, requires a decodable
image, and returns an `AssetRef` with a JPEG thumbnail. This request carries no original
file bytes. Repeated references share a lookup. Tapping the thumbnail uses the returned
asset ID in the existing gallery and its usual preview and original download path.
Older Macs without the capability receive no image queries. The phone never loads
external image URLs. See [the rendering cases](markdown-html-compatibility.md#8-项目图片与主题选图).

## Deterministic `ref_key` Normalization

All three implementations (Rust `src-tauri/src/inline_links.rs`, TypeScript `src/lib/inlineRef.ts`, Swift `AHProtocol/InlineRef.swift`, plus iOS `WebMarkdown/render.js`) MUST compute identical `ref_key` values, verified against `ios/Fixtures/wire-v1/inline_ref_keys.json`:

1. Trim leading/trailing whitespace. Empty string yields `None`.
2. Strip `#...` fragment (parsed separately into `LineRange` if matching `#L<n>`, `#L<n>-L<m>`, `#<n>`, or `#<n>-<m>`).
3. Strip `?...` query string.
4. Strip trailing line/column suffix `:\d+:\d+`, `:\d+-\d+`, or `:\d+` (parsed separately into `LineRange` if no `#` line range was present).
5. Lossy UTF-8 percent-decode `%XX` sequences (invalid UTF-8 runs preserved verbatim).
6. Compute `SHA-256("askhuman.inline.ref\0" || canonical_utf8)` and encode the first 12 bytes (96 bits) as lowercase RFC 4648 base32 without padding (`a-z2-7`, 20 characters).

## Security & Trust Boundary

- Only paths actually referenced in the request's Markdown text (questions, message, confirm context, etc.) are registered into the request's `AttachmentOwner` table; arbitrary paths on the origin Mac are never exposed.
- Relative links are resolved against the request's project/cwd and reject `..` traversal escaping above root when non-existent; `file://` URLs with remote hosts (anything other than empty or `localhost`) are ignored.
- Untrusted `http(s)://` image URLs remain blocked by CSP; only `data:` and `ah-inline://img/<assetId>` (served locally from validated `AssetRef` downloads) are allowed in iOS `WebMarkdown`.

## Client UX

- **iOS**:
  - Matched local file links render with a subtle file-type icon and optional purple annotation-count superscript badge, opening the native previewer (`AssetPreviewSheet`) directly—jumping to `#L` / `:line` highlights in `CodeLinesView`.
  - `CodeLinesView` uses TextKit (`UITextView` + `NSLayoutManager` line-number gutter) with word wrap enabled by default, a wrap toggle button, native multi-line text selection, an **"Add annotation"** action directly in the selection menu (pre-filling quoted code and exact line range), and purple left-bar highlights for annotated lines.
  - Inline local images render as compact inline figures using thumbnail-first lazy upgrade (`ah-inline://img/<assetId>`), tapping into the full zoomable `ImageViewerSheet` with annotation support.
  - Directory, missing, and too-large inline links open a lightweight anchored `.popover` next to the tapped link instead of a modal alert.
- **Desktop (Remote Mac-to-Mac Popup)**:
  - Remote requests resolve inline links via `inlineRefKey` against `request.inline_assets`, reusing the remote asset download & preview/annotation pipeline seamlessly, while local requests continue opening directly from disk.
