# AskHuman Wry patch

Source: crates.io `wry` 0.55.1, Apache-2.0 OR MIT. The release archive has SHA-256
`186f9871daa55fd9c016578b810d149de58367113db7fb72b462d2323ce19514`.
The source, manifest, examples and licenses are from that archive.

The only code change is in `src/wkwebview/mod.rs`. Only call the macOS application
activation APIs on WebView construction when `attributes.focused` is true. Tauri
passes this value through from the WebView window builder. A call to activate on
an unfocused window can bring a different window of the same process to the front
and take typing away from the user's editor. In particular this affects the first
creation of both the inbox reminder and its transparent animation window. The Tao
launch setting covers a different point in the application lifecycle.

Keep the default focused path, first responder setup and explicit user focus intact.
Remove this patch and the workspace exclusion once Tauri resolves a Wry version
that honors unfocused creation on macOS. Verify a cold inbox, a first reminder
and animation over another editor, automatic restore from the Dock, and explicit
inbox and settings entry points. See section 17 of
[the verification record](../../../docs/specs/persistent-popup-inbox-verification.md).
