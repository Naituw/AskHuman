# Preserving quotation marks in macOS popup editors

## Current status

**Delivery complete.** The installed candidate passed the eight editor checks. [Round 1](review-code.md#round-1) returned **PASS** for the three files against upstream v0.22.0. The [installation and full CI baseline](#installed) and all twelve [task scenarios](tasks.md) were checked. No repair or maintenance work remains. This result applies to the independently tested tree. The daily application is unchanged.

## Initial implementation

<a id="implementation-1"></a>

### 1. Prevent automatic replacements in the editor

Task 1.1 covers REQ-001, REQ-002 and NFR-002. The first regression run failed before the Swift entry point existed. The new helper in `src-tauri/swift/PopupQuotes.swift` sets only `WebAutomaticQuoteSubstitutionEnabled` to false in the process's volatile argument domain. It keeps the other arguments intact. The existing text and storage paths do not need to reinterpret anyone's punctuation.

The macOS Node test compiles the actual Swift helper. It covered enabled and repeated calls, then gained explicit cases for an absent key and a false value. All three starting states pass. It also checks the system setting, persistent app domain and an unrelated dash preference.

Two separate processes tested an actual WKWebView with a nonpersistent data store. The test inserted three straight double quotes individually, inserted and removed one space, then inserted the mixed passage below. With substitution enabled, ordinary and autocorrect-disabled textareas both produced U+201C U+201D U+201D. With the helper, both retained U+0022 three times and kept the mixed passage intact. The system setting remained enabled. This used WebKit editing commands. It does not exercise the application binary, native keyboard or clipboard.

<a id="implementation-2"></a>

### 2. Select both macOS popup hosts

Task 2.1 covers REQ-001, REQ-002 and NFR-002. The launch check failed before integration. The macOS branch at the start of `launch` in `src-tauri/src/app/mod.rs` now calls the Swift function for `Popup` and `PopupInbox` before Tauri builds a webview. The existing build script collects top-level Swift files. There is no per-field transformation or new setting.

A standalone Rust probe used the source view enumeration and launch prefix with a Swift static library linked using the project's force-load approach. Only the two popup paths changed the key. Settings, history, to-dos, agents and the GUI host left it unchanged. A preliminary dynamic-library probe could not export the internal symbol. The actual packaging uses static linking. The probe alone could not verify timing inside Tauri. Subsequent builds linked both Mac binaries. Linux built without the Swift symbol. On the first base, Windows compiled and ran the Rust tests before a path assertion stopped its release build. The [v0.22.0 run](#installed) subsequently completed that build.

## Original application results

<a id="original-popup"></a>

### 3. Compare editing, recovery and submission

Task 3.1 covers REQ-001 through REQ-003 and both nonfunctional requirements. These observations all use the [original arm64 CI build](https://github.com/Naituw/AskHuman/actions/runs/50511500125) at `b4de3cb0`, version 0.21.3. The host ran macOS 14.6.1, WebKit 19618.3.11.11.5 and enabled smart quotes. Isolated accounts used temporary homes and local popups without messaging credentials. The tests did not install a replacement for the daily executable.

On the ABC keyboard, press Shift + apostrophe three times, then Space and Backspace. The reporter supplied four screenshot references from the original build. The table records a separate keyboard reproduction.

| Operation | Expected quotes | Observed quotes | Observed hexadecimal code points excluding the space |
| --- | --- | --- | --- |
| First key | `"` | `"` | 0022 |
| Second key | `""` | `“"` | 201C 0022 |
| Third key | `"""` | `“”"` | 201C 201D 0022 |
| Add a space | `"""` | `“””` | 201C 201D 201D |
| Remove the space | `"""` | `“””` | 201C 201D 201D |

The mixed sample was pasted after a vertical bar.

```text
"key" 'value' “中文” ‘单引号’
```

The eight pasted marks kept the sequence 0022 0022 0027 0027 201C 201D 2018 2019. At default size the straight and curved forms were visibly different in the ordinary composer. Moving the caret did not change the pasted text. The original application thus fails A1 while retaining this paste in A2. The substitution is already present during editing.

| Surface | Observed at entry or edit | Independently checked boundary |
| --- | --- | --- |
| Ordinary reply | Three curved marks after the last edit. The reporter also identified this behavior in four screenshots. The exact keyboard source for the manual sample is unknown. | After appending the mixed sample, a lossless popup reload restored the whole value. History and CLI user input matched it. |
| Sequential question with an option | With ABC, the additional text followed all five rows above. Arrow movement preserved the paste. | After a popup reload, the selection and both replies survived. History and CLI separated the selected label from the added text. The second answer was `“中文”`. |
| Reply to a note | ABC yielded three curved marks and an intact paste. | A synthetic working session received the text as a user interjection. History stored identical note reply text. |
| New popup to-do | Simplified Pinyin produced `“”` directly. Editing adjacent whitespace preserved the pair. ABC then produced three curved marks after the mixed sample. | The saved row and the isolated CLI to-do list matched the editor. |
| Confirmation comment | Pinyin produced `“”“`. Switching input source and repeating the keys gave `“””`. Pasting kept both forms. | A simulated confirmation returned the same comment. No real operation ran. |
| Message annotation | With ABC the second key gave `“"`. The final prefix was `“””`. | The saved history annotation and CLI annotation kept the prefix and mixed paste. |
| Text attachment annotation | A selection on the second line ended with the same curved prefix and intact paste in its comment. | The saved text selection, history comment and CLI annotation agreed. |
| Image annotation | In the point tool the final prefix was `“””`, followed by the intact paste. | The CLI returned the same comment for the selected point. The original run did not capture a separate history comparison for this image. Both candidate runs checked it. |

One early submission returned `“”"` in history, CLI and replay. Its input steps were incomplete. Other early trials timed out or lost their automation connection. They supply no completed submission evidence. Later isolated runs provided the comparisons above. Input-source switches can affect the focused app differently from the reported keyboard layout. The controlled Pinyin pair is the evidence for deliberate curved input. A quoted phrase that first showed a straight mark is insufficient proof of a curved input-method commit.

<a id="candidate-build"></a>

## Candidate build and test setup

The authorized [test commit](https://github.com/Zts0hg/AskHuman/commit/b11ac6443cbd05f60e86bae372c650427e002136) contains two implementation changes and one regression test on top of `b4de3cb0`. The release-mode [CI run](https://github.com/Zts0hg/AskHuman/actions/runs/50568840191) uses the repository's unchanged build workflow. The test checkout is separate from the implementation worktree. No pull request has been opened.

The [daemon](https://github.com/Naituw/AskHuman/blob/b4de3cb052890321d83f5c1c0609e3ecfa9040e0/src-tauri/src/daemon/runtime/mod.rs#L6296-L6308) routes every new request to the merged host, even with a legacy independent-window preference. It closes [standby helpers from the retired mode](https://github.com/Naituw/AskHuman/blob/b4de3cb052890321d83f5c1c0609e3ecfa9040e0/src-tauri/src/daemon/runtime/mod.rs#L5097-L5117). Cold and prewarmed requests therefore exercise `PopupInbox`. Coverage of the legacy `Popup` path comes from the separate startup probe.

<a id="candidate-results"></a>

### 4. Candidate results on the same Mac

Tests used the [Apple Silicon job](https://github.com/Zts0hg/AskHuman/actions/runs/50568840191/job/156035803380) from the test commit. The workflow built the real application with `custom-protocol` and SDK 26.5. The downloaded archive matched the GitHub digest and contained one arm64 Mach-O executable. Each temporary app used an identical copy. Versions and identities were checked separately because both the baseline and candidate report 0.21.3.

| Item | Identity |
| --- | --- |
| Test commit | `b11ac6443cbd05f60e86bae372c650427e002136` |
| CI artifact | `ci-binary-aarch64-apple-darwin`, ID `17343737304` |
| Archive SHA-256 | `37c6facab4d741ef8e7e766b33e04fc6f226554bc3b5d6fe916463208a2544d2` |
| Executable SHA-256 | `90e5a5848954b20eed1d4a651cf06dc07c0cf42592a3d8706e00b1dec07ecdf5` |
| Runtime | macOS 14.6.1, WebKit 19618.3.11.11.5, smart quotes enabled before and after testing |

The isolated test instances used temporary account and application directories, local popups, and synthetic inputs. The first cold launch failed before a popup was available during severe host load. No answer from that attempt counts. A fresh launch of the same binary connected with one pending request. The note and extra-field runs started a daemon with prewarming enabled. Logs showed a connected popup host with zero requests before each run. The note run used the same process through submission. After creating the to-do, a lossless popup reload restored mouse access for selection in the annotation tests. The confirmation used that replacement process.

#### A1 and A2 — Keyboard and paste

In ABC, Shift + apostrophe produced the following values in the ordinary, sequential and note editors. The input was read after each key. The last column excludes the space.

| Step | Original | Candidate | Candidate hexadecimal code points |
| --- | --- | --- | --- |
| First double quote | `"` | `"` | 0022 |
| Second double quote | `“"` | `""` | 0022 0022 |
| Third double quote | `“”"` | `"""` | 0022 0022 0022 |
| Space | `“””` | `"""` | 0022 0022 0022 |
| Backspace | `“””` | `"""` | 0022 0022 0022 |

The ordinary reply also retained three typed apostrophes (0027 each) after another Space and Backspace. All eight editors retained three straight double quotes after the sequence. Each then received a vertical bar, a space and the [original mixed sample](#original-popup). The paste retained 0022 0022 0027 0027 201C 201D 2018 2019. In the normal-size reply editor, straight strokes and directional quotation marks were visibly distinct. The insertion caret next to the final right single quote could partly obscure it. Moving the caret left or right preserved every character in ordinary, sequential and note replies.

#### A3 — Deliberate curly punctuation

Simplified Pinyin produced curly marks directly, including a first-key left double quote in the to-do editor. Its pair `“”` (201C 201D) survived adjacent insertion and deletion, switching to ABC, and appending straight quotes. In the second sequential answer, Pinyin produced `”“‘’` one character at a time (201D 201C 2018 2019). This exact order was preserved even though the double quotes began with a closing mark. A separate prewarmed reply returned `“”`. The input method can start with a curly mark. This differs from rewriting a previously entered straight character.

#### A4 and A5 — Persistence and delivery

Here “mixed sample” means the pasted passage above, including its separator. Each row compares the editor with the applicable output.

| Editor | Observation |
| --- | --- |
| Ordinary reply | Three straight double quotes, three straight single quotes and the mixed sample survived `popup reload`. The draft, history and CLI user input matched. |
| Sequential reply | The selected option and both answers survived a second reload. History and CLI preserved the option label separately from the three straight double quotes and mixed sample. The second answer preserved the four Pinyin marks. |
| Note reply | The prewarmed host kept three straight double quotes and the mixed sample in both `noteReply.text` and the caller's user interjection. |
| New to-do | The saved row and the isolated `todo list` showed the Pinyin pair, three straight double quotes and the mixed sample. |
| Confirmation comment | The simulated denial returned the exact three straight double quotes and mixed sample in `result.comment`. No real permission or operation was involved. |
| Message annotation | The comment on the test heading matched the three straight double quotes and mixed sample in history and CLI output. |
| Text attachment annotation | The comment on line 2 of the synthetic file matched in the editor, attachment history and CLI output. |
| Image annotation | The point comment at pixel (121, 126) in a 256 × 256 sample matched in the editor, image history and CLI output. |

The three annotation strings were also compared programmatically against the expected literal in their separate history records. All temporary daemons and test directories were removed, including the exported annotated image. The original input source was restored. The daily executable and tracked user configuration paths and modification times stayed unchanged. No IM account participated in the test.

<a id="manual-confirmation"></a>

### 5. Manual confirmation

The reporter personally exercised a fresh, prewarmed popup labeled with the candidate commit. The reply mixed straight single quotes, straight double quotes and directional punctuation deliberately. The value in history and the text delivered to the caller matched exactly. The reporter confirmed that continuing to type did not change previous marks. This is an independent visual confirmation of mixed input. The exact three-key sequence is documented in the controlled comparison above.

## Checks on the first candidate

| Check | Result and scope |
| --- | --- |
| `node --test scripts/popup-quotes.node-test.mjs` | Passed after extending coverage to all three initial states. |
| `cargo fmt --manifest-path src-tauri/Cargo.toml --check`, `git diff --check`, `git lfs fsck` | Passed. A temporary index with only the three source and test files also passed staged comment and public-hygiene checks. |
| Four Node test files targeting quotes and repository policy | 19 passed before the final extension of the preference test. |
| `pnpm exec vitest run --maxWorkers=1` over nine popup files | 190 passed. This covers composers, drafts, annotations, confirmations, notes and to-dos at component level. |
| All Node script tests, one worker | First run had 402 passes, 24 skips and one unrelated timing assertion. The isolated rerun and full repeat passed, with 403 passes, 24 skips and no failures on the repeat. See [test notes](issues.md#suite). |
| Swift type check and `./scripts/install.sh` | SDK 15.2 cannot compile the existing speech engine. The isolated install was interrupted during dependency compilation. No local build was produced. |
| [Fork CI](https://github.com/Zts0hg/AskHuman/actions/runs/50568840191) | 7 of 9 jobs passed. Apple Silicon passed frontend and script tests, Clippy, Rust tests, release build, process checks and upload. Intel Mac, Linux, iOS package, policy, broker and relay also passed. Audit and Windows failed. |
| Isolated CI application | A1–A5 observed on the same host with cold and prewarmed popups. The CI application lacks the installation script's development feature set. |

<a id="installed"></a>

## Installed build on the upstream v0.22.0 base

Task 3.1 covers S8–S12 and A1–A5. The feature worktree advanced to upstream `8f000417d0134c383e50cd699ebf524480480525`. The [test snapshot](https://github.com/Zts0hg/AskHuman/commit/613c849ed2c2f5451183ca1d0327d9002bf30ab3) has exactly the same three changes against that base. The [standard CI run](https://github.com/Zts0hg/AskHuman/actions/runs/50581388299) passed all nine jobs. The previously failing audit and Windows assertion passed with the [upstream changes](issues.md#suite). No dependency or Windows edits are part of the quote patch.

A separate [installation workflow](https://github.com/Zts0hg/AskHuman/actions/runs/50583198767) checked out the test snapshot and ran the unmodified `./scripts/install.sh` with SDK 26.5, a Dev target and ad hoc signing. It verified the installed binary, build record, version, byte-identical copy, help smoke test and Swift regression. The verification workflow stays on a separate test branch. Local checks verified the downloaded archive, signature, embedded SDK, Git commit, build inputs and executable before launch.

| Identity | SHA-256 |
| --- | --- |
| Build inputs | `c7b85376a6e58bffb4abe5350d0471478eae78398e21dee3346c4d0ebb22f87e` |
| Artifact 17348787051 | `cb8097847b228f479a6f891ac10ce3711ac4452087dd55f06c52eb58e9d0a345` |
| Installed arm64 executable | `df0554f3166f1ece792861fa7d4be9c8dbffe3f144714a9ff83eb9572e8dbc88` |

The installed executable ran in temporary app bundles on macOS 14.6.1, with separate test accounts, a local popup channel, smart quotes enabled and no IM account. Repeating S1–S7 on the new base gave the same WKWebView comparison and two active versus five unaffected launch paths. Rust formatting, diff whitespace, LFS integrity and the Swift regression passed. Both Mac targets, Windows and Linux built in CI.

For S8–S12 the standard sample was three consecutive U+0022 characters followed by `| "key" 'value' “中文” ‘单引号’`. The passage's quote values were 0022 0022 0027 0027 201C 201D 2018 2019. The ordinary ABC input and the straight-key sequences in the sequential and note fields produced one, two and three straight quotes. An adjacent space, Backspace and moving the caret preserved the prior marks. All six shapes were distinguishable at normal size, including next to the caret. The visual checks sampled the shared 14 px composer, 13 px to-do and message editors, and 12.5 px image pin input. The text checks exercised every field. In the Pinyin check, a quote key produced a directional mark immediately. Its direction did not change on the next keystroke or when editing adjacent text.

| Field | Checked result on the installed executable |
| --- | --- |
| Ordinary reply | The sample with three additional U+0027 characters before the separator survived popup reload. The restored text, history and caller matched. |
| Sequential reply | Option A and the standard sample remained separate. The second answer contained three U+201C U+201D pairs, one from explicit keyboard shortcuts and two from Pinyin. Two reloads preserved the drafts at their respective stages. Both final answers matched history and caller output. |
| Note reply | The prewarmed editor's sample matched the note history and the caller's interjection. |
| New to-do | Both the saved row and the isolated list contained the sample. |
| Confirmation comment | The simulated denial returned the sample as the popup comment without invoking a real operation. |
| Message annotation | The heading selection's note matched the sample in history and the caller response. |
| Text annotation | The second line of a synthetic file carried the same note in both outputs. |
| Image annotation | The pin at (121, 126) on a 256 × 256 test image carried the same note in both outputs. |

Programmatic comparisons checked the returned strings and their separate save boundaries. Desktop automation timed out between tests. Unfinished attempts were excluded and the affected tests completed after reconnection. The daily executable and AskHuman configuration retained their original modification times. The separate Codex configuration timestamp changed during testing, so no claim is made that all user files stayed unchanged. Test processes, temporary accounts and the exported annotated copy were removed. No daily installation or upstream submission was performed.

The WebKit preference is an implementation detail. Repeat the native comparison when the macOS web engine changes. A successful result on this host does not establish behavior across every macOS release.

<a id="review-outcome-1"></a>

## Review and delivery

The [complete review](review-code.md#round-1) covered the original feature work after updating its base. The independent reviewer requested additional evidence for the original input paths and the smaller annotation fonts. An original-build repeat, archived test outputs and four native screenshots supplied those observations. No product change followed the review. The checks for S1–S12 used Swift preconditions, real WKWebView controls, the launch selection probe, build receipts, native observations and exact string comparisons against the saved and delivered values.

There were no findings to repair or refute, no suggested maintenance actions and no outstanding decisions. Both human records, links and machine results were reconciled with the reviewed state. A future change to the proposed files, including any public documentation export, needs a fresh scope check.
