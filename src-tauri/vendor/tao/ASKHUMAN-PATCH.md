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
and no cache borrow is held while AppKit runs.

Two additional macOS hooks support native server-side titlebar dragging on Overlay windows:
- `platform::macos::set_native_titlebar_drag_filter` lets the host tell `drag_window()` when
  AppKit's server-side titlebar drag region already owns the press, avoiding a redundant
  `performWindowDragWithEvent:` RPC.
- `view::inset_traffic_lights` preserves an accessory-expanded `NSTitlebarContainerView` instead of
  shrinking it and places the three standard window buttons at the exact vertical offset they
  occupy without the accessory.

On Linux, `CursorIgnoreEvents` in `src/platform_impl/linux/event_loop.rs` used to unwrap a
`GdkWindow` before a hidden overlay had one. The handler now calls GTK's widget-level
`window.input_shape_combine_region` with an empty Cairo region for click-through or `None` to
restore input. GTK applies the shape when the widget is realized, so the overlay can request
click-through once before its first show. On X11, reparenting window managers such as `xfwm4`
only mirror a client's `ShapeInput` onto their frame when they receive `ShapeNotify` after
framing, so the event loop also tracks click-through windows and re-applies the empty input
region on X11 `map-event` (`MapNotify`). Callers still only need to call
`set_ignore_cursor_events(true)` once while hidden.

The manifest also carries `[lints.rust] warnings = "allow"`. Cargo hides the compiler output of registry
dependencies but prints it for `path` dependencies such as this copy, so every build repeated 20 warnings of
upstream code (constants deprecated by newer objc2 releases, `unsafe` blocks that objc2 made redundant, dead
code). The table gives back what an unvendored `tao` would show, which is nothing. It changes no code.

## Verification and removal

Keep the version pinned to the vendored release until the Tao version used by Tauri passes both checks.

- On macOS, run `cargo run --manifest-path src-tauri/Cargo.toml --example popup_window_drag_regression --features custom-protocol`.
  Retire the drag patch when upstream preserves the original mouse-down event across IPC and passes this regression.
- On Linux, create a hidden overlay, call `set_ignore_cursor_events(true)` once, then show it
  (and hide/show it again). Verify the first and subsequent shows succeed and clicks reach the
  window beneath it under a reparenting X11 window manager such as `xfwm4`, including at the
  top-left corner. Call `set_ignore_cursor_events(false)` and verify the overlay receives clicks
  again.
  Retire the Linux patch when upstream passes this check without forcing realization or repeating the request.
