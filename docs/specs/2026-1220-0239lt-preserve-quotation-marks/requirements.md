# Preserve quotation marks in macOS popups

**Feature ID** `2026-1220-0239lt`

**Status** Confirmed

**Last confirmed** 2026-12-20

A person replying to a coding agent needs to tell whether a quotation mark is straight or curved and trust that the agent will receive the same character. This matters when a single reply contains both code and Chinese prose.

## Reported behavior

In AskHuman 0.20.1 on macOS 14.6.1, three consecutive presses of the straight double quote key produced the visible sequence `"` → `”"` → `””"`. After typing a space and deleting it, the user submitted the reply. Both the local history and the tool result contained `”””` (three U+201D characters). The intended text was `"""` (three U+0022 characters). Deliberately typed Chinese double quotation marks stayed curved.

This observation concerns the reply field in 0.20.1. Reproduction on 0.21.3 and the behavior of the other fields require separate checks under CON-002.

## Needs

### NEED-001 — Recognize the quotation marks while editing

- **Status**: confirmed
- At the popup's normal text size, the user must be able to distinguish straight single and double quotes, opening and closing curly single quotes, and opening and closing curly double quotes. Check them side by side in a single line such as `"key" 'value' “中文” ‘单引号’`.
- The visible distinction must hold both beside the caret and after the caret moves away.

### NEED-002 — Keep the characters the user entered

- **Status**: confirmed
- Preserve each quote entered by typing, pasting, or committing text through an input method. Continuing to type, moving the caret, or deleting an adjacent character must leave existing quotes intact.
- Type three straight double quotes one at a time. The successive values must be `"`, `""`, and `"""`. Add one space and press Backspace once. The field must still contain exactly three U+0022 characters.
- Preserve intentionally entered curly marks, including their opening or closing direction. A mixed passage must retain both kinds of quotation marks.

### NEED-003 — Preserve quotes through delivery

- **Status**: confirmed
- Compare the original quote characters with the text in the field, the restored draft, the local history entry, and the reply body received by the agent. Quote type, direction, order, and count must agree at each stage.
- Check both a free-text reply and a selected option with additional typed text. In the latter case, compare the user's added text separately from the option label.

## Constraints

### CON-001 — Respect system and input method preferences

- **Status**: confirmed
- The behavior must hold even when macOS smart quotes are enabled. Leave the user's system settings unchanged. Preserve the characters that the input method commits, including deliberately curved punctuation.

### CON-002 — Verify in a real macOS popup

- **Status**: confirmed
- Establish the behavior on the current build before evaluating a fix. Record the AskHuman build, macOS version, input method, smart quotes setting, field, and input sequence for each case. Distinguish observed substitutions from differences in appearance.
- For each surface in DEC-002, report which steps change a mark, which preserve it, and which remain untested. Compare the displayed characters at normal size with the underlying Unicode values and the saved or delivered text. Repeat the affected cases on the candidate build.
- Use the following characters for comparison.

| Form | Character | Unicode |
| --- | --- | --- |
| Straight single | `'` | U+0027 |
| Straight double | `"` | U+0022 |
| Opening and closing curly single | `‘` and `’` | U+2018 and U+2019 |
| Opening and closing curly double | `“` and `”` | U+201C and U+201D |

## Decisions

### DEC-001 — Preserve input by default

- **Status**: confirmed
- Users must get the behavior in NEED-001 through NEED-003 without enabling a new setting. This lets a user enter code and Chinese prose in the same reply without switching modes.

### DEC-002 — Check each popup field and group fixes by cause

- **Status**: confirmed
- Verify ordinary questions, sequential questions, and replies to notes. Each uses the [shared reply composer](https://github.com/Naituw/AskHuman/blob/b4de3cb052890321d83f5c1c0609e3ecfa9040e0/src/views/popup/AnswerComposer.vue#L107-L122).
- Also check new to-do text, confirmation comments, and annotations on message text, attachments, and images. For each, compare what the user sees with the text saved or submitted by that field.
- Include other affected popup fields in the same fix when they share the cause. If a field has a separate cause, document the finding and discuss it separately before expanding the fix.

## Confirmation log

### 2026-12-20

The user confirmed the display, editing, and delivery requirements, the default behavior with smart quotes enabled, and the field coverage. The user requested that reproduction on the current release and verification of affected fields be part of acceptance. These checks are included in CON-002.

**Confirmed entries** NEED-001, NEED-002, NEED-003, CON-001, CON-002, DEC-001, DEC-002.
