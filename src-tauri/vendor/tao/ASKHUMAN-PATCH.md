# AskHuman Tao patch

This is crates.io `tao` **0.35.3**, with its original Apache-2.0 license. The mouse-down changes are in
`src/platform_impl/macos/window.rs` and `window_delegate.rs`.

The macOS platform module and `app_state.rs` also expose an opt-out for launch-time
activation. Tauri's setup hook runs after Tao activates the process. An invisible,
unfocused window alone cannot prevent focus theft on cold launch. The opt-out
leaves explicit window focus and the default startup behavior unchanged.

The macOS `drag_window()` implementation used `NSApp.currentEvent` after asynchronous WebView
IPC. Its `0x15` fallback built a window-associated event with `NSEvent.mouseLocation`, a screen
coordinate, as the window-local location. AppKit then received the wrong drag offset; subtracting
it from the pointer position produces the global origin `(0, 0)` instead of the window origin.

The patch retains the original left-button-down event before the native window dispatches it to
WebKit. The latest primary gesture is bound to its window, consumed once by `drag_window()`, and
cleared on mouse-up or window close. A released button or a missing event cannot start a drag.
Native background dragging consumes the gesture too. All event ownership stays on the UI thread,
and no cache borrow is held while AppKit runs. Other platforms are unchanged.

Two additional macOS hooks support native server-side titlebar dragging on Overlay windows:
- `platform::macos::set_native_titlebar_drag_filter` lets the host tell `drag_window()` when
  AppKit's server-side titlebar drag region already owns the press, avoiding a redundant
  `performWindowDragWithEvent:` RPC.
- `view::inset_traffic_lights` preserves an accessory-expanded `NSTitlebarContainerView` instead of
  shrinking it and places the three standard window buttons at the exact vertical offset they
  occupy without the accessory.

Regression: `cargo run --manifest-path src-tauri/Cargo.toml --example popup_window_drag_regression --features custom-protocol`.

The Linux `CursorIgnoreEvents` handler used to `unwrap` the `GdkWindow`. A hidden, unrealized
window has no `GdkWindow` (`gtk_widget_get_window` returns `None`), so asking a newly built
invisible overlay to ignore cursor events aborted the process. The handler now realizes the
widget first and applies the input shape only when a native window exists.

The manifest also carries `[lints.rust] warnings = "allow"`. Cargo hides the compiler output of registry
dependencies but prints it for `path` dependencies such as this copy, so every build repeated 20 warnings of
upstream code (constants deprecated by newer objc2 releases, `unsafe` blocks that objc2 made redundant, dead
code). The table gives back what an unvendored `tao` would show, which is nothing. It changes no code.

Keep the version pinned to the vendored release. Remove this patch once the upstream version used
by Tauri preserves a valid original mouse-down event across IPC and passes this regression.
