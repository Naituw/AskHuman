# macOS popup quotation marks

## Context

An editor can replace punctuation after the next keystroke. By the time the reply is saved, both the caller and history may faithfully reflect already altered text. The fix belongs at the editing boundary.

An isolated WKWebView on macOS 14.6.1 (WebKit 19618.3.11.11.5) inserted three U+0022 characters one by one, inserted a space, then deleted it. With automatic quote substitution enabled the default textarea and a textarea with `autocorrect="off"` both produced U+201C, U+201D, U+201D. With only WebKit quote substitution disabled both retained three U+0022. The system setting remained enabled. This is an engine experiment, separate from verification of a built AskHuman popup.

## Architecture and components

### D1 — Select the popup processes

Covers: REQ-001, REQ-002, NFR-002

In the macOS path of `src-tauri/src/app/mod.rs`, call the policy at entry to `launch` for `View::Popup` and `View::PopupInbox` before Tauri constructs the first webview. These include one-shot, prewarmed and persistent popup paths. Do not configure the separate GUI host or standalone windows. Other platforms keep their existing launch behavior.

### D2 — Configure WebKit once per process

Covers: REQ-001, REQ-002

Use the existing Swift bridge build in `src-tauri/build.rs`. A no-argument C entry point in `src-tauri/swift/PopupQuotes.swift` reads the current Foundation argument domain, sets only `WebAutomaticQuoteSubstitutionEnabled` to false, and puts the merged dictionary back as a volatile domain. This preserves unrelated arguments and leaves persistent preferences intact. Repeating the operation has the same effect.

The [macOS WebKit text checker](https://github.com/WebKit/WebKit/blob/WebKit-7618.3.11.11.5/Source/WebKit/UIProcess/mac/TextCheckerMac.mm#L69-L116) reads this key when initializing its state and otherwise falls back to the system spell checker. The [editor](https://github.com/WebKit/WebKit/blob/WebKit-7618.3.11.11.5/Source/WebCore/editing/Editor.cpp#L4111-L4160) uses that state to include or exclude automatic quote checking. The key is an implementation detail of WebKit. Verify it on each supported engine under test.

### D3 — Preserve the existing text path

Covers: REQ-003, NFR-001, NFR-002

`AnswerComposer.vue` binds the reply to `inputByQ`. `usePopupCore.ts` collects those strings for replies and drafts. `useDraftLoad.ts` restores the stored string. History and caller output already receive text. Leave this path unchanged. Compare the actual glyphs in the popup with the original code points, the draft and both outputs. Check the same input in to-do, confirmation and annotation fields at their own save boundaries. Record distinct failures independently.

## Key design decisions

### K1 — Prevent substitution where WebKit applies it

Covers: REQ-001, REQ-002

A reverse conversion of curly marks would destroy intentional Chinese punctuation. Disabling spellcheck also suppressed substitution in the probe but would remove spelling feedback. The process-local WebKit setting controls just automatic quote substitution. The scope is all webviews in the two popup processes. A future engine that ignores the key will require re-evaluation. No global or persistent fallback is permitted.

### K2 — Separate text integrity from visual evidence

Covers: REQ-003, NFR-001, NFR-002

Do not rewrite the font or text based on a report of changed code points. The working assumption is that the existing font distinguishes intact characters. Check the six shapes at normal size on a real build. If they remain indistinguishable despite correct code points, visual acceptance remains incomplete and the distinct cause must be reported.

## Requirements coverage

| Requirement | Design reference |
| --- | --- |
| REQ-001 | D1, D2, K1 |
| REQ-002 | D1, D2, K1 |
| REQ-003 | D3, K2 |
| NFR-001 | D3, K2 |
| NFR-002 | D1, D3, K2 |
