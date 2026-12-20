# Preserve quotation marks in macOS popups

## 1. Verify the native policy

- [x] 1.1 Implement and verify the isolated Swift entry point in `src-tauri/swift/PopupQuotes.swift` with a macOS regression test in `scripts/popup-quotes.node-test.mjs`. Run the Node test and compare the two WKWebView modes in separate processes. Covers: REQ-001, REQ-002, NFR-002; Plan: P1

**Test Scenarios**

- S1. Begin with automatic substitution enabled in the test process. Calling the policy must disable the WebKit quote check.
- S2. Apply the policy twice with substitution already off. The resulting setting and unrelated argument keys must be stable.
- S3. Confirm that app preferences on disk and the system smart quotes setting stay unchanged.
- S4. Compare typing three U+0022 characters, adding and deleting a space, and inserting intentional curly quotes with and without the policy in the real web engine. Record the actual Unicode results.

## 2. Apply the policy at popup startup

- [x] 2.1 After 1.1, connect the entry point in `src-tauri/src/app/mod.rs`. Verify the process selection, macOS-only linkage and order relative to webview construction. Run Rust formatting, the applicable script checks and the build checks described in P2. Covers: REQ-001, REQ-002, NFR-002; Plan: P2

**Test Scenarios**

- S5. Both one-shot and inbox popup launches, including prewarmed ones, configure the policy before the first webview.
- S6. The shared GUI host and standalone settings, history, to-do and agent windows stay outside the policy.
- S7. The native symbol resolves on macOS. Non-macOS builds have no dependency on the Swift symbol.

## 3. Verify the actual user experience

- [x] 3.1 Record the baseline evidence independently. Once 2.1 is integrated, build and install an isolated candidate with `scripts/install.sh` on a compatible Mac. Recheck A1–A5 through local-only popups. Record build, environment, text at each boundary, and unverified cases in `implementation.md`. Covers: REQ-001, REQ-002, REQ-003, NFR-001, NFR-002; Plan: P3

**Test Scenarios**

- S8. Compare straight quotes at each keystroke, after a space and Backspace, and after moving the caret in ordinary, sequential and note replies.
- S9. Paste the A2 passage. At normal size, distinguish the six forms and verify their code points.
- S10. Commit Chinese curly punctuation through an input method. Editing adjacent text must preserve its direction and count.
- S11. Restore and submit a draft. Compare the original with history and the caller's answer for free text and an option with additional text.
- S12. Check new to-dos, confirmation comments, text, attachment and image annotations at their own save boundaries. Retest shared causes and record independent findings separately.

## Coverage and dependencies

| Plan | Requirements | Task and scenarios |
| --- | --- | --- |
| P1 | REQ-001, REQ-002, NFR-002 | 1.1, S1–S4 |
| P2 | REQ-001, REQ-002, NFR-002 | 2.1, S5–S7 |
| P3 | REQ-001, REQ-002, REQ-003, NFR-001, NFR-002 | 3.1, S8–S12 |

The candidate run requires 1.1 and 2.1. Baseline evidence can be gathered before those tasks. A missing native build or user-visible check keeps 3.1 open.
