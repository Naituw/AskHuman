# Preserve quotation marks in macOS popups

## Context and goal

A developer must be able to send code and Chinese prose in one reply with exactly the quotation marks they chose. In a reported 0.20.1 case, three straight double quotes reached the caller as three right double quotes. A user should be able to detect any distinction while editing and trust the result after submission.

The behavior applies to ordinary questions, sequential questions, and replies to notes. Also check new to-dos, confirmation comments, and message, attachment, and image annotations. Include fields that share the cause. Document a distinct cause separately before expanding the change.

## Required behavior

### REQ-001 — Preserve quotes at entry

Sources: NEED-002, CON-001, DEC-001

When a keyboard, paste operation, or input method commits text, keep the quote characters supplied by that operation. Apply this automatically even with macOS smart quotes enabled. Leave the system preference unchanged. Preserve the direction of deliberate curly quotes.

### REQ-002 — Preserve quotes across edits

Sources: NEED-001, NEED-002

Continuing to type, moving the caret, or deleting adjacent text must leave previously entered quotes unchanged. Editing a quote intentionally affects the selected text as usual. No retroactive substitution may appear when the caret leaves the character.

### REQ-003 — Preserve the reply through storage and delivery

Sources: NEED-003, DEC-002

A restored draft, the matching history entry, and the agent's reply body must contain the same quotation marks in the same order and count as the entered text. Compare any added text independently of selected option labels. For the other fields in scope, compare the displayed text with the field's actual saved or submitted value.

### NFR-001 — Make the distinction visible

Sources: NEED-001, NEED-002

At normal popup text size, a reader must be able to distinguish straight single and double quotes from the respective left and right curly marks. This applies beside and away from the caret. Correct encoding alone does not establish visual legibility.

### NFR-002 — Verify the actual macOS editing path

Sources: CON-002, DEC-002

Compare the current and candidate builds in real macOS popups. Record the build, OS, input method, smart quotes setting, field, steps, observed shapes, and resulting Unicode values. Mark missing observations as untested. Track each field separately so a passing reply does not stand in for another field.

## Acceptance scenarios

| Case | Action | Expected result | Coverage |
| --- | --- | --- | --- |
| A1 | Type three straight double quotes, one at a time. Add a space and remove it with Backspace. | The intermediate values are `"`, `""`, `"""`. The final value is three U+0022 characters. | REQ-001, REQ-002 |
| A2 | Paste `"key" 'value' “中文” ‘单引号’` and move the caret across the text. | The quote sequence is 0022, 0022, 0027, 0027, 201C, 201D, 2018, 2019 in hexadecimal. All six forms are recognizable at normal size. | REQ-001, NFR-001 |
| A3 | Commit curly marks using a Chinese input method, then type and delete adjacent text. | Intentional left and right marks retain their characters and direction. | REQ-001, REQ-002 |
| A4 | Restore a draft, submit, and compare the matching history and agent text. Repeat with an option plus additional text. | All quotes match the original input at every applicable boundary. | REQ-003 |
| A5 | Exercise ordinary, sequential, and note replies. Check the additional fields listed above at their own save or submit boundaries. | Record each outcome separately. Verify fields with a shared cause on the candidate build. | REQ-003, NFR-002 |

Run the editing checks with smart quotes enabled. An unintended change at any step fails that case even if another change later masks it. A visual discrepancy with correct stored characters fails NFR-001. A matching history and returned reply with altered input still fails preservation. No new error dialog is required.

## Scope and traceability

The change is confined to quotation marks on the specified popup surfaces. There are no unresolved product decisions. Baseline observations remain verification work under NFR-002.

| Confirmed entry | Coverage |
| --- | --- |
| NEED-001 | REQ-002, NFR-001, A2 |
| NEED-002 | REQ-001, REQ-002, NFR-001, A1–A3 |
| NEED-003 | REQ-003, A4 |
| CON-001 | REQ-001, A1–A3 |
| CON-002 | NFR-002, A5 |
| DEC-001 | REQ-001 |
| DEC-002 | REQ-003, NFR-002, A5 |
