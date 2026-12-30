# AskHuman Wry patch

Source: crates.io `wry` 0.55.1, Apache-2.0 OR MIT. The release archive has SHA-256
`186f9871daa55fd9c016578b810d149de58367113db7fb72b462d2323ce19514`.
The source, manifest, examples and licenses are from that archive. The manifest has one addition, the lint table
described below.

The code changes are in:
- `src/wkwebview/mod.rs`: Only call the macOS application activation APIs on WebView construction when `attributes.focused` is true. Tauri passes this value through from the WebView window builder. A call to activate on an unfocused window can bring a different window of the same process to the front and take typing away from the user's editor. In particular this affects the first creation of both the inbox reminder and its transparent animation window. The Tao launch setting covers a different point in the application lifecycle.
- `src/wkwebview/class/wry_web_view.rs`: Add an opt-in `mouseDownCanMoveWindow` override (default `NO`, toggled via `ahSetTitlebarDragEnabled:`) so macOS Overlay windows can populate AppKit's server-side WindowServer titlebar drag region (`CGSRegion`) instead of relying solely on client-initiated `performWindowDragWithEvent:` RPCs.
- `src/wkwebview/class/wry_web_view_parent.rs`: Keep an accessory-expanded `NSTitlebarContainerView` intact during `inset_traffic_lights` and position the three standard window buttons directly inside `NSTitlebarView` at the exact vertical offset they occupy without the accessory.
- `src/wkwebview/drag_drop.rs`, `src/wkwebview/mod.rs`, `Cargo.toml`: Extend macOS drag-and-drop beyond legacy `NSFilenamesPboardType`. Register `NSPasteboardTypeFileURL`, `public.png`, `public.tiff`, `public.jpeg`, `com.compuserve.gif`, and `org.webmproject.webp` alongside `WKWebView`'s built-in dragged types; resolve `public.file-url` (including `file:///.file/id=...` reference URLs) on both hover and drop without side effects; and on drop only, when no disk file paths exist, materialize in-memory pasteboard images (PNG/JPEG/GIF/WebP directly, or TIFF transcoded to PNG via `NSBitmapImageRep` for apps such as DingTalk) into a `0700` staging folder under `$TMPDIR/askhuman-drag-images/` with opportunistic 24-hour stale cleanup.

The manifest also carries `[lints.rust] warnings = "allow"`. Cargo hides the compiler output of registry
dependencies but prints it for `path` dependencies such as this copy, so every build repeated 19 warnings of
upstream code (constants deprecated by newer objc2 releases, `unsafe` blocks that objc2 made redundant, unused
items). The table gives back what an unvendored `wry` would show, which is nothing. It changes no code.

Keep the default focused path, first responder setup and explicit user focus intact.
Remove this patch and the workspace exclusion once Tauri resolves a Wry version
that honors unfocused creation on macOS. Verify a cold inbox, a first reminder
and animation over another editor, automatic restore from the Dock, and explicit
inbox and settings entry points. See section 17 of
[the verification record](../../../docs/specs/persistent-popup-inbox-verification.md).
