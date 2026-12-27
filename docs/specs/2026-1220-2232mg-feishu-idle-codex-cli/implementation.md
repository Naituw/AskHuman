# Implementation record for Feishu continuation

> The [specification](spec.md) describes the final behavior. This chronological record includes superseded approaches and interim failures. Run and job numbers refer to the contributor's fork unless labeled upstream. The [automated results](#event-96) and [real Mac acceptance](#event-99) cover the same source revision.

## Integration checks

### Latest integration

[`70083dc9`](https://github.com/Zts0hg/AskHuman/commit/70083dc92d21e1ed80369aa5f969e16e137e0a5f) incorporates upstream [`3f6d67c0`](https://github.com/Naituw/AskHuman/commit/3f6d67c05aaf1c1be020dacd7dc158a08b8bb8b1). The only textual conflict was in the regression test for interjections during `ask` and `whats_next`. The test now takes the upstream process environment lock across both cases. Each case checks that the answer records the correct input IDs, issues no read receipt before completion, issues one receipt after completion and leaves the restored queue empty.

The first run exposed a separate interaction with upstream’s title test. Its new assertion checks for `agents.json`, while the default registry in these tests is in memory. The persistence test now loads a file-backed registry after pinning its temporary target. This retains the file assertion and leaves production registry initialization unchanged.

All 380 targeted Rust tests passed after the fix at `70083dc9`. The preceding merge at `90fc8ee9` passed 202 desktop tests and 21 repository script tests. Only the Rust test fixture changed between those commits. The recovery test ran alongside two tests that change the Dev target. Other cases covered device attribution, gateway startup, Feishu dispatch, idle expiry and pending input. The local Rust test build omitted `SpeechBridge.swift` and `SpeechEngine.swift` because the installed SDK lacks the macOS 26 speech APIs. The full build and live results below apply to the preceding revision.

### Installed Dev build and live Feishu on 04951a9a

The [arm64 fork workflow](https://github.com/Zts0hg/AskHuman/actions/runs/52124413538) built [`04951a9a`](https://github.com/Zts0hg/AskHuman/commit/04951a9ab61b011500dea154a2d98eda9ec583dd) with the macOS 26.5 SDK, including the speech sources. All three jobs passed across attempts. The Rust main binary passed 6,226 tests with 15 ignored. The library passed 15 tests. Clippy, 5,457 frontend tests, 423 script tests and three installed process checks passed. The script suite skipped 25 tests.

On December 28, 2026, the operator used the verified Dev binary on macOS 14.6.1 with Codex CLI 0.180.0. Two open terminals each held a different random word. The resumed tmux session retained its original thread ID. Only its isolated registration time was moved back by 3,601 seconds. The normal sweep retired that registration at age 3,610 seconds. The daemon, both loaded threads and the fresh terminal's registration stayed unchanged.

| Observation | Resumed tmux | Fresh regular terminal |
| --- | --- | --- |
| User inputs and turns before and after `/status` | 2 → 2 | 1 → 1 |
| After one numbered Feishu message | 3 | 2 |
| After one more local input | 4 | 3 |

Both numbers appeared in the private status response. Each message omitted both words. Each terminal showed progress without a keystroke, and Feishu reported submission followed by a confirmed start. The original threads retained their histories and recalled only their own words on both the remote and local turns. A model connection timeout on the resumed thread recovered without a duplicate turn. Both clients returned to idle.

The [PR audit on `04951a9a`](https://github.com/Naituw/AskHuman/actions/runs/52121697851/job/161167834952), [upstream at `46bd33ea`](https://github.com/Naituw/AskHuman/actions/runs/52110595457/job/161132447625) and [upstream at `3f6d67c0`](https://github.com/Naituw/AskHuman/actions/runs/52150813167/job/161261066245) all report `RUSTSEC-2026-0724` for `zbus` 4.4.0 and 5.17.0. The merged branch uses the upstream lockfile and audit settings unchanged.

### Earlier integration

The integration commit [03149ea6](https://github.com/Zts0hg/AskHuman/commit/03149ea6dcefd30df2673a73bc056e4f11e1a947) includes [upstream 46bd33ea](https://github.com/Naituw/AskHuman/commit/46bd33ea32f223175120716194da6d0415204c7a). It uses the upstream `AgentMessenger` plan, per-entry queue claims and single-response hooks. An explicit Feishu number selects the original CLI thread. The review covered queue revisions and agent-specific counts, profile ownership, pending human requests, restart recovery and the boundary between idle starts and working interjections.

The merge retained upstream’s queue revision accessor alongside agent-specific pending counts. It also kept the upstream iOS gateway synchronization from `687461d8`, which supersedes the equivalent test ordering in `7df1bddf`. The cross-platform pruning fix from `c7c87fa2` remains in place.

### Verification by revision

- **Integrated code at `03149ea6`.** The isolated test binary passed 875 distinct Rust tests. They covered expiry and original-number delivery, refusal after thread unload, queue revision changes, agent isolation, interruption recovery and both iOS resumption cases. The local desktop checks passed 122 tests across the agent and interaction views. Another 21 Node tests covered commit messages, comments, repository invariants and public hygiene. Formatting, repository checks and the PR commit and comment checks passed.
- **Earlier integration at `7df1bddf` on `e0115cc7`.** All nine jobs in the [fork workflow](https://github.com/Zts0hg/AskHuman/actions/runs/52055468698) passed across attempts for this commit. The [Apple Silicon job](https://github.com/Zts0hg/AskHuman/actions/runs/52055468698/job/161092089079) passed 6,185 main Rust tests with 15 ignored, Clippy, a release build and three process checks. Linux and Windows ran native checks. The Intel Mac build was cross-compiled.
- **Before integration at `6baebf71`.** The [automated checks](#event-96) and [installed Mac exercise](#event-99) below cover that revision only.

The earlier local Rust test build used an isolated copy without `SpeechBridge.swift` and `SpeechEngine.swift` because the installed macOS 15.2 SDK lacks the speech APIs introduced in macOS 26. The repository retains both files.

## Pre-integration status

- **Delivery status**: complete
- **Current work / blockers**: All acceptance checks passed on 6baebf71.
- **Latest code review**: [Round 25 — complete PASS](review-code.md#round-25)
- **Final complete review**: PASS in round 25
- **Verification**: [Automated checks and installation](#event-96) and [live acceptance](#event-99).
- **Record checks**: passed
- **Authority**: [requirements.md](requirements.md), [tasks.md](tasks.md)
- **Review history**: [review-code.md](review-code.md)

## Initial Implementation

<a id="implementation-1"></a>

### Implementation 1 — Establish the verification baseline

The feature branch advanced by fast-forward to upstream 8f000417 before implementation. All 16 confirmed entries map to seven specification items, three phases and seven tasks. The test plan includes 24 scenarios. The existing Swift bridge requires a newer macOS SDK than the local build host supplies. T06 used a compatible isolated Dev build whose identity was verified before T07. See [issues](issues.md).

## Repairs and Significant Events

<a id="event-1"></a>

### Event 1 — First isolated build

T01 through T05 first appeared in 1772be0e. The change covers the numbered command, identity claim, local client, status projection and pending-answer exclusion. Formatting, staged public hygiene and comment checks passed. The first Fork run 50651587365 stopped on host load before compilation. The subsequent Fork run 50652349042 reported high load, limited compilation concurrency and passed Dev installation and smoke checks. Its test job found an invalid module import in the new tests. The runtime is compiled under the name `server_impl`. The correction in [event 3](#event-3) uses the same inherited test helper as the existing inbound tests.

<a id="event-2"></a>

### Event 2 — Verify attribution timing separately

On macOS with a dedicated Codex CLI 0.179.0 profile and tmux, the original terminal displayed the follow-up and recalled the previous word. Two immediate reads after an accepted submission returned the previous turn. A server-side file watch did not supply a usable event in the trial. A local file-change trial showed the old turn, two observations without items, then a matching user item after about 1.1 seconds. This diagnostic used no Feishu command and cannot establish live acceptance. The first approved design used file changes to trigger history reads. [Event 8](#event-8) explains why the final [D3](design.md#d3-correlate-before-reporting-a-start) supersedes this approach. The original long worktree path failed the macOS socket bind check. A private short-path verification checkout has the same source fingerprint and an isolated logged-in test profile.

<a id="event-3"></a>

### Event 3 — Verify writes while the file remains open

Commit 682b85c1 corrected the fixture import and used file change notifications to trigger a new history read. The test branch pinned that revision in 42b1bc86. Run 50654759917 passed installation but exposed a Rust lifetime error in the scripted asynchronous test server. Commit cd912888 uses a typed queue for that fixture. The Dev bot recognized the test recipient and connected as the sole enabled channel. The old test daemon was stopped before any continuity measurement.

An isolated macOS probe of the same FSEvents flags received a write followed by close in about 3 ms. With a long-lived writer, an append and flush produced no immediate signal. The event arrived about 38 seconds later when a second writer appended and closed. A kqueue watch on the same file received both writes while the writer was still open. These timings are diagnostic observations, not deadlines for tests. The next change shared the existing macOS event wrapper without altering its Cursor behavior. The [later confirmation design](#event-8) removed this dependency.

<a id="event-4"></a>

### Event 4 — Retain the verified build boundary

Run 50655717834 passed installation and the full native suite for cd912888, with 5,503 main test passes, 15 main tests ignored, 15 library passes and clean all-target Clippy. This result precedes the change of notification backend.

Commit 4c8e3b61 moves the unchanged event wrapper to the crate root, adds a test with two appends while the writer stays open and treats a first user input following autonomous work as insufficient proof of a start. Run 50657367438 pins that commit on the isolated Fork branch. The frontend suite passed all 5,129 tests. Script tests passed 401 with 25 skipped. The arm64 Dev installer and three smoke checks passed on SDK 26.5. Hosted machines reported high load and ran with limited compilation concurrency.

<a id="event-5"></a>

### Event 5 — Complete isolated verification

Run 50657367438 completed all three jobs for the same Git tree. The main Rust test binary passed 5,504 tests with 15 ignored. The library passed 15 tests. Nested child test reports are not counted twice. All-target Clippy with warnings denied passed. This includes the open-writer regression, synthetic late and stale evidence, sender restriction, replay, working delivery, pending questions and history turnover. See the [task coverage](tasks.md#coverage).

Verified archive digest, CI and feature commits, Git tree, SDK, source fingerprint, binary fingerprint, arm64 signature and Dev target before activation. Feature commit `4c8e3b6171df07b6777152d01b5c78218c9af3a2`, tree `43fb0fe126ea5b2b48be12e15b0a27c9d8b2b3af`, source SHA-256 `111856c8c75886de74ce6dd1317134bc09e2b2d6c1f4a306ff31716ef8ee0cde`, binary SHA-256 `66a918670d4f0d7c20881ca27d1d47c39aa54d2df7c36880bf1c475956d661b7`. Local Dev status confirmed the build and test-channel-only delivery. The feature diff excludes CI configuration, repository instructions, CodexSpec and test profiles. Formatting, public hygiene and comment checks passed.

The Dev preparer found the installed CLI with a clean shell initialization directory. The CLI declined a writable source directory under its effective permissions. The interactive tests omit that optional directory and work entirely inside the isolated neutral test workspace with default permissions. The only enabled Dev channel is the separate Feishu test bot.

<a id="event-6"></a>

### Event 6 — Separate receipt reliability from command submission

[Real verification](live-results.md) found a missing start receipt after more than one hour of inactivity. The ordinary text sender made a single delivery attempt, discarded its result at the call site and kept only the latest channel health. The successful later interjection cleared that state. There is no proof of a particular remote or network failure. The operator approved one UUID-protected retry of an idle outcome notification on a temporary failure and sanitized diagnostics. No resubmission of a user instruction is allowed. The affected verification tasks were reopened for both terminal types.

<a id="event-7"></a>

### Event 7 — Verify the revised receipt sender

Commit `1c3cd3a3a769b7df6962e759520f632ff541f414` separates idle results from the generic text response. Only a notification can be retried. The sender uses the existing Feishu transient-error policy with one stable UUID and a bounded second attempt. It records the outcome, delivery category and elapsed time without a prompt, identifier or API error text.

Run 50669035320 passed all three macOS jobs on the Fork. The Rust main test binary passed 5,509 tests, with 15 ignored. Library tests passed 15. All-target Clippy, 5,129 frontend tests and 401 script tests passed, with 25 script skips. The five additional HTTP fixture and redaction checks covered protected delivery, terminal failures and ordinary single-attempt text. The installation runner reported high load and limited concurrency. The installation script, signing and three smoke checks passed on SDK 26.5.

Verified CI commit `264fa61f4c58b117ed92f21f3bae64435972bc61`, source tree `9ca220c55c28b330c04c39922bb182d66d2ddb15`, archive SHA-256 `42afed4ac297f352c912537767bbf79a70a190794dd4b98c618d8e3aeeafda11`, source SHA-256 `925fe009b1dcf42494cfc34d71dc84da550ed6fd80fbf132df7b697c965f42b0`, binary SHA-256 `0790bccba30ec744724d52edce67c6030c1c781c3c8635ab22e32f5bf955ea45`, local signature, architecture and Dev target. The previous test client still waited on its final card after the operator reported ending it. That test-only turn was interrupted before shutdown. No time from that run counts toward the new measurement.

<a id="event-8"></a>

### Event 8 — Separate input confirmation from file events

The [second exercise](live-results.md#second-full-exercise-on-1c3cd3a3) yielded two accepted Feishu notifications reporting uncertainty. In a diagnostic with subsequent local inputs, the first file event exposed the previous turn. Later events exposed the new turn with empty items. Full matching user items appeared on the sixth and seventh event reads at 2.35 and 3.48 seconds. Both were visible at four seconds. An additional empty snapshot query in one diagnostic gave no evidence of earlier input visibility. No exact cause can be inferred for the two earlier remote submissions. Machine health reported high load and memory pressure, with a separate Dev status request exceeding five seconds.

The operator approved a single provisional receipt on acknowledgment and a fixed series of at most ten read-only checks ending at twenty seconds. This replaces file monitoring, keeps one input submission and leaves working interjections intact. See [D3](design.md#d3-correlate-before-reporting-a-start). The operator also authorized local-only desktop handling of synthetic Dev conversation cards. Real numbered chat commands and receipt inspection remain with the operator.

<a id="event-9"></a>

### Event 9 — Bound verification independently from the channel listener

Commit f358e52c moved post-acknowledgment reads and ordered receipt delivery off the serialized inbound listener. The confirmation retains a thread-scoped connection and identifiers. It cannot resubmit text. Run 50750941756 initially received no runners. A rerun reported a compiler error for the generic asynchronous reader in the spawned task. Runner diagnostics reported high load. Commit 9d8b2d8b gives the shared test and production reader interface an explicit thread-safe future bound. Both old local follow-up inputs were recorded. The old test clients were interrupted while waiting for their final synthetic questions and closed after confirming zero active Dev requests. No acceptance credit is given for cancelling a test question.

<a id="event-10"></a>

### Event 10 — Verify the bounded confirmation build

Run 50768592082 used CI commit `53f561251f41df670f97d69fd7f5c2fe742a585b` and feature commit `9d8b2d8bf28a711dae10f7ce49cd98a94f01f6b4`, tree `6e9c60ae10f9a51f5d6ebd9834dafe219280256d`. The native suite passed 5,509 main tests with 15 ignored, 15 library tests and all-target Clippy. The new cases exercised all ten slots, skipped slots, late confirmation, loss of evidence and distinct notices. The installation job passed on attempt 5, including the installer, signing and smoke checks on SDK 26.5. The aggregate result was unsuccessful because the frontend job did not obtain a runner in seven attempts. The operator authorized the alternate standard arm64 runner with a 26.x SDK for the same complete suite.

The local Dev instance verified the archive SHA-256 `5bbbfdbd46b572081efc7f8213584f609ede2dacf8886a31b3ad810fbf77b2a8`, source fingerprint `c37e38385e0247a78b56604ebc965c813d234fbb71f74b8f321dca328eb920d9`, binary fingerprint `b456634665b380d4e25f4fcf4a4bd5b29a6462466dbfade4a02da1f301c10968`, architecture, signature and target. The only configured IM channel was the Dev Feishu bot. Test closeout cards used local-only delivery. The operator handled them because desktop automation could not access those windows.

<a id="event-11"></a>

### Event 11 — Establish the complete arm64 baseline and real acceptance

Attempt 8 (run 50768592082) obtained the outstanding macOS 26 arm64 frontend runner. The exact source from event 10 passed all three jobs. The frontend build, all 5,129 tests in 322 files and 401 script tests passed with 25 script skips. All 10 changed Rust files passed formatting and the feature diff check. The native, library and Clippy results and the verified installer from [event 10](#event-10) apply to that same tree. The [third Mac exercise](live-results.md#third-full-exercise-on-9d8b2d8b) verified both original terminals, including more than an hour of idle time for each, one remote input and turn, ordered receipts, code-word recall and subsequent local input. All seven tasks have evidence.

The macOS 15 arm64 fallback (run 50792358307) obtained only the installation runner. The operator authorized the Intel frontend supplement (run 50808150051) while preferring arm64. Its first frontend step was cancelled during tests. These supplemental jobs have no effect on the tested program or feature branch.

<a id="event-12"></a>

### Event 12 — Round 1 — complete FAIL

[Review 1](review-code.md#round-1) covers [F-001](review-code.md#round-1-f-001), [F-002](review-code.md#round-1-f-002), [F-003](review-code.md#round-1-f-003), [F-004](review-code.md#round-1-f-004), [F-005](review-code.md#round-1-f-005), [F-006](review-code.md#round-1-f-006), [F-007](review-code.md#round-1-f-007), [F-008](review-code.md#round-1-f-008), [F-009](review-code.md#round-1-f-009). Independent source tracing confirmed both authorization and target identity errors, profile selection, working-state drift, Desktop interception, list rendering, inconsistent snapshots, malformed evidence and receipt classification. The first reproductions and subsequent verification appear in [events 13](#event-13) through [16](#event-16). The operator confirmed enabled System roots, strict Dev isolation, multiple numbered status cards with page-specific text fallback, and live idle checks for stale working records in both Feishu commands. The second Intel attempt was also cancelled. No supplemental runner supplied the green arm64 baseline.

<a id="event-13"></a>

### Event 13 — Reproduce and repair the first review findings

[Round 1](review-code.md#round-1) covered the state before repairs. Fork run 50846558132 on 8aafb635 preserved the routing decisions and added test seams. The macOS arm64 native test job reported all twelve new failures, 5,509 main tests passing, 15 ignored and 15 library tests passing. The failed native test command stopped that job before Clippy. The first repair commit was 37e47d4a.

- [F-001](review-code.md#round-1-f-001) reproduced both an unassigned number later acquired by a CLI and a non-CLI registration followed by reassignment. The authorized numbered event now reserves its ID before any target lookup.
- [F-002](review-code.md#round-1-f-002) and [F-003](review-code.md#round-1-f-003) returned a default directory for legacy Dev and omitted extra roots for System. Check the instance boundary first, accept only prepared native bindings in Dev and resolve ownership across the default and enabled System profiles. Both commands reject conflicting live ownership. Fake services cover the sole extra owner, duplicate IDs and unreadable ownership evidence.
- [F-004](review-code.md#round-1-f-004) left a verifiably idle record marked working. The projection and direct command now check completed turn state on the live service. A scripted local service receives one original submission for a stale working registration. Working, pending and replay checks remain separate. [F-005](review-code.md#round-1-f-005) confirmed that an IPC marker alone misses queue-capable Desktop. Consult the existing queue predicate before claiming CLI delivery.
- [F-006](review-code.md#round-1-f-006) exposed only 20 of 41 records. Split final options by the existing card limit and register each page separately. A loopback test rejects the middle card to check the page-specific text fallback and remaining button identities. [F-007](review-code.md#round-1-f-007) reproduced expiry during a lookup. Capture ordinary and retired records under one lock, release it before server reads and use the same snapshot for both halves of the view.
- [F-008](review-code.md#round-1-f-008) credited a second read after malformed data in three cases. Stop immediately on invalid structure or duplicate matching identity. [F-009](review-code.md#round-1-f-009) issued three requests including authentication instead of two on a plain-text rate limit. Respect explicit client refusals while retaining the existing known transient API error and same-notification UUID.

The [agreed behavior](requirements.md#confirmation-log) is reflected in [design](design.md), [specification](spec.md), [plan](plan.md) and [tasks](tasks.md).

<a id="event-14"></a>

### Event 14 — Distinguish a local start from a refusal

While the first repair build (run 50852941759) was queued, checking the other transition in [F-004](review-code.md#round-1-f-004) exposed a regression. If the original registration became working after preflight but before the write, the guard discarded the reason for refusing to start. A direct rustc test of the extracted decision returned Rejected instead of Working. Commit 9a915df3 passes the specific pre-write outcome through the guard. The same test passed and the scripted server checks that neither guard outcome writes an input. An actual server refusal or unknown result cannot trigger a second attempt. All three earlier jobs were cancelled. Only the revised source can qualify for the next full review.

<a id="event-15"></a>

### Event 15 — Verify the Mac build and regression suite

Fork run 50855262195 checks commit `9a915df3febb6f1287e7bbcc1aba790d7a7b3ee6`, tree `400fe0379955519cf3b3bac3c458c421ff6b0f45`, using CI-only commit `2b7a188a13ec561ac21823e733e6e29b2ceea1f2`. The only CI delta is the pinned workflow. macOS SDK 26.5 arm64 installation and smoke checks passed on attempt 1. Archive SHA-256 `cce0c0533ac86242a9fbeb3f4c1144e32b2480c59941ca11935add04fcfaf213`, source fingerprint `6fee213a7d2cf5657d719fc1ee0488b6c9c938722983d85e206dd5400be3807b` and binary fingerprint `6d2d4351ba810208089f5240686a1c231f4495fd401eb80101429bf94cfd6b0d` matched. The separate Dev checkout verified the signature, target, architecture and build record. Only the isolated Feishu channel was configured.

The original disposable working directory had disappeared. The existing isolated profile index was saved privately. The standard profile preparer created a new empty repository for the same isolated client installation. The resumed CLI selected that directory for this run. No System installation or System authentication was used.

Native tests on attempt 3 (run 50855262195, job 157026431341) passed 5,532 main tests with 15 ignored, all 15 library tests and all-target Clippy with warnings denied. The runner reported high load and limited build parallelism to two. All 12 failed cases from [event 13](#event-13) now pass. Additional positive controls cover the first enabled owner, stale working delivery, late transition before the write, page-specific fallback, valid delayed evidence and transient receipt recovery.

<a id="event-16"></a>

### Event 16 — Complete the arm64 baseline and repeat live acceptance

Attempt 8 of the same run 50855262195 finished successfully. The frontend job (run 50855262195, job 157079056891) checked out the exact commit and tree from [event 15](#event-15) and verified SDK 26.5 on arm64. The frontend build and all 5,129 tests in 322 files passed. The script suite passed 401 tests with 25 skipped and zero failures. Earlier jobs without an assigned runner and both attempts on the alternate macOS 15 image (run 50884806330) provided no frontend test results.

In the [fourth exercise](live-results.md#fourth-full-exercise-on-9a915df3), the real Feishu status query left history unchanged after more than an hour of actual inactivity in both terminals. Each remote message produced one input, one new turn, ordered notices, progress and correct recall. Each original terminal then accepted another local input. Dev clients and services were stopped. All seven tasks and 24 scenarios have evidence. The document cross-check aligned the exercise dates, the View action on each status card and the coverage mapping for the isolated compatibility checks.

<a id="event-17"></a>

### Event 17 — Round 2 — incremental FAIL

[Review 2](review-code.md#round-2) covers [F-001](review-code.md#round-2-f-001), [F-002](review-code.md#round-2-f-002), [F-003](review-code.md#round-2-f-003), [F-004](review-code.md#round-2-f-004), [F-005](review-code.md#round-2-f-005). Both reviewers examined all ten files afresh. Five obligations from [round 1](review-code.md#round-1) were verified. O1-003, O1-004, O1-006 and O1-008 remain open with five additional checks. Incomplete profile enumeration differs from ignoring extras outright. Working fallback after a known unload differs from skipping the original idle check. Evicting sibling callbacks differs from truncating the rendered list. Invalid turn status is another instance of incomplete confirmation validation. Automatic idle exit affects the whole request lifetime.

The operator approved protecting all pages in the current response even beyond the soft limit, refusing a lost idle session until new work is observed, preserving ordinary working interjections and counting active Feishu requests through final delivery in the existing idle-exit decision. See the [confirmed rules](requirements.md#confirmation-log).

<a id="event-18"></a>

### Event 18 — Reproduce and repair the second review findings

The regression job (run 50949360429, job 157284646282) used commit 103f8ab1 on standard macOS 15 arm64 with SDK 26.2. Fourteen checks failed. The remaining 5,533 main tests and 15 library tests passed, with 15 ignored. The independent macOS 26 run did not obtain a runner in its first two attempts. The new tests exercised the production decisions through temporary directories, local sockets, a controlled clock and in-memory picker records. Clippy did not run after the test failure. The repair revision is e8328876.

- [F-001](review-code.md#round-2-f-001) exposed four cases of incomplete System enumeration. Use a fallible delivery-specific read at initial lookup and immediately before submission. Missing or disabled roots, invalid store data, directory metadata errors, isolated Dev profiles and a configuration error at the last check have separate controls. Other profile consumers retain their existing behavior.
- [F-002](review-code.md#round-2-f-002) produced three failures. Bind the observed idle state to the working registration that the service contradicted. A new working signal invalidates its observation, including signals during a status query in the same second. Distinguish explicit unloading from absence on an unrelated shared server. Keep interjections available to an independent working CLI.
- [F-003](review-code.md#round-2-f-003) lost callbacks with 19 compose cards and 21 sessions, and with 401 sessions alone. Retain all successful pages of the latest Feishu status response under one group ID, alongside outstanding inputs. Tests cover actual button identities, other cards, the next response, expiry and other channels.
- [F-004](review-code.md#round-2-f-004) failed four turn and item checks. The same underlying omission as [the original validation finding](review-code.md#round-1-f-008) reached other fields. Share status and nonblank identity checks across preflight, acknowledgement and confirmation. Validate malformed and delayed data separately.
- [F-005](review-code.md#round-2-f-005) let a pending status reply exit. Count active queries, numbered inputs and detached notifications in the daemon's automatic exit decision. Protect the handover to a detached task before spawning it. Release activity on completion, error or cancellation. Test passive listening, unrelated commands, normal expiry and explicit drain separately.

<a id="event-19"></a>

### Event 19 — Verify e8328876 on Apple Silicon

Fork run 50951896039 (attempt 8) succeeded on SDK 26.5. The CI change 4778feb0b70bcaed5d864c218333c161ed2d9c81 differs only in the workflow and checks out e832887600c0b626c6cd325a361b3b92f0e21859, tree 42643f53831cf74c24dc97357b7dc9c4bf3b6505. The frontend job (run 50951896039, job 157293070036) passed the build and 5,129 tests across 322 files, with 401 script tests passing, 25 skipped and none failing. The Rust job (run 50951896039, job 157317031128) passed 5,554 main tests with 15 ignored, all 15 library tests and Clippy for all targets with warnings denied. All 14 regressions in [event 18](#event-18) passed.

The Dev installation (run 50951896039, job 157348848939) passed signing and all three smoke checks. The machine reported high load during native testing and installation. Parallelism was limited to two. Unassigned jobs were rescheduled. The alternate macOS 15 run 50953650547 passed installation but did not obtain a native test runner and ended cancelled overall. The complete SDK 26.5 run supplied the tested executable. These are Fork checks only.

The separate Mac Dev worktree verified the archive SHA-256 0e1787ac63c49dbd287ec2ffba3a4ff3a8bebff42c86678b1b69b454b9aa79a2, source fingerprint f78ffff6e7699f865b4832f6f5293eeb2b279f46f89d62047d909a23a1afbf83 and binary fingerprint 4712954074e17ac694bbfb4f8d270554d8b7d77dc06e1bde766c688c14fdd969. Architecture, signature and Dev installation target matched. Only the dedicated Feishu bot was active. Local test cards used the Dev popup with relay disabled.

<a id="event-20"></a>

### Event 20 — Recheck both original terminals on e8328876

The [fifth real exercise](live-results.md#fifth-full-exercise-on-e8328876) passed all three terminal scenarios. The status query left both histories unchanged. After more than an hour of inactivity, each Feishu command started exactly one turn on its original thread. Both terminals retained context, showed progress and accepted direct input. The isolated services were stopped with no open requests.

<a id="event-21"></a>

### Event 21 — Round 3 — incremental FAIL

[Review 3](review-code.md#round-3) covers [F-001](review-code.md#round-3-f-001), [F-002](review-code.md#round-3-f-002), [F-003](review-code.md#round-3-f-003). The [second review](review-code.md#round-2) repairs passed the [arm64 checks](#event-19) and [real acceptance](#event-20). The reviewers verified six incoming obligations. Three further cases affect the remaining obligations. Explicit unloading and a refused final permission check lose evidence across two messages. The read notification created later on queue consumption can outlive the daemon. A card lacking a usable message ID bypasses the fallback for its page. These cases differ from single-command handling, the initial request guard and capacity-based picker eviction. Both reviewers traced the first two. Coordinator inspection confirmed the three cases. No changes to the confirmed behavior are required.

<a id="event-22"></a>

### Event 22 — Check evidence across messages and callbacks

The macOS 26 regression run 50994898170 (job 157468731174) on 343e1f1b, SDK 26.5, reported seven failing assertions, 5,553 passing main tests, 15 ignored and 15 library tests passed. The runner reported high load and limited build parallelism to two. The first four attempts did not receive a runner. The fifth received a machine after about ten minutes and ran through the test suite. Clippy did not run after the failing tests. Commit d045c6af addresses the following cases.

- [F-001](review-code.md#round-3-f-001) exposed five failures. Both explicit unload sequences left two queued messages. A refused final profile check left one. A delayed same-turn report discarded earlier evidence. An older query could replace newer work. Returning separate idle, working and unloaded observations preserves evidence independently of the final permission check. The registration invalidates old observations when new work starts. Tool-display updates no longer discard this information. A separate local Rust check of the registry methods reproduced the reverse ordering, where an old working response could erase newer evidence of unloading. Numbering overlapping checks before I/O fixed both orderings. The reverse ordering is included in the integrated tests.
- [F-002](review-code.md#round-3-f-002) reproduced a daemon eligible for idle exit immediately after the hook consumed the queue. A detached read notification now holds its own activity guard before spawning. The waiting queue holds no guard. The regression uses a hook connection and a loopback Feishu server and compares an unrelated mobile source.
- [F-003](review-code.md#round-3-f-003) reproduced three interactive sends without the expected second-page text. A macOS Feishu status card needs a nonblank callback ID before registration. Tests share the partial-failure assertions across a refusal and missing, null, empty, whitespace and numeric IDs.

The working-session checks establish when a pending receipt is generated and when consumption schedules the read notification. They cannot guarantee the relative network arrival times of independent HTTP requests. The same transmission pattern exists in the baseline.

<a id="event-23"></a>

### Event 23 — Verify d045c6af on Apple Silicon

Fork run 51010606373 (attempt 6) passed all three jobs on macOS 26 arm64 with SDK 26.5. The CI commit 0fc742246a6de7874ff7f0fbacf0c17d7f69e370 differs from the feature commit only in the test workflow. It checks out d045c6af28204ddb42b93aea22cc892bf8744b60 and checks the tree b94109d2492f1594ce26d997f9969bed801f1240.

- The native job (run 51010606373, job 157517550754) passed 5,561 main tests, with 15 ignored, and all 15 library tests. The seven failing cases in [event 22](#event-22) and both completion orders passed. All-target Clippy passed with warnings denied.
- The frontend job (run 51010606373, job 157543814238) passed the build, 5,129 tests across 322 files and 401 script checks with 25 skipped. No tests failed.
- The Dev installation (run 51010606373, job 157495305051) passed installation, signature verification and three smoke checks. The runner reported high load and limited concurrent build jobs to two. The Mac Dev checkout verified the archive digest 6bb18a91b10e22fdee11857fe987d386d26655c8ac3daef4b69b0f6f3ec1086b, source fingerprint a20693c81af802bca52b195657ca0a73563658feb782b4393dc258c767e0a397 and binary fingerprint 276198ad204c50a2743ba43a85f22690a1bee92987abb0347525994178b9c821. The installed ARM executable, signature and Dev target matched.

GitHub cancelled jobs with no assigned runner during the capacity shortage. Re-running those jobs preserved completed results. Both alternate macOS 15 runs, regression (run 50995058414) and verification (run 51011187164), ended without an assigned runner. They supply no test results. All workflow results above belong to the Fork.

<a id="event-24"></a>

### Event 24 — Verify both original terminals on d045c6af

The [sixth live exercise](live-results.md#sixth-full-exercise-on-d045c6af) passed S7.1, S7.2 and S7.3 with the [verified build](#event-23). Both sessions were idle for more than an hour. Listing preserved the two histories. Each remote input started exactly one attributable turn, with a provisional receipt followed by a verified start. Both terminals displayed progress and recalled the correct prior word. Local input in each original terminal succeeded. The isolated services stopped after both sessions returned to idle.

<a id="event-25"></a>

### Event 25 — Round 4 — incremental FAIL

[Review 4](review-code.md#round-4) covers [F-001](review-code.md#round-4-f-001), [F-002](review-code.md#round-4-f-002). The [round 3](review-code.md#round-3) repairs passed [the full arm64 checks](#event-23) and [live acceptance](#event-24). Both independent readers verified the callback and activity cases. They each traced a card query running alongside a text command. The new ordering introduced in d045c6af assigns positions before service discovery and publishes only at the end of an entire batch. The individual thread read can occur on either side of a concurrent command. Separately, the initial registration can override a completed preflight even with a single sender. The coordinator confirmed the paths through the separate card and text tasks and the queue write. The sequential unload and refusal cases now pass. O3-001 and O2-002 remain open for these distinct interleavings. The prior work on missing evidence did not address the time at which individual reads take effect. Neither finding requires a change to the confirmed behavior.

<a id="event-26"></a>

### Event 26 — Order observations at each thread read

The macOS 26 (run 51048264710) and macOS 15 (run 51054480831) regression jobs for f9d6094f ended without a runner. A local offline Rust harness exercised the actual Unix WebSocket client, registry check methods, status and dispatch logic, with substitutes for the outer daemon, configuration, notification transport and queue. It included the code under review directly from each working tree. The host reported memory and CPU pressure. Each local build waited for the health warning to fall below level 2 and used one build job.

- [F-001](review-code.md#round-4-f-001) reproduced an extra queued input in three cases. The fixture paused a sibling read before and after the target's unload, then paused service enumeration for a direct command. Each interleaving used a barrier on the local socket. The controller now numbers the check immediately before reading that thread, publishes a definitive result before inspecting the next thread and rechecks an early idle row before display.
- [F-002](review-code.md#round-4-f-002) reproduced one pending message when a work report arrived during profile resolution and the service subsequently confirmed a completed turn. The routing decision now uses the registration observed at preflight. A new work event during the check still selects the normal interjection route.

The first run passed 32 tests and failed the four new cases. After correcting those decisions, all 36 passed. Two positive controls for fresh work and a changed row before display also passed. Two more checks then reproduced an imprecise refusal when a newer observation proved unload and an extra queue entry after the original fallback decision. The latter check exercised the production append site with a counting queue. The fix preserves the known reason and holds the work record stable only across the final in-memory enqueue. Persistence and broadcasting happen after unlocking.

All 40 isolated checks passed with the changes in 4ce94e51. Clippy identified a unit return value in the temporary activity stub. The stub was updated to return an optional handle and the isolated Clippy check passed. Full application verification and live continuity require independent checks on the actual binary.

<a id="event-27"></a>

### Event 27 — Verify 4ce94e51 on Apple Silicon

Both Fork workflows verified commit 4ce94e51d3245ad5197fbba97a9dd62708e89430 and tree a2c7751270c256627fc9479e1d374fa2ce0dacff before building. The CI commits 07e10eec17d472a72869074025dfae3cc16ed85c (macOS 15, SDK 26.2) and a55274c479898bc6fd401efd59b385124a42d9a1 (macOS 26, SDK 26.5) differ from that source only in the test workflow.

- The macOS 15 installation (run 51070890916, job 157690882129) and macOS 26 installation (run 51070772840, job 157737660189) passed the Dev installer, signature verification and three smoke checks. High load limited build concurrency to two. The isolated Mac Dev installation used the macOS 15 artifact. It matched archive digest 4b50eedaad5ff6a2ab74ab1022ff1f003a262b9de01a784cb5fa265683882229, source fingerprint 3dbb24639b7f1d7bb1d7f27832351992e6e805c077422b0c5088446b4bbb031c and binary fingerprint 50fb85570f9152ca1b7f61fa66a167c051d41d70580ffd46e50e06ac877be9ee. The signature, ARM executable and Dev target matched.
- The macOS 15 native job (run 51070890916, job 157774454238) passed 5,569 main tests and 15 library tests, with 15 main tests ignored. The per-thread and queue regressions in [event 26](#event-26) passed in the application suite. The first machine check reported high load and limited concurrency to two. The second check was healthy. All-target Clippy passed with warnings denied.
- The macOS 26 frontend job (run 51070772840, job 157849740525) passed the build, 5,129 tests in 322 files and 401 script tests with 25 skipped. No test failed.

The macOS 15 run 51070890916 (attempt 8) passed. The macOS 26 run 51070772840 (attempt 14) is marked failed because GitHub cancelled its duplicate native job without a runner or a single step. GitHub reported constrained macOS arm64 capacity. Only the completed native suite on SDK 26.2 counts toward verification. These are Fork results. No upstream workflow was requested.

<a id="event-28"></a>

### Event 28 — Verify both original terminals on 4ce94e51

The [seventh live exercise](live-results.md#seventh-full-exercise-on-4ce94e51) passed S7.1, S7.2 and S7.3 on the [verified Dev build](#event-27). Each session passed an hour of actual inactivity, read-only status, one attributable remote turn with both receipts, automatic progress, separate recall and one local follow-up. A local status probe timed out while both remote turns were in progress. The same daemon remained running and both threads returned to idle with complete histories. The specification now cross-references DEC-001 and REQ-005 in both directions for the already confirmed working-session rule. All 16 confirmed entries and seven requirements map in both directions.

<a id="event-29"></a>

### Event 29 — Round 5 — incremental FAIL

[Review 5](review-code.md#round-5) covers [F-001](review-code.md#round-5-f-001), [F-002](review-code.md#round-5-f-002). The [round 4](review-code.md#round-4) repairs passed [the arm64 checks](#event-27) and [live acceptance](#event-28). The original before-read and during-read work controls now give the required dispatch outcomes. A check for a retired target still has no identity, so an overlapping card lookup cannot stop a known invalid write. Separately, both readers found that a pending request suppresses service evidence during a status query. The coordinator traced the separate listener and card tasks, registration of a confirmation before disconnect cleanup, and the final write and append sites. These are distinct from ordering reads of working sessions. Neither the retired write path nor the in-flight wait filter had a prior targeted repair. O4-002 closed. O4-001, O3-001 and O2-002 remain open with both new checks. The confirmed requirements already cover both cases.

<a id="event-30"></a>

### Event 30 — Preserve service observations across retirement and pending questions

Commit 8d432547 added controls for [the retired write](review-code.md#round-5-f-001), the related status display and [the pending request](review-code.md#round-5-f-002). A single-job offline Rust run used the application socket client and dispatch functions, with local substitutes for the registry containers, pending requests, queue and notification transport. It passed 40 tests and failed the four new cases. The socket fixture received an unexpected write after a newer unload. A retired row still appeared idle after new work. A pending request overlapping an unload or a completed turn produced one queued message in each case.

Commit 8e8f6f0f gives every registered CLI candidate an ordered check. The registry preserves the result through expiry and trimming. A new work report invalidates prior checks, even if a later check happens to agree with an older reply. Display and submission use the current observation. A pending question prevents idle display without losing the service response. The isolated run passed all 45 tests including a positive control for a genuine input after expiry. Isolated Clippy also passed with warnings denied. The full registry lifecycle across trimming is covered separately by the native suite.

<a id="event-31"></a>

### Event 31 — Verify 8e8f6f0f on Apple Silicon

The Fork workflows checked out commit 8e8f6f0f12165b72b8a8b7ad6ce9330fd210b214 and verified tree a8316691f79fd6db3383dab663b409ecd59c3bd0 before building. The two CI commits 7f120795fe5387eb69831dfd9f62c37c5ec2d276 (macOS 15, SDK 26.2) and 38f4706cbd55c99fb03a3bfaabac758a15e8a13f (macOS 26, SDK 26.5) differ from the tested source only in the workflow.

- The macOS 15 installation (run 51127979101, job 157902410337) passed the Dev installer, strict signature verification and three smoke checks on attempt 2. A high-load warning limited compilation to two jobs. The isolated Mac Dev installation matched archive SHA-256 4c90829218534167e28ce611d334b27b4b03050ca5f8ee65d8e37b59fbe8faae, source fingerprint 6e371c81efd3ab81ccc8bf46e9c34352ab247645a83e39c946a439649066dcda and binary fingerprint ef8110223c1854e5413c7f75f52ca023353b2347bc1614a644b4936694972851. The installed architecture, signature and Dev target matched.
- The macOS 26 native job (run 51127895996, job 157914189432) passed 5,574 main and 15 library tests on attempt 3, with 15 main tests ignored. This included the five new cases in [event 30](#event-30) and the registry expiry, trimming and revival test. The first machine check limited compilation to two jobs. The second check reported reduced pressure. All-target Clippy passed with warnings denied.
- The macOS 26 frontend job (run 51127895996, job 158529471351) passed on attempt 30 after the live exercise. The build succeeded, 5,129 tests in 322 files passed and 401 script tests passed with 25 skipped.

All three required jobs passed on the same verified source. GitHub reported limited macOS arm64 capacity. The macOS 15 run 51127979101 (attempt 4) shows failure with its duplicate native job cancelled. The macOS 26 run 51127895996 (attempt 30) shows cancelled with its duplicate install job cancelled. Neither cancelled job acquired a runner or executed a step. No upstream run was requested.

<a id="event-32"></a>

### Event 32 — Verify both original terminals on 8e8f6f0f

The [eighth live exercise](live-results.md#eighth-full-exercise-on-8e8f6f0f) passed S7.1, S7.2 and S7.3 on the [verified Dev build](#event-31). The first two commands failed before submission under high load. Each received an unavailable-service result and neither changed a thread. After read-only checks recovered, new commands to the same windows each started one turn after more than seven hours of inactivity. Ordered receipts, distinct recall, automatic progress and subsequent local typing matched both original threads. AskHuman restarted after remote completion during the local follow-ups. Numbers changed across that restart as permitted. Both Codex histories remained intact.

<a id="event-33"></a>

### Event 33 — Round 6 — incremental FAIL

[Review 6](review-code.md#round-6) follows the [native and frontend checks](#event-31) and [live exercise](#event-32). All five incoming checks closed. Ordered reads now survive trimming, and a same-generation pending request no longer suppresses an observation. Two independent readers identified three distinct boundaries.

- [F-001](review-code.md#round-6-f-001) concerns the interval after matching idle metadata but before a completed preflight. The earlier checks covered explicit unload and loss after successful preflight. The isolated socket fixture disconnected on the latest-turn request. The production dispatch function added one message to the counting queue instead of zero.
- [F-002](review-code.md#round-6-f-002) concerns a previously unavailable idle target that transitions into the working queue during dispatch. The coordinator traced publication of the queue and receipt channel before a separate hook or answer drain sends the read notification. Activity tracking protects lifetime but imposes no send order. Earlier receipt tests covered sequential consumption and lifecycle.
- [F-003](review-code.md#round-6-f-003) concerns an end event during a check. Turn and session endings discard the check even though the registered terminal can still have a loaded, available thread. Earlier retirement tests exercised ordinary expiry or closing before preflight.

All three affect confirmed behavior. The scope remains limited to original-thread continuation, refusal on known pre-send failure and the required working receipt sequence.

<a id="event-34"></a>

### Event 34 — Check the boundaries before starting another Fork run

The operator confirmed that a matching idle reply blocks the stale working route even if the previous turn cannot be read. Independent preliminary checks ran before the next build. They covered the three [round 6 findings](#event-33), delayed tool reports, concurrent card actions and overlapping receipt batches.

- [F-001](review-code.md#round-6-f-001). Both lookup and dispatch publish an unverified state before waiting for history. A failed or incomplete read leaves the old working report ineligible for delivery. Ambiguous ownership also blocks an older check. A verified idle projection omits stale tool display data.
- [F-002](review-code.md#round-6-f-002). Explicit queued delivery registers a pending notification with the append. Hook and answer consumers capture the relevant notifications at dequeue. The read notice waits for those sends to end. A later append during the IPC write belongs to a separate batch. Failure and cancellation release dependants. The old ordering produced an early read and the first fix made a read wait for a later append. A delayed tool hook could also take the current turn's message before the registry rejected its report. Identified Codex polls now require acceptance and recheck the current turn under the registry lock when taking the batch. The IPC write occurs after unlocking.
- [F-003](review-code.md#round-6-f-003). End events preserve the check. A genuine work signal invalidates it. The registry keeps the recent closed turn IDs through history trimming and remembers completed IDs learned during inspection, even for an anonymous registration. A status detail lookup runs independently after the Feishu card acknowledgment and retains its activity guard.

Commit 0cc1b000 contains the repairs. The socket, dispatch and registry probes first reproduced ten failures alongside 45 passing tests, then reproduced two further failures involving a trimmed registration and a completed turn without a matching local ID. The final run passed 57 tests and strict Clippy. The isolated ordering and IPC checks passed eight tests and strict Clippy after reproducing the late read and stale poll. The card scheduling probe reproduced head-of-line blocking and passed two checks after the repair. These probes use extracted code with substitute outer state. They supplement full native validation. Staged formatting, whitespace, English comment and public hygiene checks passed.

<a id="event-35"></a>

### Event 35 — Verify 0cc1b000 on Apple Silicon

The two Fork CI commits, ceb35b2b0dc9919e579c9ed4a416f9698f43aad7 and e9c7ee9cbb127b4d039031bcd8fab38307026f8d, differ from the tested source only in the workflow. All three jobs checked out 0cc1b000e8b536cc50050e510139e0cd64f55c60 and verified tree e59b5777976fe34babbf9a3489489b98e122c341. High load on each native runner limited compilation to two jobs.

- The macOS 26 frontend job (run 51338830783, job 158604575917) on SDK 26.5 passed on the first attempt. The frontend built and passed 5,129 tests in 322 files. The scripts passed 401 tests with 25 skipped.
- The macOS 26 Rust job (run 51338830783, job 158615277398) on SDK 26.5 passed on attempt 2. The main suite passed 5,589 tests with 15 ignored, and the library passed all 15. All 15 new regression tests in [event 34](#event-34) passed. The second health check was normal. All-target Clippy passed with warnings denied.
- The macOS 15 installation (run 51339031939, job 158741180776) on SDK 26.2 passed on attempt 13. It used the Dev installer and verified the signature, architecture, help, Dev routing and relay behavior. The local Dev installation verified archive SHA-256 dfb9dce4aeab25fad19d05201a1c92bb17c0dc04e006fd4725f3dc7fe71f4dfa, source fingerprint d011867746b13759bcf0327e59def84da481c57e71ddee9481852eea0737084c and binary fingerprint 0ba4fa4c394ae1c804486fadfe86f26afa0c6f979c1a06f21f9281943b865dad. The installed arm64 binary passed strict signature and target checks.

GitHub reported limited macOS arm64 capacity. The macOS 26 workflow (run 51338830783, attempt 12) shows failure and the macOS 15 workflow (run 51339031939, attempt 13) shows cancelled. The duplicate install and Rust jobs, respectively, had no runner and executed no steps. Each required job passed on the same source. No upstream CI was run.

<a id="event-36"></a>

### Event 36 — Verify the original terminals on 0cc1b000

The [ninth live exercise](live-results.md#ninth-full-exercise-on-0cc1b000) passed S7.1, S7.2 and S7.3 with Codex CLI 0.180.0. Both ordinary registrations expired. The same Feishu numbers still reached their loaded threads after over an hour. Listing added no inputs. Each command produced one attributable turn, ordered receipts, automatic progress and separate recall. Direct local typing succeeded in both windows. Two daemon status queries timed out and later queries reached the same process. Neither thread required a restart or resend.

<a id="event-37"></a>

### Event 37 — Round 7 — incremental FAIL

[Round 7](review-code.md#round-7) verified the three obligations from round 6. Two independent static traces require further work. [F-001](review-code.md#round-7-f-001) reaches a numbered command during automatic shutdown after the last count check and before listener teardown. The operator resolved the handling of new arrivals in [event 38](#event-38). [F-002](review-code.md#round-7-f-002) places optional metadata ahead of the first tool hook decision with a database busy timeout equal to the entire client budget. The real exercise did not force these schedules.

[Maintenance M-001](review-code.md#round-7-m-001) identified duplicate message parsing in the router and the inbound handler. The common extractor was introduced in [event 38](#event-38) and verified in [round 8](review-code.md#round-8).

<a id="event-38"></a>

### Event 38 — Verify the repair before the Fork jobs

The operator confirmed that the automatic exit decision immediately closes admission and that interjections stay in order on the original conversation. The command syntax and the existing working delivery method stay unchanged. Commit a4a0ef796c96179d8e0288847751c63dcfaa8ddd updates T01, T03, T04 and T05 with eight Rust file changes. At this stage the feature touched fourteen Rust files.

- [Round 7 F-001](review-code.md#round-7-f-001) and S4.7. A deterministic extraction of the last idle check and request guard admitted a Feishu command after the exit decision. The same ordering test passed after admission and the final check shared the idle timer lock. A previously admitted command keeps the daemon alive through its detached response. Later arrivals cannot fall through to unguarded dispatch. Status buttons retain the empty acknowledgment and other channels can still receive their read notices.
- [Round 7 F-002](review-code.md#round-7-f-002) and S4.5. A control-loop extraction showed PID and workspace lookup ahead of the first frame and stale bookkeeping during a turn change. Both failed checks and four controls passed after moving the reply before the lookups. A separate test in the full suite uses a one-byte duplex stream to stop the write and inspect the cache without timing assumptions.
- Independent preflight review then identified a live hold from an earlier tool and a late first registration. With the old receiver retained, the three-case queue experiment showed the wrong receiver taking the only message, a returned pending count of zero and no queued receipt. The same-turn and disconnected controls passed. The operator confirmed preserving the working path with ordered delivery to the original conversation. In the revised code, the registry owns the lifetime of a turn and a separate lifetime for its latest display update. Expired waiters cannot consume later input. A first poll invalidates older status checks. Late metadata cannot undo an intervening completion.
- Additional failures with the first tool after a previous completion, a concurrent status check, and anonymous tool and completion events were all verified before correction. The final offline extraction passed all 22 tests and Clippy with warnings denied. The isolated checks use actual registry and queue functions with synthetic surrounding services. They do not demonstrate how long an interrupted hook survives in a real terminal.
- [Round 7 M-001](review-code.md#round-7-m-001) and S4.1–S4.2. The command observer and router now use the same optional text extraction. The router keeps its empty fallback and detection still distinguishes valid empty content from malformed input. Sender checks and private-chat rules remain in place.

Both preflight reviewers' timing findings were checked before submitting the Fork jobs. Formatting, whitespace, staged public hygiene and comment checks passed. Local compilation was serialized and paused during memory pressure. The CI workflow checks the full source tree 5970b8d8a3c4300ea356a4bb3bd55966770f5522.

<a id="event-39"></a>

### Event 39 — Verify a4a0ef79 on Apple Silicon

Both Fork CI commits (90e55a72807ef94e9d3661db96fee39e7c015647 and b1b24c13f69064839f7f53c3984b4f7bed458ab0) differ from the feature only in the workflow. The macOS 26 workflow (run 51537168445, attempt 12) passed. All executed jobs used SDK 26.5 and verified commit a4a0ef796c96179d8e0288847751c63dcfaa8ddd and tree 5970b8d8a3c4300ea356a4bb3bd55966770f5522.

- The build and installation (run 51537168445, job 159301548986) passed on attempt 4. High load limited compilation to two jobs. The Dev installer produced a signed arm64 binary. Help, Dev routing and relay smoke checks passed. The local installation verified archive SHA-256 3200e4110372070bee692c341bb8a63d20f583032f75a3b7596069960ee2476c, source fingerprint 463bbb2d90f4e347efd8d88dc39e7464490b6e97eb739d416edc3d420ec415c8 and binary fingerprint 18ef39e5fe54d6188cf75b87d7562fb92ba7bf901d64ed401221701077a50cdd, then checked the signature, architecture and Dev target.
- The Rust job (run 51537168445, job 159335739681) passed on attempt 8. The runner reported tight resources before testing and normal conditions before Clippy. The main suite passed 5,604 tests with 15 ignored. The library passed all 15. All 15 new regression tests for the changes in [event 38](#event-38) passed. All-target Clippy passed with warnings denied.
- On attempt 7 (run 51537168445, job 159327005417) one existing attachment preview keyboard test took 7.689 seconds and exceeded its five-second limit. The other 5,128 frontend tests passed. The frontend, scripts and dependencies were unchanged from the baseline. The operator approved one identical rerun. On attempt 12 (run 51537168445, job 159372475573) the full file passed in 2.916 seconds. All 5,129 tests in 322 files passed. The scripts passed 401 tests with 25 skipped. The cause of the original timeout remains unknown.

The alternate macOS 15 workflow (run 51537435930, attempt 7) is marked failed. Both jobs were cancelled without a runner or any executed steps. Neither provides verification evidence. These are Fork checks only.

<a id="event-40"></a>

### Event 40 — Verify both original terminals on a4a0ef79

The [tenth live exercise](live-results.md#tenth-full-exercise-on-a4a0ef79) passed S7.1, S7.2 and S7.3. Both terminals kept their histories and displayed the new input and progress automatically. Each received exactly one new turn from Feishu and another from local typing. The Dev daemon changed during setup, before the baseline. Its replacement stayed the same throughout the measurements.

The feature records now explicitly distinguish delivery order from receipt order and prohibit using stale working evidence to queue after incomplete history. The listener awaits dispatch before receiving the next event. The sender detaches only confirmation and notification work after submission. The stale-registration tests check a later command before and after fresh work.

<a id="event-41"></a>

### Event 41 — Round 8 — incremental FAIL

The [independent review](review-code.md#round-8) verified [automatic exit](review-code.md#round-7-f-001) and [shared parsing](review-code.md#round-7-m-001). At this revision the [first frame](review-code.md#round-7-f-002) preceded optional metadata. The disconnect case remained open. Both reviewers traced two reachable paths. Neither occurred during the tenth terminal exercise.

- [F-001](review-code.md#round-8-f-001) affects T04 and S4.5. Serial dispatch alone does not order consumption. A working interjection can remain unread when a later direct input reaches an idle participant. The operator confirmed the transition rule in [event 42](#event-42).
- [F-002](review-code.md#round-8-f-002) affects T04 and S4.5. A same-turn hook can disconnect before the daemon services its held receiver. The memory handoff may succeed despite the disconnect. The [transport tests](#event-42) cover receipt handling and failure of either frame.

<a id="event-42"></a>

### Event 42 — Verify delivery across a turn change before running the Fork suite

The operator confirmed using the existing paragraph separator to hand unread working input and the later idle command to the original conversation together. No command is generated at turn end.

Commit bc736147 changes nine Rust files. Only unread numbered text from the same app, sender and conversation is eligible. The sender saves removal before submission and revalidates the registration. A definite refusal restores unread entries. Uncertain submissions are never replayed. An unrelated queue or pending write prevents a new direct send. A held hook receives a notification without taking the text. A failed first frame or disconnect leaves it available. Failure of the second frame restores the exact input and receipt channels at the front. Only a complete write earns an immediate receipt.

- [Round 8 F-001](review-code.md#round-8-f-001), T04 and S4.5. The initial isolated dispatch sent only the later paragraph in three failing scenarios. A consumed control was correct. The repaired extraction passed 13 cases with the real dispatch, registry transitions, interjection store and submission code, using a scripted server and receipt sink. This covers order, multiple paragraphs, earlier consumption, a write in progress, persistence, sender and application changes, mixed sources, explicit refusal and uncertain results.
- [Round 8 F-002](review-code.md#round-8-f-002), T04 and S4.5. A held tool signalled delivery before writing the second frame. Four disconnected or failed transfers failed the original checks. Two controls passed. The corrected transport extraction passed 18 tests, including both frame failures, delayed frame processing and recovery with a concurrent append.
- Additional checks reproduced loss at expiration, duplicate delivery by a pending answer and a waiting hook, restoration after explicit session end, a later append blocking a held delivery, and an idle input overtaking an outstanding write. Reloading a mixed queue also misidentified the source of later appends. The stored origin now belongs to the individual entry. The failure fixture keeps its temporary files inside its own directory. The isolated store and CLI suite passed 59 tests, including the corrected cases. A composer control now releases its completed delivery before requesting another. All three isolated checks passed Clippy with warnings denied. These checks use test substitutes for dependencies and do not replace the complete macOS suite.
- The final integration tests also cover answers to questions and end-of-task prompts, changing the configured recipient, eviction of the ordinary history row, ordering across listener replacement, and cancellation. The read notice remains bound to the sender and uses the retained session number. Source cleanup and real acceptance remain separate checks.

<a id="event-43"></a>

### Event 43 — Verify the delivery changes on arm64 and correct test-only pinning

Both Fork workflows checked out feature commit `bc73614786432921a5972b029dffc0a5573824d0` and verified tree `368a9977a6e0c8e0d1a7c4f14ea7665eb3db2b0c`. Both workflows used the same source. Each wrapper differed from the feature only in its build workflow.

- macOS 26 frontend (run 51611017413, job 159522996959) passed 5,129 tests across 322 files and 401 script tests, with 25 skipped.
- macOS 15 installation (run 51611254838, job 159533004763) used Xcode 26.3 and SDK 26.2. The health check reported high load and the isolated Dev installation ran with two compilation jobs. Help, Dev routing and relay smoke checks passed. After an interrupted transfer the completed ZIP was checked against GitHub's digest. Locally verified the run, target, source, arm64 architecture, signature and binary before activation. The ZIP SHA-256 was `1e906d6963b8f633b8495ac74ed064fc93e8efd03a9ea295303967500bf28025`, the source fingerprint was `98b2e6aacb186ea03426347bc8e04da84c8cf47f92d9de232ae8896ab866e4e9` and the binary fingerprint was `8b06cccd364959a3856406fe89dcf29e0a84673657288da7dda7033d9077f205`.
- macOS 26 (run 51611017413, job 159580164844) and macOS 15 (run 51611254838, job 159580182449) each passed 5,623 main tests with 15 ignored, and 15 library tests. Both jobs then failed Clippy 1.101 on the same seven unnecessary allocations in tests. Neither run qualifies as a passing native job.

Commit `5a504c8f44ec1ff600a56eec2f601f92cb4f1362` pins seven test futures locally. Both futures whose early drop models cancellation remain boxed. Independent inspection verified that the entire diff from bc736147 is confined to five macOS test functions. No production code, paths through the application or assertions changed. The live exercise retained the installed bc736147 binary throughout. The separate final source checks below use tree `985874cf91bc60396a4ba223d11557bcdd906d36`.

<a id="event-44"></a>

### Event 44 — Verify the final source and complete live acceptance

The [eleventh live exercise](live-results.md#eleventh-full-exercise-on-bc736147) passed S7.1, S7.2 and S7.3 using the Dev binary from [event 43](#event-43). The original resumed tmux and new regular terminal each accepted a single remote turn after more than one hour of inactivity. Both preserved the conversation, recalled the correct word and accepted local input. The operator confirmed the two receipt sequences. The test-only commit did not replace this running installation.

The two temporary build commits `607a507f` and `c75a294f` differed only in the workflow from their pinned feature source. The Fork verified feature commit `5a504c8f44ec1ff600a56eec2f601f92cb4f1362` and tree `985874cf91bc60396a4ba223d11557bcdd906d36`. The source fingerprint was `9fe445b31420d09f8aad8a26f40593dc8f78d0a66c6420d0af48e526ab1cc0b0`.

- macOS 26 frontend (run 51632757786, job 159608599442) passed 5,129 tests in 322 files and 401 script tests, with 25 skipped.
- macOS 26 native tests and Clippy (run 51632757786, job 159595861988) passed 5,623 main and 15 library tests on SDK 26.5, including all 19 added regression cases. Fifteen main tests were ignored. The runner reported high load before tests and normal load before Clippy.
- macOS 15 Dev installation (run 51632981979, job 159605576279) passed on SDK 26.2 with two build jobs after the high-load warning. It checked arm64, signature, help text, Dev routing and relay.

The installation job recorded executable SHA-256 `8b06cccd364959a3856406fe89dcf29e0a84673657288da7dda7033d9077f205`. The final ZIP matched the published SHA-256 `371fcab9957dda68a70a072554811fbff1a81ec95ab6c75239ff1245d23922b9`. Its proof matched the pinned commit, tree, source, job attempt and binary. A byte comparison confirmed that the archived executable matched the Mac file used for the live exercise. Local rechecks also confirmed the Dev target, arm64 architecture and signature. Only the seven lines of test changes account for the different source fingerprints.

The three required jobs passed across the two Fork workflows for 5a504c8f. Both workflows show cancelled overall. The macOS 26 installation and the macOS 15 Rust job were cancelled without running any steps. They supply no evidence. No upstream CI was run.

<a id="event-45"></a>

### Event 45 — Round 9 — complete FAIL

[Round 9](review-code.md#round-9) followed the [verified installation and live exercise](#event-44). The workspace move changed the local repository identity. The review used a full comparison with the pinned upstream baseline. The historical results remained intact, and the two independent reviewers received the three original neutral obligations. The [first-frame handling](review-code.md#round-7-f-002) and [held delivery](review-code.md#round-8-f-002) passed. The ordinary [unread merge](review-code.md#round-8-f-001) now preserves order.

- [F-001](review-code.md#round-9-f-001) affects T04 and S4.5. The specialist traced a new duplicate delivery after restoration of a saved answer. The coordinator confirmed that the saved answer still includes the earlier input if the Agent Notes switch changed. Its queue entry can survive until the next direct input because the current switch controls attachment of the cleanup source. This is distinct from overtaking unread text. O8-001 and O9-001 require rechecking the consumption boundary.
- [M-001](review-code.md#round-9-m-001) concerns the writer guard introduced in the previous repair. The poll holds a live reference when it checks whether the entry has no writers. The sweep already removes released empty entries. The primary reviewer also suggested an extra check for partially consumed input from one recipient. The established per-channel behavior applies when both entries are for the same sender.

<a id="event-46"></a>

### Event 46 — Preserve delivery of saved input across a settings change

- [Round 9 F-001](review-code.md#round-9-f-001), T04 and S4.5. An isolated test at 5a504c8f saved a decision carrying A before queue removal, then restored it with Agent Notes disabled and B appended. Rendering returned A. Memory, disk and the next tool still contained both A and B. The enabled control, a new request with notes disabled and a rendering failure behaved correctly. This exercise used the production queue and extracted decision, rendering and cleanup paths. A temporary JSON file substituted for the recovery database.
- Commit ed97becb passes the saved decision from the existing recovery read to the session queue binding. Previously accepted IDs keep that binding through finalization even when the switch is off. A successful render removes just the saved IDs. Failed rendering preserves the queue. Fresh answers with notes off continue to leave queued input to the tool. All four isolated checks passed after the repair. The integrated test uses the recovery store for ordinary questions and end-of-task prompts, both with and without a later message from the same sender. It checks the finalization guard, answer, disk state and read receipt ownership.
- [Round 9 M-001](review-code.md#round-9-m-001). The poll no longer tests for an empty entry while holding its writer. A comment identifies the existing sweep that removes the entry when released. The isolated queue and CLI suite passed 59 tests and Clippy with warnings denied. Both machine checks reported tight resources and used one build job. Whitespace, formatting, public hygiene and comment checks passed before submission.

The earlier measured binaries remain evidence for their respective revisions. The two new Fork workflows target one feature commit, `ed97becb74b304ddd044129dc4f4ea013eb19dd2`, tree `869be8381cf3142a52efb61c8795ed5702829359`. The two temporary wrapper commits, `754d8f54e53c440c358d998c8cb8bc7db58a5d9b` and `a9c6f2c9b84cfa1eca4f2ca9262bcd380edd347a`, differ from it only in the build workflow.

<a id="event-47"></a>

### Event 47 — Verify the recovery repair and install the same binary on the Mac

The macOS 26 Fork workflow (run 51644557401) passed on SDK 26.5. Each job verified the ed97becb commit and tree recorded in [event 46](#event-46). Its initial jobs were cancelled by the service before assignment. The check annotations reported capacity constraints. Later attempts requested only outstanding jobs after unassigned cancellations.

- The Dev installation (run 51644557401, job 159643397363) passed in attempt 2 with help, routing and relay checks. The native job (run 51644557401, job 159689250493) passed in attempt 8. Both runners initially reported high load and limited build concurrency to two jobs.
- The additional native job on macOS 15 (run 51644716570, job 159689278862) used Xcode 26.3 and SDK 26.2. Both native jobs passed 5,624 main tests, 15 library tests and Clippy with warnings denied. Both ignored 15 main tests. Both logs show the new restoration regression, the existing replay test and the 19 previous interjection tests passed.
- The frontend job (run 51644557401, job 159793778920) passed in attempt 23 with 5,129 tests across 322 files and 401 script tests, with 25 script tests skipped.

The macOS 15 workflow ended as cancelled. Its redundant installation job had no assigned runner or executed steps. All required checks ran on the Fork. Upstream CI was outside this verification.

The published archive SHA-256 was `c1073720a59fe94ad8bf303563720b0dda916a0f567dbe75604fadebfa22454d`. The proof linked the feature tree to source fingerprint `062031ae8cee786c199043d097098212633aeb311703f2edbec90d46772f6aab` and binary SHA-256 `01ee454862c4300494ce78be635a52b1cc3977fc44c187c9efa9cdaff89b502d`. The dedicated Dev worktree matched ed97becb. All 77,296,032 installed bytes matched the verified archive. The arm64 check, strict signature verification and Dev build record passed on the Mac.

<a id="event-48"></a>

### Event 48 — Check real conversations after the recovery repair

The [first exercise on this version](live-results.md#twelfth-exercise-on-ed97becb) returned an empty list after the Dev workspace lost its ownership file. The [binding check](issues.md#empty-status-after-the-dev-workspace-lost-its-owner-file) correctly denied access. The operator did not send a numbered command in that attempt.

The [next exercise](live-results.md#thirteenth-exercise-on-ed97becb) used the same binary with a newly prepared Dev workspace. The operator confirmed both numbers and both receipt sequences. After more than two and a half hours, each original thread received one new turn, recalled its own word and accepted the next local input. S7.1, S7.2 and S7.3 passed.

<a id="event-49"></a>

### Event 49 — Round 10 — incremental FAIL

[Round 10](review-code.md#round-10) reviewed [the recovery change](#event-46) after the [Fork checks](#event-47) and [real exercise](#event-48). A coordination restart interrupted the first review attempt before a result was saved. Both reviewers started again with the same target. They verified the [saved decision binding](review-code.md#round-9-f-001) and [poll lifetime](review-code.md#round-9-m-001). No separate recovery race was established for a hypothetical second tool call while an ordinary question is still blocking the first.

- [F-001](review-code.md#round-10-f-001) affects T04 and S4.5. Both reviewers identified a stale queue after successful delivery. A two-process offline check used the actual frame decoder, queue, registry and dispatch logic with a simulated server. The client received A. After a normal removal, the new command submitted only B. Both a failed queue write and a process exit after delivery left an unmarked A in the next input. Redelivery of the original ID was still rejected and a different sender could not consume the queue. This keeps [O8-001](review-code.md#round-8-f-001) open at a different boundary from ordinary ordering.
- [F-002](review-code.md#round-10-f-002) affects T03 and S3.1. The primary reviewer identified an overlap between two status responses. The coordinator exercised the extracted registration function with 19 pending compose cards. With pages registered in order A1, B1, A2, B2, only B2 survived. Sequential publication retained both B pages.

The operator selected a single recovery delivery with a warning for numbered working input of uncertain delivery after an interruption. The warning calls for checking prior work and asking before a possible duplicate effect. The next ordinary opportunity controls delivery. A restart alone must not start a turn. This clarification applies to the repair, leaving the result above tied to its original requirements.

<a id="event-50"></a>

### Event 50 — Bound recovery of interrupted input and serialize Feishu status replies

Commit 3745c9bc has tree 33a2c13045a8fa2831cf6546f446ab7ac163c8b0. It changes six Rust files for T03 and T04. The feature diff still consists of 16 Rust files. Updated the private requirements, specification, design, plan and task scenarios to reflect the confirmed recovery decision in [event 49](#event-49).

- [F-001](review-code.md#round-10-f-001) and [O8-001](review-code.md#round-8-f-001). A pending hook keeps a weak reference to the claimed batch so a concurrent save can still preserve its numbered entries. Both hook frames and answer rendering checkpoint the specific numbered IDs before handoff. A failed checkpoint leaves the input available. A known failed write restores it. An unresolved handoff survives restart with an instruction to check previous work before acting. Persisting the next handoff spends that allowance. Ordinary Feishu event deduplication and uncertain idle submission behavior are unchanged.
- [F-002](review-code.md#round-10-f-002). Feishu list queries now acquire a shared asynchronous lock before activation or discovery. They retain it through the last page or fallback and recheck the binding. Cancellation drops the guard. Detail views and numbered commands do not need the list lock.
- Local machine health permitted the one-job test and lint runs. All 61 isolated queue and CLI tests passed. Clippy passed with warnings denied. A separate offline probe ran 11 cases in 26 processes. It used the production frame writer and client parser, disk queue, registry and dispatch with an in-memory transport and a simulated Codex service. A normal cleanup left only the new input. Forced exit or cleanup failure produced one warned recovery. The next interruption spent the allowance, later text retained its boundaries and another sender could not take it. A failed initial checkpoint prevented delivery. The probe did not contact Feishu.
- The macOS 26 (run 51746127906) and macOS 15 (run 51746339306) workflows both select the exact commit and tree above. Each Fork test wrapper differs from the target only in its workflow. The feature branch and upstream were not pushed.

<a id="event-51"></a>

### Event 51 — Install the working code and correct a test allocation

The macOS 15 installation (run 51746339306, job 159968784462) for 3745c9bc passed with SDK 26.2. The hosted runner reported high load and limited compilation to two jobs. The Dev installation and help, routing and relay smoke checks passed. After a download interruption, the verified archive had SHA-256 8b64ab799fbb6bb41bf3449066c9e89dca8c603a836a9d04a69f0c57e0ac7a51. Its embedded commit, tree, CI commit, run, attempt and source fingerprint 873a170b470bc929ab468d704b520518309843f33da1a1db798ca39a31e6eb36 matched the selected source. The dedicated Mac installation passed signature, arm64 and binary SHA-256 fa2d73f5b783d2e272842d78196e92444d6613af482ae77fc7a80ee74f8579b3 checks.

The Rust job (run 51746339306, job 160010553044) on attempt 7 passed 5,630 main tests and 15 library tests, including the six new recovery and pagination tests. Fifteen main tests were ignored. Clippy then rejected an unnecessary heap allocation for the waiting query in the cancellation test.

Commit f9614c97d2dff1856ea569fdc8ba50d5eb6608d3 has tree 4c2f8036c418d8a3ed7c6eb67ea8684295eb29eb. It pins only the waiting query locally. Independent inspection confirmed the single changed line is in the macOS test module. The first query remains boxed so that dropping it cancels the request immediately. No assertions or production code changed. The macOS 26 (run 51762047878) and macOS 15 (run 51762293689) wrappers both select this exact test revision. The running Dev installation remained on 3745c9bc for the entire exercise.

<a id="event-52"></a>

### Event 52 — Verify the final test revision and the Mac workflow

The [fourteenth exercise](live-results.md#fourteenth-exercise-on-3745c9bc) passed S7.1 through S7.3 on the installed 3745c9bc binary. The two clients had 4,258 and 4,254 seconds of inactivity before remote input. Status left history unchanged. Each input produced one new turn, automatic progress and accurate recall, followed by a successful local turn. The shared server and Dev instance were stopped after the exercise.

The Fork verified f9614c97 with source fingerprint b81430dfc321487dcac806bbd2387c20f8a081adc418618400bbf64bff7ea90d.

- Frontend and scripts (run 51762047878, job 160026468944) — Fork macOS 26 arm64, run 51762047878, attempt 2, job 160026468944 with SDK 26.5. pnpm build and pnpm test passed. All 5,129 frontend tests in 322 files and 401 script tests passed, with 25 script tests skipped.
- Native tests and Clippy (run 51762047878, job 160019306586) — Fork macOS 26 arm64, run 51762047878, attempt 1, job 160019306586 with SDK 26.5. The runner reported tight resources. cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast passed 5,630 main and 15 library tests, with 15 ignored main tests. All 27 targeted names passed. cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings passed.
- Dev installation (run 51762293689, job 160020090251) — Fork macOS 15 arm64, run 51762293689, attempt 1, job 160020090251 with SDK 26.2. High load limited compilation to two jobs. The Dev installation script, help, routing and relay smoke checks passed. The signed arm64 program matched both verified archives byte for byte. The final archive SHA-256 was 2b00cea1b92a8ab9fbb620fc26d12a05195b4a74afc11cbcb25b26398da43146. Its proof matched the final source, tree, run, attempt and binary. All 77,785,696 executable bytes matched the binary from [event 51](#event-51).

The three required jobs passed across the two Fork workflows for f9614c97. The initial observation showed both workflows as cancelled. See the [later aggregate status](#event-54). No step ran in the additional macOS 26 install or macOS 15 Rust job. No upstream CI was run.

<a id="event-53"></a>

### Event 53 — Round 11 — incremental FAIL

[Round 11](review-code.md#round-11) checked the changes in [event 50](#event-50) and [event 51](#event-51) with the [latest execution evidence](#event-52).

- [F-001](review-code.md#round-11-f-001) and [F-002](review-code.md#round-11-f-002) affect T04. The first hook checkpoint must preserve unrelated entries and receipts. The separate answer store can establish a successful final result even if later queue maintenance fails. Treating both consumers as equally uncertain would repeat an acknowledged answer.
- [F-003](review-code.md#round-11-f-003) affects T03. Page publication is now ordered, but callback registration can still use a stale snapshot across another channel's connection attempt.
- [F-004](review-code.md#round-11-f-004) affects T04. The current account must still receive its own generic read notice when earlier pending input came from a different binding.

The prior obligations remain open across these boundaries. A proposed separate issue involving an overlapping tool and a restored ordinary answer lacked evidence that the live client could issue both operations in the same main conversation while the waiting caller remained active.

<a id="event-54"></a>

### Event 54 — Preserve mixed deliveries and reconcile terminal decisions

Commit e9d670eeaf145fbcd6821009ad60ddda4193bd85 has tree 69b20c31b168c0d975aea1f23c6c1a4ca31e507a and source fingerprint a4bb1f0432b38d3a1178d84cc268c09646f25f9b840abee49ae5a1f624295712. The eight changed Rust files address [round 11](review-code.md#round-11).

- [F-001](review-code.md#round-11-f-001) — The checkpoint includes the full hook batch and its receipt channels. It preserves note replies and attachments before any IPC output. Only a numbered entry whose recovery allowance is spent drops out on a second interruption.
- [F-002](review-code.md#round-11-f-002) — A durable handoff links each numbered entry with the prepared request. Before admitting consumers, match the exact saved input IDs of a successful terminal Ask result and write back the reconciled queue. Keep referenced requests through normal history expiry while an atomic write is outstanding. Release them on success. A decision alone cannot settle the queue.
- [F-003](review-code.md#round-11-f-003) — Refresh channels independently. At registration, check the live Feishu connection and read the latest picker and confirmation IDs under the route lock. A delayed connection can no longer reinstall an old page set after deletion.
- [F-004](review-code.md#round-11-f-004) — Keep all distinct sender and app pairs from the consumed batch. After pending queue receipts complete, send one generic numbered read only to a matching current binding. Legacy reads retain their existing path.

Local isolated CLI and queue tests passed 63 cases with one build job. Clippy passed with warnings denied. Both machine checks indicated tight resources. Ten additional offline probes exercised the production queue with simulated callers and outcomes. The baseline lost mixed entries and repeated a confirmed answer. An intermediate implementation could still repeat the input after expiry and a second restart. All ten passed with durable cleanup, including a failed repair write and independent unresolved requests. An independent SQLite check exercised the original schema and cleanup statements with retained and released request IDs. The Rust integration test exercises the complete request and queue sequence.

The macOS 26 run 51768347941 and macOS 15 run 51768524146 select the same feature commit and tree. A later status check on the earlier macOS 15 run 51762293689 reported an aggregate failure, superseding the initial cancelled state in [event 52](#event-52). Its installation job still passed and its duplicate Rust job had no runner or executed steps.

<a id="event-55"></a>

### Event 55 — Verify the corrected queue and callback ownership

- Frontend and scripts (run 51768347941, job 160039540620) — Fork macOS 26 arm64, run 51768347941, attempt 1, job 160039540620 with SDK 26.5. pnpm build and pnpm test passed. All 5,129 frontend tests in 322 files and 401 script tests passed, with 25 script tests skipped.
- Native tests and lint (run 51768347941, job 160039540277) — Fork macOS 26 arm64, run 51768347941, attempt 1, job 160039540277 with SDK 26.5. The runner reported tight resources. cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast passed 5,635 main and 15 library tests, with 15 ignored main tests. All 32 targeted names passed. cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings passed.
- Dev installation (run 51768524146, job 160072623173) — Fork macOS 15 arm64, run 51768524146, attempt 6, job 160072623173 with SDK 26.2. High load limited compilation to two jobs. The Dev installation script, help, routing and relay smoke checks passed. The signed arm64 program matched the verified archive byte for byte. The archive was downloaded in segments after interrupted connections. Its 24,826,812 bytes matched SHA-256 62402d4a3ef514bbe0f75f0961f1cba294f707a4e08153254aef6b289e3b2532. The embedded commit, tree and source fingerprint matched [event 54](#event-54), and the workflow commit 6a45e8fe1a2da2554ebdbf83119afa7cc4dbbc6e, run and attempt matched the job. The installed binary matched SHA-256 eda50fbfadeda3ddbcd466b872425adc9fe2f5787f263c25301564b2ac9b4dfe across 77,819,728 bytes. Strict signature verification and the Dev build check passed on the local Mac.

The three required jobs passed across the two Fork workflows for e9d670ee. GitHub marked the macOS 26 workflow as failed and macOS 15 as cancelled. The redundant macOS 26 installation and macOS 15 Rust jobs had no runner or executed steps. No upstream CI ran.

<a id="event-56"></a>

### Event 56 — Verify both live clients on the corrected program

The [fifteenth exercise](live-results.md#fifteenth-exercise-on-e9d670ee) verified T07 using the program from [event 55](#event-55). After 3,985 and 4,004 seconds of real inactivity, each terminal continued its own conversation, recalled its own word and accepted a new local input. A list check after expiry left both histories untouched. The operator confirmed both ordered pairs of notifications. No repeated input was necessary.

<a id="event-57"></a>

### Event 57 — Round 12 — incremental FAIL

The [independent review](review-code.md#round-12) verified the mixed-batch projection, route replacement and sender-specific receipts from [event 54](#event-54). Three new P2 cases affect T04 and S4.5.

- [F-001](review-code.md#round-12-f-001) was reproduced offline. A second preparation failure left the first queue association intact while the final answer omitted the interjection. Four controls passed. Both failing assertions showed why the original decision and even identical output text cannot establish which IDs were rendered.
- [F-002](review-code.md#round-12-f-002) follows the identified tool path after a missed end and a confirmed prior closure. The active ID fallback rejects the first tool before registration.
- [F-003](review-code.md#round-12-f-003) follows the first frame before registration and the sweep after restart. The saved registry can omit the only retained candidate.
- [M-001](review-code.md#round-12-m-001) remains pending. The hook module's memory-only description omits the numbered checkpoint.

The operator requested a separate trial of upstream 1d2066f8 before deciding on further work. The branch stays at e9d670ee. A read-only merge check reported seven conflicting files. The [verified Fork build](#event-55) and [live exercise](#event-56) apply to this branch only. No integration with newer upstream source has taken place.

<a id="event-58"></a>

### Event 58 — Record rendered inputs and retain queued work across missed events

The operator chose to continue repairs in parallel with the upstream comparison. The two live trials run in sequence because they share the same isolated installation and bot. The feature baseline remains unchanged.

Commit ce6b99034229eb45519805841b91502cd9e66d2c has tree bdc9a722947d9ce59d7ab196c8c766bb99997dfb and source fingerprint c5e1c06fb9d6f5a9111ac428c4915c793861a04e042ccc52e5cc52029c0db5cb. Seven Rust files address [round 12](review-code.md#round-12).

- [F-001](review-code.md#round-12-f-001) — Keep the exact interjection IDs rendered in the outgoing answer. Save them with the successful terminal result in the same transaction. A matching decision or identical answer text alone cannot confirm a previous preparation. A failed second preparation that omits the input leaves it eligible for the agreed recovery path.
- [F-002](review-code.md#round-12-f-002) — Allow the first identified tool from a new turn when the prior turn is confirmed closed and the start event was missed. Preserve the guards for anonymous tools, closed turns and a different turn still in flight.
- [F-003](review-code.md#round-12-f-003) — Retain a restored numbered entry when bounded session history no longer includes the owner. A matching first tool can still consume it before registration. Explicit session end clears it. The entry can persist indefinitely if the session never returns or reports an end. Unnumbered entries remain subject to ordinary pruning.
- [M-001](review-code.md#round-12-m-001) — Document the memory-only poll and the durable numbered frame separately.

The isolated reproduction for F-001 went from four passing checks and two failures to six passes. Three SQLite transaction checks passed, including rollback. Resource pressure precluded a full local build. The macOS 26 run 51848516741 and macOS 15 run 51849236957 both pin the commit and tree above.

<a id="event-59"></a>

### Event 59 — Check the build and separate local acceptance from the final live trial

Three jobs on ce6b9903 succeeded across the two Fork runs in [event 58](#event-58).

- Rust and Clippy (run 51848516741, job 160313908601) — macOS 26 arm64 with SDK 26.5, attempt 4. All 5,640 main and 15 library tests passed, including the five new cases. The main suite ignored 15 tests. Clippy passed with warnings denied.
- Installation (run 51849236957, job 160297913404) — macOS 15 arm64 with SDK 26.2, attempt 1. The Dev install, help, routing and relay checks passed. The 24,822,826-byte download matched SHA-256 c8c6924016fca2f960a0cfd9d858d05d510eef426da9453610328a89cb294033. The signed 77,819,744-byte program matched SHA-256 91a20e2be71b958fc51d0a53bb4a7c202906d9dba851bb3ac124a43d86415186. Verified the pinned commit, tree, source, run and workflow commit 875955cd5bf79b73fa8418b4384fba996c7fb3d3. The isolated Mac build record and strict signature checks passed.
- Frontend (run 51848516741, job 160342295824) — macOS 26 arm64 with SDK 26.5, attempt 9. The build, 5,129 frontend tests in 322 files and 401 script tests passed. The script suite skipped 25 tests.

The macOS 26 workflow reported cancellation and macOS 15 reported failure. The redundant installation on 26 and Rust job on 15 had no runner or executed steps. The upstream CI runs for other commits do not verify this feature.

The local single-job CLI and queue suite passed 64 tests and Clippy. Direct use of the installed Dev path for the isolated help check was refused as intended. The routing fixture inherited the current project environment and the relay fixture lacked a package. After installing locked dependencies offline, all three passed using a byte-identical temporary copy and isolated environment.

Two real clients remained loaded and able to receive input after 3,685 seconds between observations. The ordinary registrations expired. The first daemon status query timed out and the next confirmed the original process with zero pending requests. The operator requested local acceptance before further assisted testing. The clients and service were closed without requesting a list or sending remote input. This observation does not establish S7.1 through S7.3. The last full live exercise remains [event 56](#event-56).

<a id="event-60"></a>

### Event 60 — Repair cases found during local acceptance

Local inspection before the assisted trial identified four further delivery failures. The operator selected simulated expiry during intermediate verification, retaining the real hour on the final candidate. The local checks leave T07 open for that candidate.

Commit 9548d69cd67178706cf97a557503321052531a49 has tree b69605515f554a770fda685a500f696ead6d83ba and source fingerprint 696cda21905f3d5ee108d69edf9a73d34a29e7cc479af346c41f774ca031c050. The nine changed files address the following cases.

- A working command could be acknowledged after the initial queue save failed. Reserve the queue while validating work, release the registry and persist before notifying a held hook. A failed save rolls back the input and any newly added receipt channel. The original event remains claimed and a separate send can proceed.
- A restored decision could repeat text consumed by a tool, omit the one recovery warning or consume input after its caller had disappeared. Track numbered IDs separately, consult the current reserved entries and check for waiting calls. Keep the reservation until the terminal result commits. A later identical message has its own ID. Older decisions lacking origin metadata cannot distinguish missing plain Codex text from a consumed numbered instruction. Omit that ambiguous text while preserving attachments, note replies and known ordinary messages.
- A history response identifying a running turn after idle metadata could leave the previous held tool eligible. Use the running turn ID to retire superseded tools without rewriting the shared session display.
- A successful first tool read after eviction and restart could race its registration and lose the read receipt. An admitted Codex poll can reserve its new number for the receipt before registration. A reserved number does not make the session a command target.

The local single-job CLI and queue suite passed 66 tests and Clippy. The macOS 26 run 51864772505 and macOS 15 run 51864863581 select this commit and tree.

<a id="event-61"></a>

### Event 61 — Preserve ordinary input across recovery

The local frontend build passed. The first isolated script run lacked a Rust toolchain in the temporary home. With the installed toolchain available, the 402 applicable script tests and all 5,129 frontend tests in 322 files passed. The script runner skipped 24 cases. No job on the two Fork runs for [event 60](#event-60) obtained a runner before this follow-up. The operator was not asked to test that build.

Inspection found two more cases in the recovery logic. An old decision from before the introduction of numbered delivery could lose ordinary plain text when its queue had been removed before the terminal result. A committed mixed answer could leave its ordinary entries available again if the process stopped between committing the result and clearing the queue. The mixed checkpoint test failed locally because the checkpoint could not include the ordinary IDs.

Commit 25d29afa55b33826f7eafcc742d2eda64fe12b76 has tree 8ea9e0c4e1aef3ec9ba0ae810daec94d2ba86487 and source fingerprint 742db13c9bf1c9996b1206905ed78057dac4c6449d7fb67284b637a1e28463e7. It preserves the saved answer for legacy untyped decisions. Decisions from this feature explicitly distinguish numbered batches. Recovery of a numbered batch reads the saved IDs that remain in its current queue. Associate the entire prepared batch with the request while marking only numbered entries for warnings. A successful terminal answer settles the exact rendered IDs, even after a further queue save. The [event 60](#event-60) heuristic for older plain text no longer applies.

The single-job local CLI and queue suite passed 67 tests, including the failing mixed checkpoint case. Clippy passed. The macOS 26 run 51866520084 and macOS 15 run 51866586721 both pin the new commit and tree.

<a id="event-62"></a>

### Event 62 — Local acceptance passed on 25d29afa

The automated evidence covers the 21 scenarios in T01 through T05. T06 installation was verified on the same source. This local milestone precedes the operator-assisted T07 trial and the formal defect reviews.

- On the local Mac, the locked offline dependency set, pnpm build, the single-worker frontend suite (5,129 tests across 322 files) and the serial script suite (402 passed and 24 skipped) succeeded. The isolated Rust harness passed 67 tests and Clippy on exact copies of the queue and idle observer sources. Machine-health reported tight resources. No full native build was attempted on the older local SDK.
- Full Rust suite and Clippy (run 51866520084, job 160375573478) — Fork macOS 26 arm64, attempt 5 with SDK 26.5. The runner limited compilation to two jobs after a high load warning. All 5,651 main and 15 library tests passed, with 15 main tests ignored. All 64 selected test names occurred with successful results. These include immediate expiry with simulated registration times, hook and answer checkpoints, failed queue admission, ordinary legacy answers and mixed recovery. Clippy passed with warnings denied.
- Installation (run 51866586721, job 160414325301) — Fork macOS 15 arm64, attempt 12 with SDK 26.2. The install script and help, Dev routing and relay smoke checks passed. The downloaded archive contained 24,835,665 bytes matching SHA-256 099b0a496574b7312efec7ddb1719f9bb5a3e273f71742f18d1eb7036d011191. The embedded source fingerprint, commit and tree matched [event 61](#event-61). The wrapper commit 0ff23a74bade60243a67884d4fc4c073f8dc5d1f, run and attempt matched the job.
- The installed program matched the archive byte for byte. Its 77,857,824 bytes matched SHA-256 389d95bb6954b97fc02b3a0b94f418c31ca6de856b4ab0d94df994e167e8af18. Verified arm64, strict signature, Dev build, workspace ownership and profile isolation. All three smoke checks also passed locally using an identical copy outside the Dev installation, temporary account homes and a separate environment.
- Verified the complete tracked diff, all 18 changed Rust files, formatting, English comments, public hygiene, unchanged upstream instructions, local exclusions and a clean index. The Fork frontend job was queued at this milestone. The local frontend results are independent of that job.

<a id="event-63"></a>

### Event 63 — Verify both terminals on the final candidate

Frontend and script tests (run 51866520084, job 160421306406) finished during the idle interval. Fork macOS 26 arm64, run 51866520084, attempt 13, job 160421306406 with SDK 26.5. pnpm build and pnpm test passed with 5,129 frontend tests across 322 files, 401 script tests and 25 skipped script cases. All three required jobs passed for 25d29afa across the two Fork runs. GitHub reported both workflows as cancelled. The extra macOS 26 installation and macOS 15 Rust jobs were cancelled without a runner or executed steps. No upstream CI ran for this change.

The [final candidate exercise](live-results.md#final-candidate-exercise-on-25d29afa) passed S7.1 through S7.3. After 4,088 and 4,085 seconds of real inactivity, both original threads accepted one numbered command each, recalled distinct prior words and completed one additional local turn each. The status query left both histories and activity times unchanged. Both original clients displayed progress and the operator confirmed the ordered Feishu receipts. All 24 scenarios have verification evidence. A separate check matched 131 distinct test names in the scenario map to passing results in the full Rust job, including tests outside the initial selection of 64.

The separate upstream trial from [event 57](#event-57) used 1d2066f8. Short idle continuation succeeded. A PID-less registration expired after 3,603 seconds. Its CLI remained available but Feishu omitted it from the list and refused the numbered command until local input restored the registration. The subsequent upstream change [69954ef1](https://github.com/Naituw/AskHuman/commit/69954ef1b08e3557bb69ee8bd7b3f79a4300cbc4) received source inspection only. The expiry rule and queue acknowledgment remain. A merge preview against 25d29afa reported seven conflicting files. Neither upstream observation counts toward the feature results. Integration remains separate.

<a id="event-64"></a>

### Event 64 — Round 13 — incremental FAIL

The [independent review](review-code.md#round-13) verified the rendered IDs, first tool admission, recoverable answer handling and the documentation change from [event 58](#event-58). The two terminal exercises in [event 63](#event-63) do not cover the following failures.

- [F-001](review-code.md#round-13-f-001) — An isolated startup with the existing queue file unreadable allowed an empty idle admission. A separate malformed file was overwritten by a routine save. A missing file and valid ordered merge passed as controls.
- [F-002](review-code.md#round-13-f-002) — A non-Codex poll took the retained message before the Codex tool in the shared-ID fixture. The same bare session ID also affects waiting hooks, answers, session cleanup and retired status selection.
- [F-003](review-code.md#round-13-f-003) — Registry persistence includes the working record but omits the observation that ruled out its fallback and the observed closed turn. A short restart restores the stale working path if no shared service responds.

Three earlier follow-ups on ordering, handoff and retention remain open alongside the three new findings. These causes differ from removal after a failed checkpoint, first-poll timing and normal eviction. Automated and live acceptance for 25d29afa remain historical evidence for that build.

<a id="event-65"></a>

### Event 65 — Isolate numbered input and recheck the final recipient

Commit 070288d5ef5f917b5b9693d717fdd60eac47e680 has tree a3d8844c269018c1793751ed8686e2f5ef7aaa40 and source fingerprint 68bdbe8eccb00f0c8900d420538d46cf398436883ac324012e29a2d0556ac01f. The macOS 26 check (run 51900228209) and macOS 15 check (run 51900299363) target that intermediate revision. Neither counts toward the current build.

- [F-001](review-code.md#round-13-f-001) — A missing queue is empty. An existing unreadable or malformed queue blocks numbered input and prevents replacement of the old snapshot. This protects ordering across restarts.
- [F-002](review-code.md#round-13-f-002) — Retain the chosen agent kind during dispatch. Restrict numbered input to its Codex readers during tool delivery, waiting, answers, edits, cleanup and recovery. The question fingerprint separates identical asks from different agent families. Preserve unrelated ordinary input and receipts. Only the matching Codex registration can hide its retired number.
- [F-003](review-code.md#round-13-f-003) — Store negative evidence and closed turn identities with the instance. Restore no positive grant. A working client with no contradictory evidence remains eligible. A failed save withholds permission. If storage remains unavailable until the process exits, it cannot recover an observation that was never saved.

Preliminary review and isolated checks found additional cases before the operator exercise. Commit 934c9c06c9e56859099cacef57615972f89abad0 has tree ef8c6df5a985194c96f66476196d3bbe93d5085c and source fingerprint 21859ba1a496dcc595e487b570cfe705f4df57c90da1e5dc7bf4d827e1a3f65d. It includes the following changes.

- A confirmed later turn now retires both an old hook and a recorded identity that never polled. A failed first read stops the attempt without asserting idle. An explicit idle observation survives a failed history read. A subsequent active report cannot wake the old tool. Matching current history during the same check preserves a live tool.
- A Feishu status action uses the displayed number. A question or approval owned by a different agent with the same session ID no longer blocks Codex. Unknown ownership still blocks.
- The last caller can leave between rendering an answer and committing it. Recheck the calls inside the transaction. If none remains, keep the batch unread and save only the answer without that batch. Reuse the same materialized files, preserve literal user content and apply any directive once. With another caller still waiting the answer retains the batch. Reconnecting to an existing call continues to recover its committed result.

The failed initial read, missed turn, suspended tool and same-ID fingerprint checks reproduced their respective faults before repair. No production clock, registration timestamp or live conversation was modified to simulate an hour. The operator requested independent review and repair before the final live exercise.

<a id="event-66"></a>

### Event 66 — Verification of 934c9c06

The [repaired candidate](#event-65) passed the isolated frontend build, 5,129 frontend tests and 402 script tests with 24 skipped. Its CLI and queue harness passed 73 tests. Registry checks passed 23 cases including two supplemental controls. Five more checks exercised the extracted result transaction with the original SQLite definitions and a simulated queue consumer. These covered a missing caller, cancellation, a second caller and rollback both with and without a caller. The isolated Clippy checks passed with warnings denied. Machine health checks temporarily blocked local runs at 51 and 56 percent kernel CPU utilization. The checks permitted execution after load decreased.

Fork macOS 26 run 51902058181 and macOS 15 run 51902119113 both selected 934c9c06. GitHub cancelled their initial jobs with no runner and no executed steps. The jobs were requeued. No upstream check or successful installation is claimed. The operator exercise remains deferred.

<a id="event-67"></a>

### Event 67 — Round 14 — incremental FAIL

The [independent review](review-code.md#round-14) verified the queue read guard, agent identity checks, retention and handoff settlement. Two work transitions still fail.

- [F-001](review-code.md#round-14-f-001) — Recovering an existing question or completing an earlier process lookup can erase later evidence. The isolated reproduction admitted work after each of the three negative observations. Activity-only controls preserved the block.
- [F-002](review-code.md#round-14-f-002) — Following idle with unreadable history, a fresh question can keep an old waiting tool and reject the new one. With no waiting tool, the old identity could still take the pending text.

The full run and installation are also outstanding as G-001. The operator's acceptance exercise stays deferred.

<a id="event-68"></a>

### Event 68 — Separate new work from question metadata

Commit a2213e0dfbedc36d1f65885fd0b7d18290d29207 has tree 2ec153681cf1fddeb3618592104ee515a03473c9 and source fingerprint 81d820db7871c883f4413c5b543d9f1daac1fa4ed2d4882248976618bbc8a7af. It changes only the registry and daemon request handling.

- [F-001](review-code.md#round-14-f-001) — Distinguish a new question from reconstruction of a saved one and completion of its process lookup. Only a new qualifying question can register Codex work. Both later reports can update an existing entry without reviving an ended session or granting permission to queue.
- [F-002](review-code.md#round-14-f-002) — Retire the prior tool and turn identity when accepting new work following an idle observation, before assigning the new identity. Preserve the original waiter when the same check confirms that its turn remains active. No additional identity is closed on the strength of unloading alone.

The isolated checks used the current registry, queue and registration function. Process lookup and the surrounding request environment were simulated. The four new regression tests cover restored questions and late process resolution, new work with and without a held hook, replacement of anonymous waiters and lifecycle reports. Before the second fix 33 checks passed and five failed. All 38 passed after the fix with compiler warnings denied. A health check blocked additional local load at 51 percent kernel utilization and 7 percent idle time. The additional probes were not started.

The macOS 26 workflow (run 51905076588) and macOS 15 workflow (run 51905151308) both select this revision. G-001 remains open until the required checks and isolated installation are verified.

<a id="event-69"></a>

### Event 69 — Local verification of a2213e0d

The isolated build, 5,129 frontend tests and 402 script tests passed with 24 scripts skipped. The 73 CLI and queue tests and five final transaction checks use identical source to [event 66](#event-66). The Fork frontend job (run 51905076588, job 160477194605) passed with 5,129 frontend and 401 script tests and 25 skipped scripts. The operator directed local review and repair to proceed independently of the Fork queue. Rust, installation and final live verification remain separate delivery checks.

<a id="event-70"></a>

### Event 70 — Round 15 — incremental FAIL

The [independent review](review-code.md#round-15) verified restoration, process lookup, persisted rejection and ordered merging.

- [F-001](review-code.md#round-15-f-001) — An interrupted history read leaves the same state as an in-flight read. The isolated socket fixture reproduced two rejected attempts by the next named tool with one message still queued. The test demonstrated an eligible previous identity and no current handoff. It did not establish a successful write to a wrong client.

Verification gap G-001 is tracked separately. No new operator exercise was started.

<a id="event-71"></a>

### Event 71 — Finish an interrupted history observation

Commit 3cdbcd787e7238623eceacccbdf06d3778c605ea has tree 0bb118dc7b96b89310e1b2eb5b35d1a892090799 and source fingerprint 0c612c0ca86245f3f89ccc07bc3046487bbd166168195f6b3dfe8408a2bdf8ef. It changes four Rust files in the Codex CLI observer, its tests, the registry and the Feishu command handler.

- [F-001](review-code.md#round-15-f-001) and [F-002](review-code.md#round-14-f-002) — A pending history read can still confirm the current tool. Once a matching idle observation ends without usable history, retire the prior work identity and waiting hook. Leave submission and stale queue admission disabled. A new turn can report its first tool and receive earlier queued text once.
- Restore an interrupted check after restart only as evidence against prior work. Require a saved idle observation before closing a recorded turn for this reason. Failure to obtain initial metadata provides no such evidence.

Two registry regressions failed before the change. Afterward 54 tests in the isolated registry environment and four additional probes passed, including disconnect and malformed history, delayed tools, persistence failure and an independent working session. The separate CLI and queue harness passed 74 tests and strict Clippy. The harnesses overlap. Neither replaces the complete native suite.

The macOS 26 run 51907550229 and macOS 15 run 51907627535 pin the same feature commit. Local review began while the jobs were queued.

<a id="event-72"></a>

### Event 72 — Local verification of 3cdbcd78

The isolated build, 5,129 frontend tests across 322 files and 402 scripts passed. Another 24 scripts were skipped. The sources of the CLI observer, its tests and the queue matched the 74-case harness. Formatting, change hygiene and the 24-scenario inventory passed. All five Fork jobs in [event 71](#event-71) ended before runner assignment. No complete native build or installation was verified on this revision. Local review continued independently.

<a id="event-73"></a>

### Event 73 — Round 16 — incremental FAIL

The [review](review-code.md#round-16) verified the two earlier history and first-tool obligations. A fresh local examination of the same feature found two additional cases before the execution checks were available.

- [F-001](review-code.md#round-16-f-001) — An identified working turn with no prior poll survives confirmed unloading. After a missed end and start, its successor cannot take queued text. Independent socket probes reproduced this with and without restart. A mismatched thread is different evidence and cannot prove that the original turn ended.
- [F-002](review-code.md#round-16-f-002) — A sender selected for a live status page failed to deliver after registration of a later page on the same router. A single-threaded extraction reproduced the stale sender without timing assumptions.

Full macOS execution and installation remain tracked by G-001. No operator exercise was started.

<a id="event-74"></a>

### Event 74 — Retire unloaded work and keep callback ownership

Commit 42cdba6f8cb08776e5a1d6464dd359f8d5414cef has tree e43a72b5690e6aea03832fa1fe072aa5b3384bfa and source fingerprint a574963cc26d17dfab07668bc0ae794bf19107e6e6cae60ac01d98f2dafefc41. Seven Rust files changed.

- [F-001](review-code.md#round-16-f-001) — An explicit notLoaded from the original CLI now retires the prior turn even when it never polled. A mismatched source blocks this send without establishing that the old turn ended. A legacy block also cannot prove a turn ended. This keeps the existing guard format. The distinction follows the [App Server lifecycle](https://developers.openai.com/codex/app-server/#unsubscribe-from-a-loaded-thread).
- [F-002](review-code.md#round-16-f-002) — The selection task keeps its receiver while the same Feishu connection is live. It updates its exact card bindings under one lock and preserves transferred cards and loose-message routes. A new connection installs a new receiver.

The first metadata regression and two registry cases failed before repair. The CLI and queue harness then passed 75 tests and strict Clippy. The registry harness passed 60 checks, including overlapping tests and two extra probes. A separate extracted Tokio check failed before repair with an undeliverable sender on the first page. After repair the selected sender stayed connected and three extracted routing tests passed with warnings denied. The latter tests substitute the transport and surrounding application. The full suite uses the loopback fixture.

The macOS 26 workflow (run 51911233840) and macOS 15 workflow (run 51911312692) select the same feature revision. Their execution is tracked separately from local review.

<a id="event-75"></a>

### Event 75 — Local verification of 42cdba6f

The isolated build, 5,129 frontend tests in 322 files and 402 script tests passed with 24 script skips. Source comparison verified the observer, tests and queue used in [event 74](#event-74). All five Fork jobs were cancelled without a runner or executed steps. No operator exercise was requested.

<a id="event-76"></a>

### Event 76 — Round 17 — incremental FAIL

The [independent review](review-code.md#round-17) confirmed the corrected handling of explicit unloading and retained callback senders.

- [F-001](review-code.md#round-17-f-001) — The initial mapping for the second status page was absent while the previous refresh awaited a different channel. The local reproduction held that connection gate and checked the ledger and routing table directly.
- [M-001](review-code.md#round-17-m-001) — Explain the difference between a prior work generation and two overlapping checks on the same work report. The code compares both boundaries.
- [M-002](review-code.md#round-17-m-002) — Use one exhaustive mapping for the reasons displayed for refused work and submissions.

The matching full suite and Dev installation remain open under G-001. Both are tracked separately from repairs.

<a id="event-77"></a>

### Event 77 — Bind each new page to its live listener

Commit ba939b0ac631fb434ef1320b77d9987771669b72 has tree 7609790a3b72694fc7de15b0e450d6f6933ecaa2 and source fingerprint 1746523544b5aeadb8fc8572b16b34d4df2906de2cb14cc1e2d59164e4305fac. Three Rust files changed.

- [F-001](review-code.md#round-17-f-001) — After releasing the picker lock, publish a macOS Feishu status page to the current listener. Reuse the existing route installation checks for ownership and liveness. This path makes no connection attempt. Keep background refresh for connections and other channels.
- [M-001](review-code.md#round-17-m-001) — Document the work-report boundary and when a matching reply may agree with the latest state. The registry change is a comment only.
- [M-002](review-code.md#round-17-m-002) — Share the reason mapping while keeping the idle and working transition decisions local to submission. An extracted comparison passed all 16 combinations of observation and working status, all seven refusal reasons and the existing transition test.

The held-connection case failed before this change. With the change, the first and second pages both had a sender before the other channel connected. The same four extracted tests passed with warnings denied, including the retained and removed callback checks. These checks used local connection slots and simulated network setup. The macOS 26 workflow (run 51914082529) and macOS 15 workflow (run 51914182494) select the same source.

<a id="event-78"></a>

### Event 78 — Local checks of ba939b0a

The isolated build, 5,129 frontend tests across 322 files and 402 script tests passed with 24 scripts skipped. The observer, observer tests and queue sources match the 75-test harness in [event 74](#event-74). The only later registry edit changes a comment. The four routing checks and the before-and-after comparisons are in [event 77](#event-77). Formatting, public hygiene, comment linting and the 24-scenario mapping passed.

<a id="event-79"></a>

### Event 79 — Round 18 — incremental FAIL

The [independent review](review-code.md#round-18) verified page binding and both maintenance items. It identified two later checks needed when configuration changes while work is pending.

- [F-001](review-code.md#round-18-f-001) — Status detail requests and card clicks could outlive the recipient authorization. The card action could activate the channel after the operator disabled it.
- [F-002](review-code.md#round-18-f-002) — A numbered command waiting for the previous listener could activate and backfill before dispatch rechecked authorization.

The isolated reproductions used in-memory effects. No messages were sent externally. The matching build and installation evidence is still tracked as G-001.

<a id="event-80"></a>

### Event 80 — Recheck Feishu recipients after waits

Commit 79ee4d4762dd2ac7b955346f12e9437439e43137 has tree 4a0d812ee766818b9d1fed625ba0a1394c4fa5aa and source fingerprint 78506ace3f5cf4227d3c721fcdc2bfe02279af9a07e32d155086e9caf6df322c. Three Rust files changed.

- [F-001](review-code.md#round-18-f-001) — Check the original Feishu recipient, app, secret, endpoint and enabled state before and after discovery and before sending details. Keep the original card acknowledgment and release the request guard even when the binding changes. A click activates the channel only while the original and current configurations allow activation.
- [F-002](review-code.md#round-18-f-002) — After waiting in listener order, check the sender and binding before activation and dispatch. Reuse that check at the submission boundary. Disabling auto-activation alone leaves ordinary delivery available.

The old handlers failed the delayed lookup and ordered activation cases. The revised handlers passed nine isolated command checks, eight callback cases and three extracted card tests. Network, storage and connection slots were simulated. Local review proceeds independently of the macOS 26 workflow (run 51917485179) and macOS 15 workflow (run 51917614415) for the same source.

<a id="event-81"></a>

### Event 81 — Local checks of 79ee4d47

The build, all 5,129 frontend tests across 322 files and 402 script tests passed with 24 script skips. The isolated CLI and interjection sources match the 75 passing tests and strict Clippy checks. The direct and card probes are recorded in [event 80](#event-80). Diff checks, formatting, public hygiene and added-comment checks passed. The tested tree and source fingerprint match the review inventory. The registration and command handlers remain subject to full native verification.

<a id="event-82"></a>

### Event 82 — Round 19 — incremental FAIL

The [independent review](review-code.md#round-19) verified the binding fixes. [F-001](review-code.md#round-19-f-001) affects inspection and withdrawal after an idle number leaves ordinary history. The isolated probe compared nine subsequent session endings with ten. At nine, withdrawal removed the old text from memory and disk. At ten, both controls reported a missing number and the next message included the old text. Without withdrawal, the normal merge worked in both cases. The probe used the real queue, parser and handlers with simulated CLI and channel endpoints. No new native verification was available at that point.

<a id="event-83"></a>

### Event 83 — Preserve pending queue controls on retained numbers

Commit f3212d788268987654587b662e2dee94591e7cf3 has tree 72b06ecc8195ca73b047f71b771075a9e7dbb51b and source fingerprint eae54fe69a95e3189a67734e533910b856f0026d70b6e111f4338c9eee4d9f3d. Three Rust files changed.

- [F-001](review-code.md#round-19-f-001) — Resolve the ordinary and retained parts of the Feishu registry in one snapshot. When a number is found only in the retained part, inspection and withdrawal address pending numbered entries from the original bot and sender. Neither operation opens a composer, connects to Codex or submits a turn. Numbered commands share the existing dispatch order and recheck the binding across activation.
- Keep unrelated pending entries, receipts and claimed batches intact. A failed save restores the order and receipt channels. The sender receives a withdrawal confirmation only after a successful save.

The isolated command probe used the real parser, registry, queue and handlers with simulated transport. After the tenth subsequent session end, withdrawal now removes the old input from memory and disk. A later submission contains only the new text. The no-withdrawal control still submits both entries in order. Rebinding, write failure, a different sender and a different agent with the same identifier were also checked. The queue harness passed 50 checks. The independent reviews started alongside the macOS 26 workflow (run 51920354457) and macOS 15 workflow (run 51920461262).

<a id="event-84"></a>

### Event 84 — Verification of f3212d78

The local build passed with 5,129 frontend tests across 322 files and 402 script tests, with 24 skipped. The native job (run 51920354457, job 160525903314) ran on macOS 26 arm64 with SDK 26.5. The library passed 15 tests. The main suite passed 5,696 with 15 ignored and one failure. The ordinary query without a body unexpectedly held the idle exit guard. All four new queue tests passed. The failed test prevented all-target Clippy from running. Local memory pressure also limited additional native checks. No installation on this revision was used for acceptance.

<a id="event-85"></a>

### Event 85 — Round 20 — incremental FAIL

The [independent review](review-code.md#round-20) found three linked delivery and control issues.

- [F-001](review-code.md#round-20-f-001) — The ordinary list still contains a recently retired registration. Resolving the ordinary row first bypasses sender filtering and durable withdrawal. The earlier obligation remains open.
- [F-002](review-code.md#round-20-f-002) — An ordinary numbered query without text now holds a guard during its reply. The original native regression and a local isolated counter both reproduced the change.
- [F-003](review-code.md#round-20-f-003) — After checkpointing an answer, a destructive edit can discard queued entries before the saved answer reaches its caller. The existing pre-checkpoint check cannot prevent that race.

The complete native verification and Dev installation remain open. The two command reproductions and local repair work continued without waiting for another Fork runner.

<a id="event-86"></a>

### Event 86 — Protect retained queues and prepared answers

Commit fbf61f6cb4e655d906ad65aa06929bc3f883df8b has tree 7bd7f039f05231b076a01e47be0f8f9aed38d8c2 and source fingerprint 0fbf80aea179f9b4300f3d7bfe545b547b0d1dbca1363223ff009e32d14997c0. Two Rust files changed.

- [F-001](review-code.md#round-20-f-001) and [the original control issue](review-code.md#round-19-f-001) — Prefer the retained registration even when the ordinary ended list still contains it. Check the bound sender, protect unrelated input and confirm a withdrawal only after the save succeeds.
- [F-002](review-code.md#round-20-f-002) — Keep listener order for numbered work. Acquire a guard before a submission waits and when a retained queue action resolves. An ordinary missing-number reply or generic composer request keeps its previous lifetime. The native regression assertion is unchanged.
- [F-003](review-code.md#round-20-f-003) — Exclude entries in a checkpointed answer from editable pending views, withdrawal and replacement. Keep their original receipts. An abandoned delivery releases them. Appends and later edits remain independent.

An isolated command probe reproduced both the disclosure after rebinding and the extra guard before repair. It then passed for zero, nine, ten and twenty later session endings. It exercised the original app and sender, another app, a different sender, a failed save and another agent sharing an identifier. Two answer tests failed before the fix and passed after it. The isolated rustc harness used previously built dependencies and passed 80 tests with one test thread. Clippy passed with warnings denied. Local machine-health reported memory pressure. The macOS 26 workflow (run 51923275934) and macOS 15 workflow (run 51923349371) selected the same code for the complete native checks.

<a id="event-87"></a>

### Event 87 — Verification of fbf61f6c

Local build and script checks passed with 402 successful script tests and 24 skips. The single-worker frontend run passed 5,128 tests and timed out on one desktop wide-block toolbar test. Repeating the same file with the original limits passed all 22 tests. The timed-out case took 685 ms on the repeat. The feature has no frontend changes. This result is a successful focused rerun and an incomplete full suite.

The isolated checks in [event 86](#event-86) passed. Two additional probes ran independently of runner allocation. One held the activation response open and observed no active request for a retained number. The other supplied an idle observation followed by an identified running turn before its start hook. The queue remained empty.

<a id="event-88"></a>

### Event 88 — Round 21 — incremental FAIL

The [independent review](review-code.md#round-21) confirmed retained lookup and the answer checkpoint. [F-001](review-code.md#round-21-f-001) requires holding the request through activation for a retained queue control. [F-002](review-code.md#round-21-f-002) requires using a confirmed running turn when local input races with the idle check. Both were reproduced locally before repair. Full native verification remains open.

<a id="event-89"></a>

### Event 89 — Protect queue controls and preserve intervening work

Commit 45cea7a8 fixes [F-001](review-code.md#round-21-f-001) and the remaining [request lifetime issue](review-code.md#round-20-f-002). A retained queue command acquires protection before its first asynchronous wait. Ordinary usage and unknown-number queries still leave the idle count unchanged. A late transition into retained history acquires protection at lookup.

For [F-002](review-code.md#round-21-f-002), only the command whose preflight identified the running turn may reserve its interjection before the working hook arrives. A competing check, a closed turn and a mismatched poll cannot use that evidence. A newer start hook can still establish normal working delivery. The original registration and activity time are preserved.

Commit 7a28b3dc translates three moved comments flagged by the full branch comparison. The candidate is `7a28b3dcaa39a833e9b32dcc800d204566379a46`, tree `52a0ce76af9d323bc2e1394c7fb0c08c035474d9`, source fingerprint `0a8dbf744982fc19774dd86a31c80ff7cdf6cfcb3d81c37985b0c520e1ff22bc`. All 23 changed paths were checked against 8f000417. The branch hygiene, comments, formatting and whitespace checks passed.

The isolated Rust suite passed 84 tests and strict Clippy. Six socket tests passed with a real Unix socket, WebSocket and queue in an isolated harness. The three added handler tests exercised both orders of a local start, duplicate events, mismatched polls and observations from another check. A separate activation probe passed before and after eviction with zero, nine, ten and twenty intervening endings. Its checks included sender binding, mixed sources and failed persistence.

The two temporary Fork workflows macOS 26 (run 51928117648) and macOS 15 (run 51928151147) pin the same revision and tree. Local reviews proceeded independently. No upstream workflow ran.

<a id="event-90"></a>

### Event 90 — Verification of 7a28b3dc

On this Mac, the complete frontend run passed 5,129 tests across 322 files. The build and 402 script tests passed with 24 script skips. An earlier run on 45cea7a8 timed out in a development capability probe. No test or timeout changed. [Event 89](#event-89) covers the isolated queue and socket tests.

The native job (run 51928117648, job 160550700506) passed 5,703 main and 15 library tests, with 15 ignored, and strict Clippy. The installation job (run 51928117648, job 160550700197) passed the Dev installation and three binary checks on the runner. Both used macOS 26 and SDK 26.5 on attempt 1 with limited build concurrency.

A separate full review identified an untested partial completion of a Codex answer. Two independent fixtures on the reviewed source expected an earlier ordinary receipt while a newer numbered message remained. Both received an empty channel list. The new revision must pass those regressions and complete binary verification before a live exercise.

<a id="event-91"></a>

### Event 91 — Round 22 — incremental FAIL

The [incremental review](review-code.md#round-22) closed both activation and competing-input findings. The independent full review and two new tests confirmed [F-001](review-code.md#round-22-f-001). Complete the ordinary receipt when the answer consumes the last ordinary item. Preserve later numbered text and the corresponding Feishu receipt across recovery.

<a id="event-92"></a>

### Event 92 — Settle receipts for a completed answer

Commit 1c97a0da addresses [F-001](review-code.md#round-22-f-001). Completing the last ordinary item now settles its ordinary channels even when a numbered append remains. The Feishu receipt stays with that later text. The existing rule for aggregating numbered receipts is unchanged. Recovery of a completed answer retains only channels that still have a pending source. There is no relaxation of the idle submission checks.

Both new regressions failed on 7a28b3dc and passed after the repair. They cover an earlier Slack input with or without an unnumbered Feishu message, and a mixed mobile and numbered answer followed by a different numbered sender. Both normal completion and recovery after a saved answer preserve the later sender's eligibility and refuse a claim by the old sender.

Commit 13be19c6 translates comments flagged in the full branch comparison. The reviewed revision is `13be19c6d665da4d8d71ce0a25ae9c527f591cae`, tree `a9510ea450b6d6489795da711feeb66ba96269d4`, source fingerprint `e8ca8282f645974780674d0b6636c0631db69c3dac3879754d6c9fa9668bfacb`. Only the queue module changed since the last review. The isolated Rust suite passed 86 tests with strict Clippy. The full branch passed formatting, hygiene, English comment and whitespace checks.

The macOS 26 (run 51931005207) and macOS 15 (run 51931095023) temporary Fork runs pin the same revision and tree. The independent review began without waiting for runner assignments.

<a id="event-93"></a>

### Event 93 — Verification of 13be19c6

The local build passed with 5,129 frontend tests in 322 files, 402 script tests and 24 skips. The three install script cases that timed out on 1c97a0da passed in the original time limits. See [event 92](#event-92) for the isolated Rust results.

Independent review identified a mixed receipt defect while the Fork jobs were in the queue. A new handler test and four more probes reproduced the missed read when earlier numbered input and later unnumbered input were consumed together. The probes covered hooks and completed answers before and after restoration. Four controls passed. No existing workflow was cancelled to start the repair.

<a id="event-94"></a>

### Event 94 — Round 23 — incremental FAIL

The [review](review-code.md#round-23) confirmed settlement and restoration of ordinary channels. [F-001](review-code.md#round-23-f-001) requires preserving the ordinary Feishu read when numbered and unnumbered entries are consumed together. The existing same-channel aggregation rule is unchanged, including the explicit expectation in daemon/runtime/mod.rs:8393.

<a id="event-95"></a>

### Event 95 — Preserve mixed reads

Commit 6baebf71 corrects [F-001](review-code.md#round-23-f-001). The receipt builder retains the existing indication that a consumed entry came from unnumbered Feishu input. That input keeps its ordinary channel read even in a batch containing a different sender's numbered input. A batch with only numbered Feishu input still requires a matching current recipient. A Slack entry cannot enable a Feishu read. There is no new wake path or persistence format.

The reviewed commit is `6baebf71448282246c8e7f638e40b9cf6d8efcfe`, tree `e895c49e82f63d0d98bdf4a30683d3b581d38509`, source fingerprint `66f831f7b8656c451f41b6cd7fb929ba18b391dcbbc660ecd8f3cc2ba63a6d44`. The three changed files affect the queue, the receipt sender and a regression test. Formatting, hygiene, comments and whitespace checks passed against the full branch.

The isolated Rust suite passed all 86 cases with strict Clippy. A separate dispatch harness passed all nine receipt cases, including the five failures from [event 93](#event-93). The checks used the real batch and receipt logic with simulated endpoints. The macOS 26 (run 51933732608) and macOS 15 (run 51933765804) Fork workflows target the same source. Both local reviews began independently of their assignment.

<a id="event-96"></a>

### Event 96 — Automated verification of 6baebf71

All three verification jobs completed successfully for [the same source and tree](#event-95). The Fork workflows ran independently. The unassigned copies cancelled by GitHub do not count as passes. No upstream run is claimed.

- Frontend (run 51933732608, job 160568404712), macOS 26 arm64, SDK 26.5, attempt 1. The build and 5,129 tests across 322 files passed. The script suite passed 401 with 25 skipped.
- Rust and Clippy (run 51933732608, job 160573771255), macOS 26 arm64, SDK 26.5, attempt 2. The main suite passed 5,706 with 15 ignored. The library passed 15. All 228 checked test names occurred as successful in the job log. All-target Clippy passed with warnings denied.
- Dev installation (run 51933765804, job 160573813030), macOS 15 arm64, SDK 26.2, attempt 2. The installer and all three binary checks succeeded. Both native jobs reported high runner load and limited compilation to two jobs.
- Local Mac, macOS 14.6.1. The build passed. Script tests passed 402 with 24 skipped. The full single-worker frontend run passed 5,129 tests in 322 files. See [event 95](#event-95) for the independent Rust checks. The local SDK is 15.2 so the full speech bridge build ran on the Fork.
- The Dev artifact SHA-256 was `c9211fb1d5ff5f4f5eb52d108586fbb1e886058dc0adef1c423d71efad25ebb8`. The extracted arm64 program was 77,939,216 bytes, SHA-256 `57f730d5ffddf74340e8faa2cbf68d5fdd1e0933b1075a8cc704618938b3e76e`. The commit, source, tree, workflow identity, attempt, signature and installed bytes matched. After one status probe timeout a fresh check confirmed matching build inputs. Help, Dev routing and relay smoke checks all passed under an isolated home. Only the isolated Dev installation changed.

All 21 automated scenarios and the installation checkpoint were checked before the terminal exercise. The two terminal cases and real idle interval are reserved for the final reviewed version.

<a id="event-97"></a>

### Event 97 — Round 24 — incremental PASS

The [incremental review](review-code.md#round-24) found no defects or outstanding maintenance. The mixed read regression and ten earlier verification obligations were resolved on 6baebf71. The signed Dev binary and test results in [event 96](#event-96) correspond to this source.

<a id="event-98"></a>

### Event 98 — Round 25 — complete PASS

The [fresh complete review](review-code.md#round-25) passed on 6baebf71 with all eight partitions and no findings, decisions, gaps or maintenance items. The checked source, automated results and installed program remain those of [event 96](#event-96). The real idle exercise remains a separate delivery requirement.

<a id="event-99"></a>

### Event 99 — Final acceptance on 6baebf71

The operator and maintainer verified the [reviewed Dev build](#event-96) on December 26, 2026, on macOS 14.6.1 arm64 with Codex CLI 0.180.0. All times below use UTC+08:00. The tmux client resumed an existing conversation with three earlier turns. A regular terminal opened a fresh conversation. Each client learned a different random word in its preparation turn and stayed open. The test used real elapsed time with no changes to timestamps or clocks.

| Observation | Resumed tmux (10) | Fresh regular terminal (11) |
| --- | --- | --- |
| Preparation completed | 19:45:51 | 19:45:51 |
| Inactive at 20:51:08 before the query | 3,917 seconds | 3,917 seconds |
| Operator's Feishu status list | Available under 10 | Available under 11 |
| Remote turn start and prior inactivity | 20:58:43 after 4,372 seconds | 20:58:56 after 4,385 seconds |
| Submission and confirmed-start receipts | 20:58:44 and 20:58:49 | 20:58:56 and 20:59:05 |
| Remote turn completed | 21:02:37 | 21:02:37 |
| Local input and completion | 21:05:26 to 21:15:08 | 21:05:27 to 21:14:04 |
| Turns and user inputs after preparation, status, remote and local | 4, 4, 5, 6 | 1, 1, 2, 3 |

The initial idle observation and the pre-query observation were 3,838.48 seconds apart on the monotonic clock. Both ordinary registrations had expired without a dedicated PID. The Codex server still reported each thread as loaded, idle and able to accept input. The post-query observation at 20:57:30 confirmed unchanged numbers, thread identities, activity times, histories and input counts.

The operator sent the same message body once to each number without either word. Feishu showed submission followed by confirmation of a new turn in each case. The daemon recorded both deliveries in that order. Each original terminal displayed progress automatically. Each thread gained one user input with the exact body and one completed turn. The two client identifiers differed. Each reply contained its own word and omitted the other word.

Typing in each original terminal added exactly one more input and one completed turn with the expected response. All prior history entries remained unchanged. Both clients returned to idle. The tmux session recovered from model request timeouts during remote continuation. Two closing card calls in its later local turn timed out before a successful call. Neither interruption caused additional user inputs or turns. Both clients exited and the dedicated Dev services stopped with zero active requests.

**Result** — S7.1, S7.2 and S7.3 passed on 6baebf71. Together with the 21 automated scenarios in [event 96](#event-96) and the [complete review](review-code.md#round-25), this completes all 24 scenarios. Earlier observations in [live-results.md](live-results.md) remain historical.
