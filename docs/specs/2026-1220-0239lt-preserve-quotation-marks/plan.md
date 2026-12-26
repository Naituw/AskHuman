# Implement quote preservation for macOS popups

## Context and goal

Prevent WebKit from changing quotes during editing. Preserve the input, drafts and response flow already in place. Keep the behavior confined to the popup hosts identified in the [design](design.md). No new preference, data migration, or text conversion is needed.

## Implementation decisions

Test the small native policy in a separate process before integrating it with popup startup. This lets the tests compare the process preference, persistent defaults and operating system independently. Use the repository's Node test runner and Swift compiler pattern in `scripts/session-end.node-test.mjs`. Keep native build verification separate because a standalone test cannot establish the timing of WebKit initialization inside Tauri.

## Phases and verification

### P1 — Native policy and regression test

Covers: REQ-001, REQ-002, NFR-002; Design: D2, K1

Exercise the Swift entry point from a temporary executable compiled by a macOS-only Node test. Verify preservation of unrelated arguments, persistent defaults and the system preference. Check the behavior on repeated invocation. Compare actual WKWebView editing in separate processes to avoid cached settings. Include a mixed string with intentional curly punctuation. Keep the automated probe independent of the user's current preference.

### P2 — Popup startup integration

Covers: REQ-001, REQ-002, NFR-002; Design: D1, D2, K1

Wire the tested entry point into `src-tauri/src/app/mod.rs`. Restrict it to macOS and both popup variants before builder initialization. Check the other view variants and confirm that the compiler can resolve the bridge. Run relevant script checks, Rust formatting and the repository's health check before native builds. Retain the existing packaging path.

### P3 — Real popup comparison

Covers: REQ-001, REQ-002, REQ-003, NFR-001, NFR-002; Design: D3, K2

Verify A1–A5 on the baseline and a freshly built candidate in isolated local-only instances. Use a Mac with SDK 26 for the full source build and the repository installation script with a Dev target. Keep the daily installation untouched. Record build identity and the input conditions before comparing normal-size text, stored drafts, history and returned text. Exercise all listed fields, including the individual annotation types. Retain unavailable observations as unverified and investigate independent symptoms separately.

## Delivery risks

WebKit may change how it reads the preference. A native engine comparison can detect that before relying on the release binary. A missing SDK, unavailable candidate or missing visual observation leaves P3 incomplete. Keep these distinct from a failed character assertion.

## Requirements coverage

| Requirement | Plan | Design |
| --- | --- | --- |
| REQ-001 | P1, P2, P3 | D1, D2, K1 |
| REQ-002 | P1, P2, P3 | D1, D2, K1 |
| REQ-003 | P3 | D3, K2 |
| NFR-001 | P3 | D3, K2 |
| NFR-002 | P1, P2, P3 | D1, D3, K2 |
