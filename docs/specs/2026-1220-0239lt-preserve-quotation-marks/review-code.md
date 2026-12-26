# Code review record for macOS popup quotation marks

## Current review status

- **Latest and final complete review** [Round 1](#round-1) returned **PASS**. No incremental review or repair round was necessary.
- **Reviewed state** Three files against upstream `8f000417d0134c383e50cd699ebf524480480525`, also verified as test snapshot `613c849ed2c2f5451183ca1d0327d9002bf30ab3`.
- **Delivery** Complete. The [implementation and delivery record](implementation.md#review-outcome-1) covers test evidence, limits and disposition.
- **Archive** The six report sections below retain their wording. The external review store holds the target-bound schema 3 result and schema 1 maintenance companion. Both were checked against the report and the selected state.

## Review rounds

<a id="round-1"></a>

### Round 1 — Complete review

Source fingerprint `sha256:5cc2b8dcc5a21bbf9a26a94da1c209571cbe134efc1180499e9293579bc8207a`. The [installed build](implementation.md#installed) was the application under test. The [disposition](implementation.md#review-outcome-1) records the outcome.

#### Verdict

**PASS** — The verified macOS popup build preserves the six quotation marks through editing and delivery. All five stages completed with no attributable defect.

#### Scope

The complete default target uses upstream/main as its base. HEAD and merge base are `8f000417d0134c383e50cd699ebf524480480525`. Three entries were reviewed, one unstaged and two untracked, with zero committed or staged changes against that base. The test snapshot is `613c849ed2c2f5451183ca1d0327d9002bf30ab3`. Its three changed files match the worktree byte for byte.

Both isolated reviewers reproduced `sha256:5cc2b8dcc5a21bbf9a26a94da1c209571cbe134efc1180499e9293579bc8207a`. The primary and one specialist covering seven related profiles completed their reviews independently. Decision mode was `reviewer`. The coordinator applied the `codexspec-process-records-v1` projection. The two separately checked process records, `.codexspec/specs/2026-1220-0239lt-preserve-quotation-marks/implementation.md` and `.codexspec/specs/2026-1220-0239lt-preserve-quotation-marks/review-code.md`, were withheld from both reviewers. Neither appears in the three-entry Git inventory. Records are under `$CACHE/codexspec/review/16195f5a57f407aabc4905dceecbc7f6a1a0349920757924a21f2c90a0c33d64/results/sha256-5cc2b8dcc5a21bbf9a26a94da1c209571cbe134efc1180499e9293579bc8207a/`, where $CACHE is XDG_CACHE_HOME or ~/.cache.

Five contracts and six partitions were complete. The primary traced preferences, startup and editor behavior. The specialist cross-checked lifecycle, build and interface compatibility. Parsing/configuration and persistence/state apply to the volatile override. Concurrency/lifecycle covers prewarm, replacement and reuse. Build/dependency behavior covers native linkage. Command/process execution and filesystem/path handling cover the Swift regression harness. Public API/CLI compatibility covers reply blocks and history.

| Dimension and standards | Evidence and completed assessment |
| --- | --- |
| LOG, BUS, Swift semantics and Rust ownership | The argument domain retains its other keys. Both popup entries configure the check at app/mod.rs:949–957 before the builder at 991. Five other launch roles skip the call. |
| SEC, ROB, JavaScript values and lifecycle, shell execution | The regression uses fixed compiler arguments, a private temporary directory, cleanup, timeouts and exit assertions. The install used an isolated Dev target. |
| CON, TypeScript values and lifecycle | Cold launches, prewarmed hosts and reloads follow the same startup path. Stale drafts and competing submissions retain their existing guards. |
| PER, MAI-01–03 | A synchronous dictionary update occurs once per popup process. There is no new per-keystroke work. The guard, ABI and test have no substantiated structural maintenance problem. |
| Python values and errors | External probes check subprocess exits and compare independent launch and WebKit samples. |

#### Findings

None. P0, P1, P2 and P3 counts are all zero. The sibling search covered all seven launch roles, rejected handshakes, replacement hosts, two reply transports, eight editor surfaces and both Mac architectures. No competing quote conversion was found. No root-cause search or follow-up was required.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete for `.codexspec/specs/2026-1220-0239lt-preserve-quotation-marks`. NEED-001–003, CON-001–002, DEC-001–002, REQ-001–003, NFR-001–002, A1–A5 and S1–S12 were assessed.

- C-001 and C-002 cover the process preference and launch boundary. The Swift test checks absent, true and false starting states, repeat use, the dash setting, persistent defaults and system smart quotes. The macOS-only ABI links the top-level Swift source through build.rs:77–177. Auxiliary views in a popup process share its policy as specified in K1.
- C-003 and C-004 cover input, recovery and delivery. The composer, draft loader, inbox and coordinator preserve the chosen text. Selected labels remain separate from typed answers. History and CLI matched after both free and sequential draft recovery. Note interjection, to-do list, simulated denial and the three annotation outputs retained the submitted marks. JSON, remote and MCP compatibility were inspected by code trace.
- C-005 covers visual and application evidence. At normal size, the primary examined four screenshots representing the shared 14 px, workspace and annotation 13 px, and image pin 12.5 px styles. Straight strokes and directional marks are distinguishable beside and away from the caret. Each field has its own text comparison.

#### Verification Summary

- The coordinator ran `git diff --check HEAD`, `node --test scripts/popup-quotes.node-test.mjs` (one pass, zero skips), `cargo fmt --manifest-path src-tauri/Cargo.toml --check` and `node scripts/dev-build-record.mjs snapshot "$PWD"` read-only with external temporary storage. All exited 0 with unchanged Git state and selected bytes. Both reviewers independently inspected code and evidence.
- Pre-review `git lfs fsck` passed. [CI 50581388299](https://github.com/Zts0hg/AskHuman/actions/runs/50581388299) passed nine jobs, including pnpm build and test, applicable Clippy and Rust tests, four platform builds, Unix process checks, policy, audit, broker, relay and iOS. [Installation 50583198767](https://github.com/Zts0hg/AskHuman/actions/runs/50583198767) passed the repository Dev installer, identity checks, help smoke and native regression on SDK 26.5. The source fingerprint starts with `c7b85376` and the arm64 binary fingerprint with `df0554f3`. No installation was repeated inside the read-only review.
- The Swift/WebKit control and the original 0.21.3 application on macOS 14.6.1 yielded U+201C U+201D U+201D after the three-key sequence and adjacent edit. The policy probe and isolated installed 0.22.0 candidate retained three U+0022. The startup probe exercised seven processes. ABC input, simplified Pinyin, pasted mixed punctuation, caret motion, popup reload and field-specific submissions were checked. No mandatory check was omitted.

#### Coverage Gaps

None for the confirmed scope. Visual observations represent distinct editor styles. The engine tested was WebKit 19618.3.11.11.5. The implementation-specific preference warrants retesting after engine changes. No pending decision or unresolved obligation remains.
