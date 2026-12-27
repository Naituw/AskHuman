# Code review record for Feishu continuation

> **Reading this record.** Each report describes the code and evidence available at the time of that review. Fingerprints identify the original review inputs before publication. File paths in the reports refer to the indicated revision. The [final Mac exercise](implementation.md#event-99) took place after round 25.

## Pre-integration review status

- **Latest review**: [Round 25 — complete PASS](#round-25)
- **Latest scope / code state**: complete at 6baebf71448282246c8e7f638e40b9cf6d8efcfe
- **Final complete review**: PASS in round 25
- **Implementation delivery**: [implementation.md](implementation.md)
- **Archive validation**: passed

## Review Rounds

<a id="round-1"></a>

### Round 1 — complete FAIL

Reviewed 9d8b2d8bf28a711dae10f7ce49cd98a94f01f6b4 with fingerprint `sha256:0d9f9bf5582a26d20ebfe45314ca62aea6927e1f784771a79a50283f89f7857d`. [Implementation treatment](implementation.md#event-12). [Repair](implementation.md#event-13) and [follow-up](implementation.md#event-14). [Build](implementation.md#event-15) and [acceptance](implementation.md#event-16).

<a id="round-1-f-001"></a>
<a id="round-1-f-002"></a>
<a id="round-1-f-003"></a>
<a id="round-1-f-004"></a>
<a id="round-1-f-005"></a>
<a id="round-1-f-006"></a>
<a id="round-1-f-007"></a>
<a id="round-1-f-008"></a>
<a id="round-1-f-009"></a>

#### Verdict

**FAIL** — 9 attributable defects require repair. P0 0, P1 2, P2 3, P3 4.

#### Scope

- Default selector for 2026-1220-2232mg-feishu-idle-codex-cli at 9d8b2d8bf28a711dae10f7ce49cd98a94f01f6b4 against upstream/main, merge base 8f000417d0134c383e50cd699ebf524480480525. 10 committed Rust files reviewed (3 added, remainder modified), no local changes.
- Complete feature sha256:0d9f9bf5582a26d20ebfe45314ca62aea6927e1f784771a79a50283f89f7857d. The review scope excludes only implementation.md and review-code.md.
- complete review. All evidence checked afresh without reuse. Reviewer decisions. Isolated primary and independent authorization/trust specialist covered scope, contracts, behavior, risk and verification. The coordinator checked the test and real-device evidence.
- Direct chat and native input activate trust, persistence, asynchronous delivery, sensitive data and compatibility checks. COMMON and CHANGE apply throughout. Other language overlays have no changed runtime in this Rust-only selection.
- LOG complete across P-001, P-005 for command flow and exact turn attribution. Evidence includes idle.rs:179,233,261, idle_tests.rs:165-378.
- BUS complete across P-002, P-006, P-007 for message identity, status and receipts. Evidence includes agents/registry.rs:206,1375,2267,2436, feishu_cli.rs:35,78, runtime/select.rs:304,1013.
- SEC complete across P-001, P-003, P-004 for authorized sender, local profiles and persistence. Evidence includes agents/codex_cli.rs:68, idle.rs:37,63,128, development/session.rs:601.
- CON complete across P-002, P-004, P-005 for claim races, registry transitions and in-flight work. Evidence includes feishu_cli.rs:96-203, agents/registry.rs:501, inbound.rs:640.
- ROB complete across P-003, P-005, P-006 for malformed data and transport errors. Evidence includes feishu_cli.rs:218,262,283, feishu/client.rs:212,276.
- PER complete across P-002, P-005 for loaded pagination and bounded history checks. Evidence includes idle.rs:179,233,261, idle_tests.rs:165-378.
- MAI complete across P-001, P-005, P-007 for separation of new control, observer and shared delivery. Evidence includes inbound.rs:534,654, daemon/request.rs:1291, agents/interject.rs:416, codex_desktop/launch.rs:17.
- LANG-RUST complete across P-003, P-005, P-006 for ownership, fallible IO and Tokio lifetimes. Evidence includes idle.rs:179,233,261, idle_tests.rs:165-378.

#### Findings

[F-001][P1] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:165 — Message identity is claimed after target selection. An unknown number becomes assigned, or a non-CLI delivery precedes restart and renumbering. The event returns with the same ID. A previously rejected or delivered command can start a different CLI conversation. RC-001 variant search complete. inbound.rs:430-439,640, agents/registry.rs:501-511, feishu/ws.rs:259. Only the reverse direction has a marker at entry.

[F-002][P1] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:13 — Legacy Dev can fall back to the daily service. A Dev with only an enabled marker has a registration without a prepared binding. The same thread is loaded in the account home. A test command can reach daily state. RC-002 variant search complete. development/session.rs:47-59,601, development/routing.rs:313,925, paths.rs:627. Project Dev blocks fallback. Both status and submit use home_for.

[F-003][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:13 — Default-only lookup loses configured CLI profiles. The registered thread is loaded only under an enabled extra System profile. The number disappears on expiry and direct input is refused. RC-003 variant search complete. integrations/agent_profiles.rs:471,719, paths.rs:312-334, feishu_cli.rs:78,200. The default profile works. Temporary installation overrides do not follow async calls.

[F-004][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:197 — A stale working flag hides a completed turn. An ordinary Ask registers activity without a subsequent Stop hook. The terminal is waiting but the registry still says working. The message queues without a consumer instead of starting a turn. RC-004 variant search complete. integrations/agent_stop.rs:292, daemon/runtime/mod.rs:4050, agents/registry.rs:1445, inbound.rs:640. Genuine working calls still require their queue and immediate receipts.

[F-005][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:23 — Desktop queue delivery can be intercepted. A queue-capable Desktop registration lacks a legacy IPC marker. An otherwise supported numbered command is refused by the CLI branch. RC-005 variant search complete. codex_desktop/runtime.rs:51, daemon/runtime/task_launch.rs:438, agent_control.rs:494, codex_desktop/launch.rs:17. Marked Desktop and non-numbered paths retain delivery.

[F-006][P3] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:64 — TTL reordering drops a visible number beyond the card limit. The first of 21 idle entries crosses the PID-less threshold and is appended after the others. A successful card leaves no way to discover that number. RC-006 variant search complete. agents/registry.rs:2318, select.rs:138,354, inbound.rs:1855-1879. Smaller lists and the text fallback display the match.

[F-007][P3] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:79 — Mixed registration snapshots can omit a number. One thread expires during the lookup of another, or an evicted entry revives between the two target reads. A valid thread is missing from both sets for that command. RC-007 variant search complete. feishu_cli.rs:35,93, daemon/runtime/mod.rs:1614, agents/registry.rs:1375. A prior retired entry becoming active has a separate precedence check.

[F-008][P3] src-tauri/src/agents/codex_cli/idle.rs:248 — Malformed confirmation evidence keeps the timer alive. The history response contains a null turn, invalid items or duplicate matching input IDs. Up to nine extra reads can follow invalid evidence and change the reported outcome. RC-008 variant search complete. idle.rs:116-125,261, idle_tests.rs:337. Transport loss and wrong-thread results stop. Valid stale or empty evidence may wait.

[F-009][P3] src-tauri/src/feishu/client.rs:247 — Unparseable client refusals are treated as transient. The message endpoint returns 403 or 429 with no usable business code. An explicit refusal can trigger an extra receipt request. RC-009 variant search complete. feishu/client.rs:188,506, feishu/mod.rs:115. Coded rate limits stop. Plain text uses one attempt and existing cards use the shared predicate.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete assessment of NEED-001 through NEED-007, CON-001 through CON-003, DEC-001 through DEC-003 and OUT-001 through OUT-003. Review coverage measures inspection. Defects above remain binding.

- P-001 (specialist:authorization/trust) / C-001 REQ-001, NFR-001 — Authorization and routing. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:401, feishu_cli.rs:125.
- P-002 (primary) / C-002 REQ-002 — Daemon numbering and visible status. agents/registry.rs:206,1375,2267,2436, feishu_cli.rs:35,78, runtime/select.rs:304,1013.
- P-003 (specialist:authorization/trust) / C-003 REQ-002, REQ-003, NFR-001 — Local profile and thread authority. agents/codex_cli.rs:68, idle.rs:37,63,128, development/session.rs:601.
- P-004 (specialist:authorization/trust) / C-004 NFR-001, REQ-005 — One delivery per message. feishu_cli.rs:96-203, agents/registry.rs:501, inbound.rs:640.
- P-005 (primary) / C-005 REQ-003, REQ-004 — Start and attribution. idle.rs:179,233,261, idle_tests.rs:165-378.
- P-006 (primary) / C-006 REQ-004, REQ-005 — Receipt accuracy and ordering. feishu_cli.rs:218,262,283, feishu/client.rs:212,276.
- P-007 (primary) / C-007 REQ-005, NFR-001 — Preserve other deliveries. inbound.rs:534,654, daemon/request.rs:1291, agents/interject.rs:416, codex_desktop/launch.rs:17.
- P-008 (primary) / C-008 NFR-002, REQ-003 — Terminal continuity and acceptance. live-results.md, T06 and T07, arm64 workflow proof.

#### Verification Summary

- git --no-optional-locks diff --check upstream/main...HEAD (local read-only, passed)
- rustfmt --edition 2021 --config skip_children=true --check src-tauri/src/agents/codex_cli.rs src-tauri/src/agents/codex_cli/idle.rs src-tauri/src/agents/codex_cli/idle_tests.rs src-tauri/src/agents/registry.rs src-tauri/src/channels/feishu.rs src-tauri/src/daemon/runtime/inbound.rs src-tauri/src/daemon/runtime/inbound/feishu_cli.rs src-tauri/src/daemon/runtime/select.rs src-tauri/src/feishu/client.rs src-tauri/src/feishu/router.rs (local read-only, passed)
- Fork arm64 run 50768592082 passed pnpm install --frozen-lockfile, pnpm build and pnpm test. 5,129 frontend and 401 scripts passed, 25 skipped on job 156793776515.
- Fork arm64 ran cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast and cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings. 5,509 main and 15 library passed, 15 ignored. Clippy passed on job 156675308929.
- Fork arm64 ran ./scripts/install.sh and three smoke checks. Job 156710474144 passed. Supplemental Intel frontend attempts were cancelled. The macOS 15 supplement only completed installation.
- Independent Dev on macOS, same source. Both terminal modes passed status after 3,750 seconds, numbered remote continuation, two receipts, recall and local input. The exercise used one prepared Dev profile. See live-results.md.

All mandatory checks accounted for. The primary and specialist traced the source in place. Coordinator checks preserved HEAD, index and worktree. Full builds ran on the Fork because the host SDK lacks required Swift interfaces.

#### Coverage Gaps

No separate evidence gap or pending scenario decision. Open obligations follow the findings in order.

O1-001 (F-001) Verify original message identity before any target transition, including unknown to CLI and non-CLI to CLI, concurrent repeats and distinct sends.

O1-002 (F-002) Prove every unbound Dev mode excludes system services and a bound Dev can reach only its own prepared profile.

O1-003 (F-003) Establish list and send behavior for default, extra, disabled and ambiguous homes with the original thread identity.

O1-004 (F-004) Trace stale working registrations through status and send, including actually active, pending and ended controls.

O1-005 (F-005) Establish that marked and queue-only Desktop registrations keep their existing delivery behavior.

O1-006 (F-006) Verify final rendered discovery, callback identity and fallback for available sessions on both sides of the card limit.

O1-007 (F-007) Verify consistent discovery and direct lookup across expiry, revival and eviction without changing the ordinary registry.

O1-008 (F-008) Distinguish malformed confirmation data from valid temporary absence and verify read counts, outcome and single submission.

O1-009 (F-009) Verify both idle notices handle client refusals and transient failures according to their delivery policy without resubmission.

[Next review](#round-2).

<a id="round-2"></a>

### Round 2 — incremental FAIL

Reviewed 9a915df3febb6f1287e7bbcc1aba790d7a7b3ee6 with fingerprint `sha256:d69a8a93d9fca99e7c999ef62c2a06304154f02eb4208625b516d849e03e3c97`. [Implementation treatment](implementation.md#event-17). [Repair](implementation.md#event-18). [Build](implementation.md#event-19) and [acceptance](implementation.md#event-20). [Previous review](#round-1).

<a id="round-2-f-001"></a>
<a id="round-2-f-002"></a>
<a id="round-2-f-003"></a>
<a id="round-2-f-004"></a>
<a id="round-2-f-005"></a>

#### Verdict

**FAIL** — The following demonstrated failures require repair. P0 0, P1 1, P2 4, P3 0.

#### Scope

- Default selection at the AskHuman worktree root, branch 2026-1220-2232mg-feishu-idle-codex-cli, HEAD 9a915df3febb6f1287e7bbcc1aba790d7a7b3ee6. Base upstream/main and merge base 8f000417d0134c383e50cd699ebf524480480525. Commit and parent selectors do not apply. 10 files reviewed (3 added, remainder modified), all committed. Staged, unstaged and untracked counts are zero.
- Complete feature selection under the feature directory. Fingerprint sha256:d69a8a93d9fca99e7c999ef62c2a06304154f02eb4208625b516d849e03e3c97. The review scope excludes only implementation.md and review-code.md.
- incremental scope from sha256:0d9f9bf5582a26d20ebfe45314ca62aea6927e1f784771a79a50283f89f7857d. Seven changed files affect all eight partitions. Their shared dispatch and status consumers extend the scope to the channel, router and selection code. No reused evidence. Isolated primary review and independent authorization/trust review covered scope, contracts, behavior, risks and verification. Reviewer decision mode.
- Native input from a remote sender triggers trust, parsing, persistence, concurrency, filesystem, networking, privacy and error-handling checks. COMMON and CHANGE apply throughout. Other language overlays have no changed runtime in this Rust-only selection.
- LOG complete on P-001, P-005 for command flow and exact turn attribution. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:465, feishu_cli.rs:230.
- BUS complete on P-002, P-006, P-007 for message identity, status and receipts. agents/registry.rs:206,1375,2267, feishu_cli.rs:67,114, inbound.rs:20,41, runtime/select.rs:304,1013.
- SEC complete on P-001, P-003, P-004 for authorized sender, local profiles and persistence. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:465, feishu_cli.rs:230.
- CON complete on P-002, P-004, P-005 for claim races, registry transitions and in-flight work. agents/registry.rs:206,1375,2267, feishu_cli.rs:67,114, inbound.rs:20,41, runtime/select.rs:304,1013.
- ROB complete on P-003, P-005, P-006 for malformed data and transport errors. feishu_cli.rs:9, agents/codex_cli.rs:70, idle.rs:64,100,127,183.
- PER complete on P-002, P-005 for loaded pagination and bounded history checks. agents/registry.rs:206,1375,2267, feishu_cli.rs:67,114, inbound.rs:20,41, runtime/select.rs:304,1013.
- MAI complete on P-001, P-005, P-007 for separation of new control, observer and shared delivery. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:465, feishu_cli.rs:230.
- LANG-RUST complete on P-003, P-005, P-006 for ownership, fallible IO and Tokio lifetimes. feishu_cli.rs:9, agents/codex_cli.rs:70, idle.rs:64,100,127,183.

#### Findings

[F-001][P1] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:33 — Profile discovery treats enumeration errors as an empty configuration. An enabled extra service and the default service both load the same thread, then the profile file becomes unreadable. Both lookups see only the default owner. The command can reach a service whose exclusive ownership has not been established. RC-001 search complete. integrations/agent_profiles.rs:266-288,471-481 discards parse, read and directory access errors. feishu_cli.rs:118-151,292-304 trusts this list for display, dispatch and revalidation. idle.rs:100-138 correctly rejects two visible owners. Genuine absence, disabled profiles and bound Dev are separate controls.

[F-002][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:323 — Working fallback can queue an input after verified idle availability is lost. A stale working row is displayed as idle. The thread then disappears from the valid loaded list, or thread/read explicitly reports notLoaded. The sender gets a queue count. A later hook can consume a message that should have been refused. RC-002 search complete. idle.rs:79-90,127-138 returns Unloaded. agent_control.rs:485-490 and inbound.rs:704-713 use the stale record. agents/interject.rs:476-498,619-635 permits subsequent consumption. Actual active work and ordinary working sessions without an observable service need their existing delivery.

[F-003][P2] src-tauri/src/daemon/runtime/inbound.rs:54 — Sibling status pages can evict their own View actions. With 19 unsubmitted input cards, sending two successful pages for 21 sessions brings the channel over its 20-entry soft limit. The first page cannot resolve its actions even though delivery succeeded. RC-003 search complete. runtime/select.rs:8-34,184-198,304-323 evicts the first ordinary picker. runtime/mod.rs:980 defines the limit. select.rs:688-705,961-974 requires the missing message ID. A list with 401 entries fails without input cards. With 18 inputs and two pages the entries survive. Failed pages use text and occupy no slot.

[F-004][P2] src-tauri/src/agents/codex_cli/idle.rs:317 — Confirmation does not validate the turn status. A full snapshot has the matching client ID and a numeric, null or queued turn status. The client can report a start or keep reading after invalid evidence. RC-004 search complete. idle.rs:163-181,317-347 accepts the ID and items without checking the status. An empty items list then allows another read. At 268 whitespace-only IDs can also permit a provisional notice. Malformed items, duplicates and wrong threads stop, valid lagging history allows further reads.

[F-005][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:306 — Idle exit ignores in-flight Feishu work. Activity mode reaches its idle check while a request is waiting for a service query or for detached confirmation and the final receipt. The daemon can stop after reservation, losing the request or its outcome while suppressing a replay. RC-005 search complete. feishu/ws.rs:259-264 acknowledges the event. feishu_cli.rs:251,306-315 claims it before awaiting service work. runtime/mod.rs:105-138,1491-1509,1726-1752 does not count these operations. The status query also awaits service work. Other active connections, working agents or keepalive prevent this idle exit.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete assessment of NEED-001 through NEED-007, CON-001 through CON-003, DEC-001 through DEC-003 and OUT-001 through OUT-003. All task scenarios mapped to verification evidence.

- P-001 (specialist:authorization/trust) / C-001 REQ-001, NFR-001 — Only authorized numbered Feishu direct text can use idle CLI dispatch and pending answers stay separate. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:465, feishu_cli.rs:230. Sender, conversation kind and parsed command remain checked before routing. Existing loose answers cannot intercept this command.
- P-002 (primary) / C-002 REQ-002 — The daemon retains CLI numbers and Feishu presents the full available set under the correct identities. agents/registry.rs:206,1375,2267, feishu_cli.rs:67,114, inbound.rs:20,41, runtime/select.rs:304,1013. The locked snapshot and revival keep stable numbers. A successful page can lose its callback under input-card pressure.
- P-003 (specialist:authorization/trust) / C-003 REQ-002, REQ-003, NFR-001 — Only the original loaded CLI on a unique permitted service can receive the new turn. feishu_cli.rs:9, agents/codex_cli.rs:70, idle.rs:64,100,127,183. Dev cannot reach an unbound System service. An incomplete System enumeration can falsely prove ownership.
- P-004 (specialist:authorization/trust) / C-004 NFR-001, REQ-005 — One authorized Feishu message identity permits one dispatch even as targets change. feishu_cli.rs:164,230, agents/registry.rs:501, inbound.rs:598. The event marker precedes lookup. Duplicate deliveries, concurrent callers and reassigned numbers were traced through the queue and claim.
- P-005 (primary) / C-005 REQ-003, REQ-004 — Submit one input and credit a start only from the initiating client ID on the acknowledged turn. idle.rs:183,231,286,317, idle_tests.rs scripted server and time controls. A single turn/start is followed by bounded reads. Invalid turn status and service loss still break the required outcomes.
- P-006 (primary) / C-006 REQ-004, REQ-005 — Distinguish submission, verified outcomes, refusal and uncertainty while preserving working receipts. feishu_cli.rs:302,359, feishu/client.rs:27,264,301. Two distinct notice identifiers and one bounded retry preserve the notification order. The in-flight work does not prevent automatic idle exit.
- P-007 (primary) / C-007 REQ-005, NFR-001 — Keep other clients, channels, questions, approvals and delivery methods on their established routes. inbound.rs:598,718, daemon/request.rs:1291, agents/interject.rs:416, codex_desktop/launch.rs:17. Desktop and other channels retain their routes. An unloaded target with a stale working label can still be queued.
- P-008 (primary) / C-008 NFR-002, REQ-003 — The same terminal must show progress, preserve context and accept the next local input after long inactivity. live-results.md, T06 and T07, host evidence and arm64 workflow. The regular terminal and resumed tmux client returned their own words on the original threads. Both accepted local input after the remote turn.

O1-001 (F-001) verified. feishu_cli.rs:164,230 — atomic marker creation precedes target resolution. Unknown and non-CLI first deliveries, CLI replay after reassignment, concurrent claims and distinct event IDs are covered.

O1-002 (F-002) verified. feishu_cli.rs:9-35 and dev_instance.rs:19-45 — legacy and project Dev select prepared native profiles only. Both unbound controls and the real isolated binding are covered.

O1-003 (F-003) unresolved. integrations/agent_profiles.rs:266-288,471-481 discards parse, read and directory access errors. feishu_cli.rs:118-151,292-304 trusts this list for display, dispatch and revalidation. idle.rs:100-138 correctly rejects two visible owners. Genuine absence, disabled profiles and bound Dev are separate controls.

O1-004 (F-004) unresolved. idle.rs:79-90,127-138 returns Unloaded. agent_control.rs:485-490 and inbound.rs:704-713 use the stale record. agents/interject.rs:476-498,619-635 permits subsequent consumption. Actual active work and ordinary working sessions without an observable service need their existing delivery.

O1-005 (F-005) verified. feishu_cli.rs:40,273 and codex_desktop/launch.rs:17 — marker and native queue checks return existing targets to the original delivery route.

O1-006 (F-006) unresolved. runtime/select.rs:8-34,184-198,304-323 evicts the first ordinary picker. runtime/mod.rs:980 defines the limit. select.rs:688-705,961-974 requires the missing message ID. A list with 401 entries fails without input cards. With 18 inputs and two pages the entries survive. Failed pages use text and occupy no slot.

O1-007 (F-007) verified. agents/registry.rs:2267 and feishu_cli.rs:59,114 — one locked snapshot supplies each list and lookup. Expiry inside a lookup, revival and history trimming retain the appropriate identities.

O1-008 (F-008) unresolved. idle.rs:163-181,317-347 accepts the ID and items without checking the status. An empty items list then allows another read. At 268 whitespace-only IDs can also permit a provisional notice. Malformed items, duplicates and wrong threads stop, valid lagging history allows further reads.

O1-009 (F-009) verified. feishu/client.rs:27,264,301 — uncoded 403 and 429 and coded rate limits stop. Transient failures reuse the notice UUID once. Ordinary text has no added retry.

#### Verification Summary

- git --no-optional-locks diff --check upstream/main...HEAD (local read-only, passed)
- rustfmt --edition 2021 --config skip_children=true --check src-tauri/src/agents/codex_cli.rs src-tauri/src/agents/codex_cli/idle.rs src-tauri/src/agents/codex_cli/idle_tests.rs src-tauri/src/agents/registry.rs src-tauri/src/channels/feishu.rs src-tauri/src/daemon/runtime/inbound.rs src-tauri/src/daemon/runtime/inbound/feishu_cli.rs src-tauri/src/daemon/runtime/select.rs src-tauri/src/feishu/client.rs src-tauri/src/feishu/router.rs (local read-only, passed)
- Fork arm64 run 50855262195, job 157079056891, SDK 26.5. The pinned source and tree checks, pnpm install --frozen-lockfile, pnpm build and pnpm test passed. All 5,129 frontend tests and 401 script tests passed, 25 script tests skipped. The alternate macOS 15 jobs did not acquire runners.
- Fork arm64 job 157026431341 ran node scripts/machine-health.mjs before cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast and cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings. Parallelism was limited under load. 5,532 main and 15 library tests passed, 15 ignored. Clippy passed.
- Fork arm64 job 156962439268 ran ./scripts/install.sh on the isolated Dev target. Installation, signature and three smoke checks passed. The independent Mac Dev checkout matched the archive, binary and source fingerprints.
- Real Mac Dev on the pinned source with Codex CLI 0.179.0. Both terminal modes passed discovery after at least 3,690 idle seconds, one remote input, receipts in order, recall, automatic progress and subsequent local typing. See the fourth exercise in live-results.md.

Reviewer inspection was read-only. Coordinator checks preserved HEAD, index and worktree. The native and frontend suites ran on the Fork. The local SDK lacks Swift interfaces required by the existing bridge. No mandatory check omitted.

#### Coverage Gaps

No separate gap or pending scenario decision. The following obligations remain.

O2-001 (F-001) Verify that failure to enumerate enabled profiles or inspect their roots cannot establish sole ownership at list, dispatch or revalidation. Check true absence and disabled controls.

O2-002 (F-002) Trace disappearance after confirmed idle, explicit unload and genuine new work through the final receipt and queue, including an ordinary working CLI with no shared service.

O2-003 (F-003) Verify that every successfully delivered page in a status response remains actionable under picker pressure while preserving pending compose cards and isolated failed-page text.

O2-004 (F-004) Verify history state and identifier validity before attributing a start or continuing reads. Cover valid late evidence and malformed acknowledgements.

O2-005 (F-005) Check idle-exit decisions throughout active Feishu status, submission, confirmation and receipt work, including errors and cancellation, without extending passive listening.

[Next review](#round-3).

<a id="round-3"></a>

### Round 3 — incremental FAIL

Reviewed e832887600c0b626c6cd325a361b3b92f0e21859 with fingerprint `sha256:54297195770442f60f9de33223c31bcb78a49590a19dfffe55d136331851a625`. [Implementation treatment](implementation.md#event-21). [Repair](implementation.md#event-22). [Build](implementation.md#event-23) and [acceptance](implementation.md#event-24). [Previous review](#round-2).

<a id="round-3-f-001"></a>
<a id="round-3-f-002"></a>
<a id="round-3-f-003"></a>

#### Verdict

**FAIL** — The following demonstrated failures require repair. P0 0, P1 0, P2 1, P3 2.

#### Scope

- Default selection at the AskHuman worktree root, branch 2026-1220-2232mg-feishu-idle-codex-cli, HEAD e832887600c0b626c6cd325a361b3b92f0e21859. Base upstream/main and merge base 8f000417d0134c383e50cd699ebf524480480525. Commit and parent selectors do not apply. 12 files reviewed (3 added, remainder modified), all committed. Staged, unstaged and untracked counts are zero.
- Complete feature selection under the feature directory. Fingerprint sha256:54297195770442f60f9de33223c31bcb78a49590a19dfffe55d136331851a625. The review scope excludes only implementation.md and review-code.md.
- incremental scope from sha256:d69a8a93d9fca99e7c999ef62c2a06304154f02eb4208625b516d849e03e3c97. Nine changed files affect all eight partitions through shared registration, status, delivery and receipt paths, including three unchanged transport and parsing files. No reused evidence. Isolated primary review and independent authorization/trust review covered scope, contracts, behavior, risks and verification. Reviewer decision mode.
- Native input from a remote sender triggers trust, parsing, persistence, concurrency, filesystem, networking, privacy and error-handling checks. COMMON and CHANGE apply throughout. Other language overlays have no changed runtime in this Rust-only selection.
- LOG complete on P-001, P-005 for command flow and exact turn attribution. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,469, feishu_cli.rs:208,262.
- BUS complete on P-002, P-006, P-007 for message identity, status and receipts. agents/registry.rs:203,2285,2298,2504, feishu_cli.rs:68,115, inbound.rs:20,41, runtime/select.rs:8,1027.
- SEC complete on P-001, P-003, P-004 for authorized sender, local profiles and persistence. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,469, feishu_cli.rs:208,262.
- CON complete on P-002, P-004, P-005 for claim races, registry transitions and in-flight work. agents/registry.rs:203,2285,2298,2504, feishu_cli.rs:68,115, inbound.rs:20,41, runtime/select.rs:8,1027.
- ROB complete on P-003, P-005, P-006 for malformed data and transport errors. agent_profiles.rs:490,498, feishu_cli.rs:11,24,315,320, agents/codex_cli.rs:69, idle.rs:44,71,107,134.
- PER complete on P-002, P-005 for loaded pagination and bounded history checks. agents/registry.rs:203,2285,2298,2504, feishu_cli.rs:68,115, inbound.rs:20,41, runtime/select.rs:8,1027.
- MAI complete on P-001, P-005, P-007 for separation of new control, observer and shared delivery. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,469, feishu_cli.rs:208,262.
- LANG-RUST complete on P-003, P-005, P-006 for ownership, fallible IO and Tokio lifetimes. agent_profiles.rs:490,498, feishu_cli.rs:11,24,315,320, agents/codex_cli.rs:69, idle.rs:44,71,107,134.

#### Findings

[F-001][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:361 — A stale work report survives explicit unloading or idle verification followed by a failed final check. A service lists a working registration but thread/read reports notLoaded. A later independent message sees a missing service or an unrelated list, with no new work. The stale label can then queue text that should have been refused, leaving it for a later turn. RC-001 search complete. idle.rs:71-97,148-167 and feishu_cli.rs:153-168,319-384 lose this observation in both status and direct input. The test at feishu_cli.rs:539 stops after the first refusal. Verified idle loss and ordinary clients without a shared service have separate controls at 481 and 643. The queue write at inbound.rs:737-745 remains reachable. A finished preflight followed by a profile read failure also returns at feishu_cli.rs:325 before recording the idle observation at 339. A new work report must supersede old evidence.

[F-002][P3] src-tauri/src/daemon/runtime/inbound.rs:751 — An in-flight read receipt can be interrupted by automatic idle exit. A queued message is consumed. The IPC request ends and the agent finishes while the Feishu read notification is still awaiting a response past a short configured idle interval. An automatic shutdown can suppress the read notification. RC-002 search complete. runtime/mod.rs:2036-2050,2102 hands both consumption paths to inbound.rs:751-790. The guard at inbound.rs:624 ends on queueing. The detached read notification has no new guard. runtime/mod.rs:90-135,1512-1534 permits a one-second idle period while feishu/client.rs:138 allows a 30-second request. Idle starts, status and immediate detached replies are separately guarded.

[F-003][P3] src-tauri/src/daemon/runtime/select.rs:321 — A status page without a usable callback ID suppresses its own fallback. The middle card of a multipage response gets a successful Feishu envelope without a message ID. No action can resolve that card and the response omits its text fallback. RC-003 search complete. feishu/client.rs:287-292 returns an empty string for absent, null or non-text message_id. runtime/select.rs:230-233,321-340 registers that key, yet feishu/router.rs:240-251 drops empty callback IDs. inbound.rs:54-87 sends no replacement text. Valid IDs and explicit errors use different branches. channels/confirm.rs:664-669 treats missing identity as a failure.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete assessment of NEED-001 through NEED-007, CON-001 through CON-003, DEC-001 through DEC-003 and OUT-001 through OUT-003. All task scenarios mapped to verification evidence.

- P-001 (specialist:authorization/trust) / C-001 REQ-001, NFR-001 — Only authorized numbered Feishu direct text can use idle CLI dispatch and pending answers stay separate. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,469, feishu_cli.rs:208,262. Direct text follows the existing parser and sender checks. A numbered command is isolated from loose card and plain-text replies. Revalidation checks the current sender, session and pending requests before a write.
- P-002 (primary) / C-002 REQ-002 — The daemon retains CLI numbers and Feishu presents the full available set under the correct identities. agents/registry.rs:203,2285,2298,2504, feishu_cli.rs:68,115, inbound.rs:20,41, runtime/select.rs:8,1027. The registry retains evicted CLI numbers with no transcript and captures both sets together. The page group protects all valid callback entries across 401 rows and 19 pending inputs. A missing message ID is still accepted as a callback key (F-003).
- P-003 (specialist:authorization/trust) / C-003 REQ-002, REQ-003, NFR-001 — Only the original loaded CLI on a unique permitted service can receive the new turn. agent_profiles.rs:490,498, feishu_cli.rs:11,24,315,320, agents/codex_cli.rs:69, idle.rs:44,71,107,134. Profile errors propagate through enumeration and final checks. Extra homes, ambiguity, nonexistent roots and unbound Dev are covered. An ownership check that ends in refusal can still lose evidence needed for subsequent commands (F-001).
- P-004 (specialist:authorization/trust) / C-004 NFR-001, REQ-005 — One authorized Feishu message identity permits one dispatch even as targets change. feishu_cli.rs:179,187,253,274, inbound.rs:488. The private marker is created exclusively before interpreting the number. Tests include competing attempts, unassigned or reassigned numbers, changed state and intentional duplicate text with distinct IDs.
- P-005 (primary) / C-005 REQ-003, REQ-004 — Submit one input and credit a start only from the initiating client ID on the acknowledged turn. idle.rs:170,195,205,248,301,334, idle_tests.rs scripted server and time controls. Only the narrow input client sends turn/start. It checks a completed previous turn, one new acknowledgment and matching full items. Malformed data ends the bounded read schedule. The observer does not admit mutation.
- P-006 (primary) / C-006 REQ-004, REQ-005 — Distinguish submission, verified outcomes, refusal and uncertainty while preserving working receipts. feishu_cli.rs:343,392,413,434, feishu/client.rs:50,238,301, runtime/mod.rs:105,530,539. A preliminary notification and confirmation run together. The outcome waits for both. Notification retry uses one UUID and cannot dispatch input. Active requests cover the numbered and status paths, but the later read receipt after queue consumption lacks a guard (F-002).
- P-007 (primary) / C-007 REQ-005, NFR-001 — Keep other clients, channels, questions, approvals and delivery methods on their established routes. inbound.rs:488,616,655,855, daemon/request.rs:1291, agents/interject.rs:416, codex_desktop/launch.rs:17. The queue and immediate paths preserve their prior acknowledgment logic. Pending approvals and questions stay separate. A later message may incorrectly fall through to a stale working registration (F-001).
- P-008 (primary) / C-008 NFR-002, REQ-003 — The same terminal must show progress, preserve context and accept the next local input after long inactivity. live-results.md fifth exercise, T06 and T07, host observations and arm64 run 50951896039. The real regular and resumed tmux sessions retained their numbers and history prefixes through status and a single additional remote input each. Both displayed progress automatically and accepted a separate local turn.

O2-001 (F-001) verified. integrations/agent_profiles.rs:498-540 and feishu_cli.rs:143-150,315-329 distinguish absent or disabled entries from unreadable metadata or invalid store data. The delivery tests include errors before lookup and again at the last permission check (feishu_cli.rs:599).

O2-002 (F-002) unresolved. The single-command refusal at feishu_cli.rs:539 and previous idle control at 481 pass. The observation does not survive an explicit unload with no prior idle or a failed final check. See F-001.

O2-003 (F-003) verified. runtime/select.rs:8-50 retains every valid page alongside pending compose cards. Tests under inbound.rs:3223-3400 cover the 401-row list, 19 pending inputs with 21 rows, expiry, eviction and isolated error fallback. F-003 concerns a separate malformed identity.

O2-004 (F-004) verified. idle.rs:195-215,277-298,334-364 validates turn IDs, state and item evidence before attribution or another read. idle_tests.rs:259-355,543-564 checks invalid and late evidence, including malformed acknowledgments.

O2-005 (F-005) unresolved. The guards include status, detached idle replies and immediate submission. The queue-consumption receipt at inbound.rs:751 remains exposed after the poll connection closes. See F-002.

O1-003 (F-003) verified. feishu_cli.rs:11-36 scopes System and Dev roots. idle_tests.rs:372-425 exercises a sole enabled extra owner, two owners and an unreadable service. Disabled entries and unbound Dev have separate controls.

O1-004 (F-004) verified. feishu_cli.rs:115-168 ties an observation to a specific registration and skips waiting sessions. The working, stale, pending and expired cases are exercised at 667, 760, 777, 926 and 1015. The cross-request unloading case is separately retained in O2-002.

O1-006 (F-006) unresolved. inbound.rs:20-88 paginates the final order and restricts fallback numbers to the failed page. Tests at 3119, 3192 and 3354 check row order, session identity through the original card and partial failure. A response without usable callback identity remains unresolved in F-003.

O1-008 (F-008) verified. idle.rs:301-364 and idle_tests.rs:199-355 separate invalid data from valid absence. The deterministic schedule checks ten offsets, slow reads skip missed slots, a malformed read stops immediately and a delayed matching item needs only one submission.

#### Verification Summary

- git --no-optional-locks diff --check upstream/main...HEAD (local read-only, passed)
- rustfmt --edition 2021 --config skip_children=true --check src-tauri/src/agents/codex_cli.rs src-tauri/src/agents/codex_cli/idle.rs src-tauri/src/agents/codex_cli/idle_tests.rs src-tauri/src/agents/registry.rs src-tauri/src/channels/feishu.rs src-tauri/src/daemon/runtime/inbound.rs src-tauri/src/daemon/runtime/inbound/feishu_cli.rs src-tauri/src/daemon/runtime/mod.rs src-tauri/src/daemon/runtime/select.rs src-tauri/src/feishu/client.rs src-tauri/src/feishu/router.rs src-tauri/src/integrations/agent_profiles.rs (local read-only, passed)
- Fork macOS 26 arm64 run 50951896039, attempt 8, job 157293070036, SDK 26.5. The pinned commit and tree checks, pnpm install --frozen-lockfile, pnpm build and pnpm test passed. All 5,129 frontend tests and 401 script tests passed, 25 script tests skipped.
- Fork arm64 job 157317031128 ran node scripts/machine-health.mjs before cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast and cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings. Parallelism was limited to two under load. 5,554 main tests passed with 15 ignored. All 15 library tests and Clippy passed.
- Fork arm64 job 157348848939 ran ./scripts/install.sh for the separate Dev instance. Installation, signature and three smoke checks passed. The Mac verification checkout matched the source, archive and binary fingerprints.
- Real Mac Dev using Codex CLI 0.179.0 on e8328876. After at least 3,748 idle seconds, the regular terminal and resumed tmux session passed read-only listing, single remote turn, ordered receipts, distinct recall, automatic progress and subsequent direct input. See the fifth exercise in live-results.md.

Reviewer inspection was read-only. Coordinator checks preserved HEAD, index and worktree. The native and frontend suites ran on the Fork. The local SDK lacks Swift interfaces required by the existing bridge. No mandatory check omitted.

#### Coverage Gaps

No separate gap or pending scenario decision. The following obligations remain.

O3-001 (F-001) Follow a thread explicitly unloaded at status or send, and a completed preflight followed by refusal, through later commands with missing ownership. Verify receipts, queue, work generation and independent working clients.

O3-002 (F-002) Verify activity through the Feishu read receipt after queue consumption, including handover, completion, errors and cancellation. Verify that the waiting queue and other channels retain their existing lifetime.

O3-003 (F-003) Check the actual list output and button ownership with an unusable ID on one status page, valid neighboring pages and ordinary Feishu failures.

[Next review](#round-4).

<a id="round-4"></a>

### Round 4 — incremental FAIL

Reviewed d045c6af28204ddb42b93aea22cc892bf8744b60 with fingerprint `sha256:f8057532892087a1f26e15e40a1d0edd4497e06b6ec06526eddb5192a79579de`. [Implementation treatment](implementation.md#event-25). [Repair](implementation.md#event-26). [Build](implementation.md#event-27) and [acceptance](implementation.md#event-28). [Previous review](#round-3).

<a id="round-4-f-001"></a>
<a id="round-4-f-002"></a>

#### Verdict

**FAIL** — The following demonstrated failures require repair. P0 0, P1 0, P2 2, P3 0.

#### Scope

- Default selection at the AskHuman worktree root, branch 2026-1220-2232mg-feishu-idle-codex-cli, HEAD d045c6af28204ddb42b93aea22cc892bf8744b60. Base upstream/main and merge base 8f000417d0134c383e50cd699ebf524480480525. Commit and parent selectors do not apply. 12 files reviewed (3 added, remainder modified), all committed. Staged, unstaged and untracked counts are zero.
- Complete feature selection under the feature directory. Fingerprint sha256:f8057532892087a1f26e15e40a1d0edd4497e06b6ec06526eddb5192a79579de. The review scope excludes only implementation.md and review-code.md.
- incremental scope from sha256:54297195770442f60f9de33223c31bcb78a49590a19dfffe55d136331851a625. Eight changed files affect all partitions through the shared state, entry points and receipts. Both reviewers independently inspected the full current diff. No reused evidence. Isolated primary review and independent authorization/trust review covered scope, contracts, behavior, risks and verification. Reviewer decision mode.
- Native input from a remote sender triggers trust, parsing, persistence, concurrency, filesystem, networking, privacy and error-handling checks. COMMON and CHANGE apply throughout. Other language overlays have no changed runtime in this Rust-only selection.
- LOG complete on P-001, P-005 for command flow and exact turn attribution. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,468, feishu_cli.rs:205,259.
- BUS complete on P-002, P-006, P-007 for message identity, status and receipts. agents/registry.rs:203,2293,2312,2337, feishu_cli.rs:68,116, inbound.rs:20,41, runtime/select.rs:8,321,1035.
- SEC complete on P-001, P-003, P-004 for authorized sender, local profiles and persistence. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,468, feishu_cli.rs:205,259.
- CON complete on P-002, P-004, P-005 for claim races, registry transitions and in-flight work. agents/registry.rs:203,2293,2312,2337, feishu_cli.rs:68,116, inbound.rs:20,41, runtime/select.rs:8,321,1035.
- ROB complete on P-003, P-005, P-006 for malformed data and transport errors. agent_profiles.rs:490,498, feishu_cli.rs:11,24,312,317, agents/codex_cli.rs:71, idle.rs:44,71,107,134.
- PER complete on P-002, P-005 for loaded pagination and bounded history checks. agents/registry.rs:203,2293,2312,2337, feishu_cli.rs:68,116, inbound.rs:20,41, runtime/select.rs:8,321,1035.
- MAI complete on P-001, P-005, P-007 for separation of new control, observer and shared delivery. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,468, feishu_cli.rs:205,259.
- LANG-RUST complete on P-003, P-005, P-006 for ownership, fallible IO and Tokio lifetimes. agent_profiles.rs:490,498, feishu_cli.rs:11,24,312,317, agents/codex_cli.rs:71, idle.rs:44,71,107,134.

#### Findings

[F-001][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:126 — Batch order can conceal the latest completed check on an individual CLI. The View action and the text listener run independently. One query reads a genuine unload or a completed idle turn before a slow sibling. A command during that wait sees no owner. In the reverse order a query blocked on the sibling first reserves an earlier number but reads the target after a concurrent active observation. The registration can still authorize a queued message and a pending receipt despite evidence of non-delivery. A completed turn can also be treated as active, losing the intended new turn. RC-001 search complete. select.rs:830-836,1035-1041 and inbound.rs:182-200 permit this overlap. feishu_cli.rs:126-165, idle.rs:165-183 and registry.rs:2293-2331 defer publication through other reads and rank the response by batch start. The fallback at feishu_cli.rs:371-381 reaches inbound.rs:737-746. The equivalent direct command takes its position at feishu_cli.rs:316 before service discovery. Tests at 567-824 cover sequential evidence and late responses for an already initiated check. These interleavings have different observation boundaries.

[F-002][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:336 — A registration snapshot predating preflight overrides a completed idle observation. An idle registration receives a work report while profiles are being resolved. The turn has finished without an end hook before this command reads its metadata and latest turn. No other query is required. The command returns a queue count for a stale working report instead of starting a new turn. RC-002 search complete. feishu_cli.rs:304-336 combines the initial flag with a successful idle check on the new work record. At 361-364 the derived Working result can overwrite Idle under the same number in registry.rs:2317. The cases with an initially working row and with a new work report during the check require different decisions.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete assessment of NEED-001 through NEED-007, CON-001 through CON-003, DEC-001 through DEC-003 and OUT-001 through OUT-003. All task scenarios mapped to verification evidence.

- P-001 (specialist:authorization/trust) / C-001 REQ-001, NFR-001 — Only authorized numbered Feishu direct text can use idle CLI dispatch and pending answers stay separate. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,468, feishu_cli.rs:205,259. The listener and parser filter the sender, chat, number and body. The macOS observer retains the explicit command across card and loose text answers. The current configuration is checked at dispatch and before a write.
- P-002 (primary) / C-002 REQ-002 — The daemon retains CLI numbers and Feishu presents the full available set under the correct identities. agents/registry.rs:203,2293,2312,2337, feishu_cli.rs:68,116, inbound.rs:20,41, runtime/select.rs:8,321,1035. Retirement, history trimming and revival preserve the original number. A batch can discard a later individual observation or hold it past another dispatch. See F-001.
- P-003 (specialist:authorization/trust) / C-003 REQ-002, REQ-003, NFR-001 — Only the original loaded CLI on a unique permitted service can receive the new turn. agent_profiles.rs:490,498, feishu_cli.rs:11,24,312,317, agents/codex_cli.rs:71, idle.rs:44,71,107,134. The strict configuration reader and service listing establish unique ownership using enabled System roots or a prepared Dev binding. The original connection handles preflight and submission.
- P-004 (specialist:authorization/trust) / C-004 NFR-001, REQ-005 — One authorized Feishu message identity permits one dispatch even as targets change. feishu_cli.rs:176,184,250,271, inbound.rs:488. Exclusive creation precedes number lookup. A repeated event cannot follow a reassignment. Missing or unusable identity fails closed. Independent IDs for equal text proceed.
- P-005 (primary) / C-005 REQ-003, REQ-004 — Submit one input and credit a start only from the initiating client ID on the acknowledged turn. idle.rs:187,212,222,265,318,351 and idle_tests.rs scripted server and time controls. The narrow interface writes once, with inherited settings. A matching full turn and uniquely attributable input determine the outcome. F-001 and F-002 can divert eligible input before this write.
- P-006 (primary) / C-006 REQ-004, REQ-005 — Distinguish submission, verified outcomes, refusal and uncertainty while preserving working receipts. feishu_cli.rs:337,394,415,436, feishu/client.rs:50,238,301, inbound.rs:751, runtime/mod.rs:105,530,539,7007. Guard ownership spans asynchronous confirmation and consumed-message notification. The initial receipt completes before the final one. Only transient notification failures allow one retry under the same UUID.
- P-007 (primary) / C-007 REQ-005, NFR-001 — Keep other clients, channels, questions, approvals and delivery methods on their established routes. inbound.rs:488,616,655,751,863, daemon/request.rs:1291, agents/interject.rs:416, codex_desktop/launch.rs:17. Pending answers, Desktop and ordinary working paths were traced. The handover from stale working to idle can fail on overlapping observations and a report during profile resolution. See F-001 and F-002.
- P-008 (primary) / C-008 NFR-002, REQ-003 — The same terminal must show progress, preserve context and accept the next local input after long inactivity. live-results.md sixth exercise, T06 and T07, Mac observations and arm64 run 51010606373. Both original terminals preserved their histories and produced the expected input and turn deltas, independent recall, automatic progress and subsequent local responses on the verified build.

O3-001 (F-001) unresolved. Sequential unload and refused profile checks retain evidence across commands. F-001 and F-002 identify cases where the individual read and actual work report do not line up with the chosen ordering.

O3-002 (F-002) verified. inbound.rs:765-797 acquires activity before spawning and releases it on response or drop. The hook and loopback tests in runtime/mod.rs:6962-7155 cover the handover and cancellation. The queue and unrelated sources do not hold it.

O3-003 (F-003) verified. runtime/select.rs:321-346 declines blank callback IDs. inbound.rs:3361-3445 checks separate text for only the failed page and IDs on the surrounding successful pages.

O2-002 (F-002) unresolved. Independent working clients and genuine new work retain ordinary delivery. The outstanding observation and transition races in F-001 and F-002 also affect the decision after disappearance.

O2-005 (F-005) verified. The status command and View handler, explicit delivery, detached confirmation and consumed queue notification hold activity through their replies. Drop covers cancellation and error. Passive listening does not acquire a guard.

O1-006 (F-006) verified. inbound.rs:3127-3445 checks page ownership and text including 401 rows and 19 or 20 outstanding compose cards. Only older responses become eligible for eviction under the soft limit.

#### Verification Summary

- git --no-optional-locks diff --check upstream/main...HEAD (local read-only, passed)
- rustfmt --edition 2021 --config skip_children=true --check src-tauri/src/agents/codex_cli.rs src-tauri/src/agents/codex_cli/idle.rs src-tauri/src/agents/codex_cli/idle_tests.rs src-tauri/src/agents/registry.rs src-tauri/src/channels/feishu.rs src-tauri/src/daemon/runtime/inbound.rs src-tauri/src/daemon/runtime/inbound/feishu_cli.rs src-tauri/src/daemon/runtime/mod.rs src-tauri/src/daemon/runtime/select.rs src-tauri/src/feishu/client.rs src-tauri/src/feishu/router.rs src-tauri/src/integrations/agent_profiles.rs (local read-only, passed)
- Fork macOS 26 arm64 run 51010606373, attempt 6, job 157543814238 on SDK 26.5. Pinned commit and tree checks, pnpm install --frozen-lockfile, pnpm build and pnpm test passed. All 5,129 frontend tests and 401 script tests passed, 25 script tests skipped.
- Fork arm64 job 157517550754 ran node scripts/machine-health.mjs before cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast and cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings. All 5,561 main and 15 library tests passed with 15 main tests ignored. Clippy passed.
- Fork arm64 job 157495305051 ran ./scripts/install.sh in Dev with build concurrency reduced to two after the machine-health warning. Installation, signature and three smoke checks passed. The Mac Dev checkout verified source, archive and binary fingerprints.
- Real Mac Dev using Codex CLI 0.179.0 on d045c6af. After at least 3,753 idle seconds, the regular terminal and resumed tmux session passed read-only listing, single remote turn, ordered receipts, separate code word recall, automatic progress and subsequent direct input. See the sixth exercise in live-results.md.
- node scripts/lint-public-hygiene.mjs and node scripts/lint-comments.mjs --range upstream/main..HEAD passed locally. The diff against the verified merge base is limited to the 12 reviewed Rust files.

Reviewer inspection was read-only. Coordinator checks preserved HEAD, index and worktree. The native and frontend suites ran on the Fork. The local SDK lacks Swift interfaces required by the existing bridge. No mandatory check omitted.

#### Coverage Gaps

No separate gap or pending scenario decision. The following obligations remain.

O4-001 (F-001) Verify the actual observation order for each CLI across simultaneous card and text requests, including an earlier or later sibling, enumeration before the target read, work reports before and during that read, and subsequent missing service. Check the resulting submission, queue and receipt.

O4-002 (F-002) Check an initially idle registration that reports work before the service preflight observes completion. Contrast a real work transition during preflight and verify the final dispatch and receipt.

[Next review](#round-5).

<a id="round-5"></a>

### Round 5 — incremental FAIL

Reviewed 4ce94e51d3245ad5197fbba97a9dd62708e89430 with fingerprint `sha256:5a867205ee0344aafa0ccd801f25d3bd0d08a8d0d3cc0fb808e14c998670de82`. [Implementation treatment](implementation.md#event-29). [Repair](implementation.md#event-30). [Build](implementation.md#event-31) and [acceptance](implementation.md#event-32). [Previous review](#round-4).

<a id="round-5-f-001"></a>
<a id="round-5-f-002"></a>

#### Verdict

**FAIL** — The following demonstrated failures require repair. P0 0, P1 0, P2 2, P3 0.

#### Scope

- Default selection at the AskHuman worktree root, branch 2026-1220-2232mg-feishu-idle-codex-cli, HEAD 4ce94e51d3245ad5197fbba97a9dd62708e89430. Base upstream/main and merge base 8f000417d0134c383e50cd699ebf524480480525. Commit and parent selectors do not apply. 12 files reviewed (3 added, remainder modified), all committed. Staged, unstaged and untracked counts are zero.
- Complete feature selection under the feature directory. Fingerprint sha256:5a867205ee0344aafa0ccd801f25d3bd0d08a8d0d3cc0fb808e14c998670de82. The review scope excludes only implementation.md and review-code.md.
- incremental scope from sha256:f8057532892087a1f26e15e40a1d0edd4497e06b6ec06526eddb5192a79579de. Six changed files since the baseline affect all eight partitions through shared discovery, dispatch, status and receipts. A DEC-001 reference was added to REQ-005. No reused evidence. Isolated primary review and independent authorization/trust review covered scope, contracts, behavior, risks and verification. Reviewer decision mode.
- Native input from a remote sender triggers trust, parsing, persistence, concurrency, filesystem, networking, privacy and error-handling checks. COMMON and CHANGE apply throughout. Other language overlays have no changed runtime in this Rust-only selection.
- LOG complete on P-001, P-005 for command flow and exact turn attribution. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,468, feishu_cli.rs:226,280.
- BUS complete on P-002, P-006, P-007 for message identity, status and receipts. agents/registry.rs:203,2293,2312,2328,2349,2361, feishu_cli.rs:68,117,163,183, inbound.rs:20,41, runtime/select.rs:8,321,1035.
- SEC complete on P-001, P-003, P-004 for authorized sender, local profiles and persistence. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,468, feishu_cli.rs:226,280.
- CON complete on P-002, P-004, P-005 for claim races, registry transitions and in-flight work. agents/registry.rs:203,2293,2312,2328,2349,2361, feishu_cli.rs:68,117,163,183, inbound.rs:20,41, runtime/select.rs:8,321,1035.
- ROB complete on P-003, P-005, P-006 for malformed data and transport errors. agent_profiles.rs:490,498, feishu_cli.rs:11,24,333,337, agents/codex_cli.rs:72, idle.rs:44,71,107,134.
- PER complete on P-002, P-005 for loaded pagination and bounded history checks. agents/registry.rs:203,2293,2312,2328,2349,2361, feishu_cli.rs:68,117,163,183, inbound.rs:20,41, runtime/select.rs:8,321,1035.
- MAI complete on P-001, P-005, P-007 for separation of new control, observer and shared delivery. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,468, feishu_cli.rs:226,280.
- LANG-RUST complete on P-003, P-005, P-006 for ownership, fallible IO and Tokio lifetimes. agent_profiles.rs:490,498, feishu_cli.rs:11,24,333,337, agents/codex_cli.rs:72, idle.rs:44,71,107,134.

#### Findings

[F-001][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:357 — Only working registrations participate in ordering, so a retired target can be written after known unload. A long-idle CLI has entered ended history or its trimmed set. A card detail query overlaps a numbered message. The message reads a finished turn. The card receives an explicit unload before the final dispatch check. The sender still attempts turn/start and may report uncertainty if the connection closes. An early idle projection can likewise outlive a later work signal. RC-001 search complete. select.rs:830-836,1035-1041 and inbound.rs:181-200 allow this overlap. Both reads get no number at registry.rs:2293-2306. feishu_cli.rs:151-180 discards the unload and 345-358 admits an unverified ended row. idle.rs:297-304 can then write the body. The working control at feishu_cli.rs:827-858 rejects a later unload. Retained and evicted CLI candidates share the gap. Active idle rows do not normally participate in card lookups. No server acceptance or thread restoration is assumed.

[F-002][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:170 — A new pending request suppresses evidence as well as display. A question or approval arrives during an existing status operation without changing the work generation. The service reports unloading or completed idle. The pending request clears without new work, then the service disappears. The surviving stale work label can admit a later message and produce a queue receipt for a target that cannot receive it. RC-002 search complete. runtime/mod.rs:3323-3332,3428-3482 and daemon/request.rs:1291-1300 permit a pending confirmation during the read. feishu_cli.rs:170-175 returns before recording its result. registry.rs:2302-2321 retains Working and inbound.rs:743-749 can append through the fallback at feishu_cli.rs:378-390. Status cards and text queries share this branch. Direct preflight at feishu_cli.rs:341-353 records the observation first. Tests at 602-678,1475-1510 cover unload without waiting or a pending request already present before selection.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete assessment of NEED-001 through NEED-007, CON-001 through CON-003, DEC-001 through DEC-003 and OUT-001 through OUT-003. All task scenarios mapped to verification evidence.

- P-001 (specialist:authorization/trust) / C-001 REQ-001, NFR-001 — Only authorized numbered Feishu direct text can use idle CLI dispatch and pending answers stay separate. feishu/router.rs:292, channels/feishu.rs:888, inbound.rs:277,468, feishu_cli.rs:226,280. Router, text extractor and listener preserve the sender, chat type and body checks. The final authorization read covers bot replacement and revocation.
- P-002 (primary) / C-002 REQ-002 — The daemon retains CLI numbers and Feishu presents the full available set under the correct identities. agents/registry.rs:203,2293,2312,2328,2349,2361, feishu_cli.rs:68,117,163,183, inbound.rs:20,41, runtime/select.rs:8,321,1035. Retirement, trimming, reuse, page fallback and callback ownership have controls. F-001 and F-002 concern observations during status reads.
- P-003 (specialist:authorization/trust) / C-003 REQ-002, REQ-003, NFR-001 — Only the original loaded CLI on a unique permitted service can receive the new turn. agent_profiles.rs:490,498, feishu_cli.rs:11,24,333,337, agents/codex_cli.rs:72, idle.rs:44,71,107,134. Prepared bindings isolate Dev. Enabled System roots must establish sole ownership. An unreadable service among multiple roots can prevent interjection when ownership is unclear.
- P-004 (specialist:authorization/trust) / C-004 NFR-001, REQ-005 — One authorized Feishu message identity permits one dispatch even as targets change. feishu_cli.rs:197,205,271,292, inbound.rs:488. The atomic private claim precedes target resolution, including absent and reassigned numbers. The confirmation operation cannot send the message again.
- P-005 (primary) / C-005 REQ-003, REQ-004 — Submit one input and credit a start only from the initiating client ID on the acknowledged turn. idle.rs:198,223,233,278,338,369 and idle_tests.rs scripted server and time controls. History validates the acknowledged turn and initiating item. F-001 permits a write after a separate explicit refusal on a retired thread.
- P-006 (primary) / C-006 REQ-004, REQ-005 — Distinguish submission, verified outcomes, refusal and uncertainty while preserving working receipts. feishu_cli.rs:360,409,430,459, feishu/client.rs:50,238,301, inbound.rs:766, runtime/mod.rs:105,530,539,7007. Submission and verification finish before the final receipt is sent. Transport retries reuse one receipt UUID. Working read receipts are separately scheduled as in the baseline, so HTTP arrival order is not guaranteed.
- P-007 (primary) / C-007 REQ-005, NFR-001 — Keep other clients, channels, questions, approvals and delivery methods on their established routes. inbound.rs:488,616,655,737,766,878, daemon/request.rs:1291, agents/interject.rs:416, codex_desktop/launch.rs:17. Pending answers stay separate and ordinary working and Desktop cases retain their paths. F-002 affects a pending request arriving after selection.
- P-008 (primary) / C-008 NFR-002, REQ-003 — The same terminal must show progress, preserve context and accept the next local input after long inactivity. live-results.md seventh exercise, T06 and T07, Mac observations and arm64 runs 51070772840 and 51070890916. Records at live-results.md:115-136 show two original threads, no inputs from listing and exactly one remote and one local turn per terminal. A local status timeout recovered on the same daemon.

O4-001 (F-001) unresolved. Checks are now numbered after enumeration and published before the next sibling. F-001 and F-002 cover retired and pending variants that still miss evidence.

O4-002 (F-002) verified. feishu_cli.rs:784-824,879-914 distinguishes preflight after a work report from work that invalidates a check in progress. The first starts once and the second follows the original queue route.

O3-001 (F-001) unresolved. The regular sequential cases and post-check refusal at feishu_cli.rs:602-678,1046-1124 pass. F-002 shows how a pending request can still suppress an explicit unload.

O2-002 (F-002) unresolved. Queue admission and fresh work are covered at feishu_cli.rs:517-600,860-876,1102-1124. A same-generation pending request can still allow stale admission in F-002.

#### Verification Summary

- git --no-optional-locks diff --check upstream/main...HEAD (local read-only, passed)
- rustfmt --edition 2021 --config skip_children=true --check src-tauri/src/agents/codex_cli.rs src-tauri/src/agents/codex_cli/idle.rs src-tauri/src/agents/codex_cli/idle_tests.rs src-tauri/src/agents/registry.rs src-tauri/src/channels/feishu.rs src-tauri/src/daemon/runtime/inbound.rs src-tauri/src/daemon/runtime/inbound/feishu_cli.rs src-tauri/src/daemon/runtime/mod.rs src-tauri/src/daemon/runtime/select.rs src-tauri/src/feishu/client.rs src-tauri/src/feishu/router.rs src-tauri/src/integrations/agent_profiles.rs (local read-only, passed)
- Fork macOS 26 arm64 run 51070772840, attempt 14, job 157849740525 on SDK 26.5. Pinned commit and tree checks, pnpm install --frozen-lockfile, pnpm build and pnpm test passed. All 5,129 frontend tests and 401 script tests passed, 25 script tests skipped.
- Fork macOS 15 arm64 run 51070890916, attempt 8, job 157774454238 on SDK 26.2. Verified the source commit and tree. Ran node scripts/machine-health.mjs before cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast and cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings. With two build jobs after the first load warning, 5,569 main and 15 library tests passed, 15 main tests ignored. The second check and Clippy passed.
- Fork arm64 jobs 157690882129 (SDK 26.2) and 157737660189 (SDK 26.5) ran ./scripts/install.sh in Dev with concurrency limited to two after machine-health warnings. Installation, signature verification and three smoke checks passed. The isolated Mac Dev installation from 157690882129 matched source, archive and binary fingerprints.
- Real Mac Dev using Codex CLI 0.179.0 on 4ce94e51. After at least 3,832 idle seconds, a regular terminal and a resumed tmux session passed read-only listing, single remote turn, ordered receipts, distinct code word recall, automatic progress and subsequent direct input. One local status probe timed out while both turns were running. The same daemon stayed active through completion. See the seventh exercise in live-results.md.
- node scripts/lint-public-hygiene.mjs and node scripts/lint-comments.mjs --range upstream/main..HEAD passed locally. The diff against the verified merge base is limited to the 12 reviewed Rust files.

Reviewer inspection was read-only. Coordinator checks preserved HEAD, index and worktree. The native and frontend suites ran on the Fork. The local SDK lacks Swift interfaces required by the existing bridge. No mandatory check omitted.

#### Coverage Gaps

No separate gap or pending scenario decision. The following obligations remain.

O5-001 (F-001) Trace an inactive, expired and history-trimmed target during concurrent status and send. Check newer unload or work in either observation order, zero writes and no enqueue on known refusal, early display rows and legitimate fresh input.

O5-002 (F-002) Check a same-generation pending question or approval arriving between candidate selection and the service response. Verify explicit unloading and finished idle, pending presentation, refusal after cleanup without fresh work, and normal interjection after new work.

[Next review](#round-6).

<a id="round-6"></a>

### Round 6 — incremental FAIL

Reviewed 8e8f6f0f12165b72b8a8b7ad6ce9330fd210b214 with fingerprint `sha256:3b639df1f540ce44cda4bceaa90cadd43938a10205a752baf2b159d657605e07`. [Implementation treatment](implementation.md#event-33). [Repair](implementation.md#event-34). [Build](implementation.md#event-35) and [acceptance](implementation.md#event-36). [Previous review](#round-5).

<a id="round-6-f-001"></a>
<a id="round-6-f-002"></a>
<a id="round-6-f-003"></a>

#### Verdict

**FAIL** — A lost history read can admit a stale interjection, a fast consumer can reverse two receipts, and an end event can reject a still-loaded thread. Three P2 findings require repair.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 8e8f6f0f12165b72b8a8b7ad6ce9330fd210b214. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 12 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:3b639df1f540ce44cda4bceaa90cadd43938a10205a752baf2b159d657605e07`. Incremental since sha256:5a867205ee0344aafa0ccd801f25d3bd0d08a8d0d3cc0fb808e14c998670de82. Reviewer decision mode.
- The registry and Feishu CLI module changed. Numbering and checks affect shared lookups, control paths, reservations, receipts and the TUI. Following those dependencies reached every partition. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- Direct input from a remote sender activates authorization, configuration parsing, persistence, file paths and privacy controls. App Server sockets and Feishu requests require provider, lifecycle and CLI compatibility checks. There is no new shell command, build rule or dependency.
- All applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. The sole submission site and history classification are in agents/codex_cli/idle.rs:278-399.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Session lifetime and read receipt ordering at registry.rs:1022 and inbound.rs:498 need correction.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Sender revalidation and the unique service check bound the submitted thread at feishu_cli.rs:223-235,337-358.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Check generations and completion of concurrent notifications were traced at registry.rs:2301-2374 and inbound.rs:737-814.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. See F-001 for the distinction lost between two failures at idle.rs:233-242.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Loaded sets use a cursor guard and the confirmation schedule skips missed positions at idle.rs:44-67,336-399.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. The observer keeps a separate read-only API. Receipt retry has no path to the command body.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Scoped activity guards and a moved confirmation retain ownership through asynchronous replies at feishu_cli.rs:361-374.

#### Findings

[F-001][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:378 — Losing history on a known idle thread can queue stale work. An original service reports the only loaded matching TUI as idle, then disconnects before returning the latest turn. The registration still says working. A message can enter the queue for a finished turn, including after another independent command finds no service. R6-1 — Failure after matching idle metadata is collapsed into absence of a shared service. Both status and direct preflight skip publication on this error. With no recorded result the queue accepts one message in the isolated check. A missing socket for an ordinary active CLI remains a valid control, as do a real active thread and a verified idle refusal. See agents/codex_cli/idle.rs:158-164,198-242,297-302, daemon/runtime/inbound/feishu_cli.rs:376-391 and agents/registry.rs:2353-2364.

[F-002][P2] src-tauri/src/daemon/runtime/inbound.rs:498 — A fast hook can send a read notice before the pending count. Local input starts during idle submission. Its new working registration accepts the command into the queue while the pending count request is waiting for a connection. The hook can consume the entry and send a read notification first. The user then sees a stale pending count. R6-2 — Publishing the queue entry and its receipt channel precedes any dependency on completion of the pending notice. Both a hook and a completed question can drain the queue. The working queue predates the change. The new idle-to-working transition now reaches that path. A direct delivery has no later read notice. The idle notice and final outcome already have a separate ordering guarantee. See agents/interject.rs:476-494,619-635, daemon/runtime/mod.rs:2036-2050,2078-2102 and daemon/runtime/inbound.rs:737-814.

[F-003][P2] src-tauri/src/agents/registry.rs:1022 — An end event can reject a still-available thread. A session or turn end reaches the registry between allocating a check and publishing the original service's idle and completed result. The registered number remains eligible and there is no new work. The idle check is discarded. A valid message is refused or a candidate is omitted from the idle projection despite the loaded thread being available. R6-3 — End events discard check identity together with work-start events. An end delivered before the check leaves the same thread eligible. TTL retirement retains the check. Explicit removal and new work require invalidation. Both direct send and concurrent card status depend on this distinction. See integrations/agent_lifecycle.rs:133-168,1287-1296, agents/registry.rs:1022-1081,2327-2374 and daemon/runtime/inbound/feishu_cli.rs:163-177,235-241,337-358.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The pre-send outage, queued receipt order and closed-terminal obligations remain unsatisfied in the cases below. These gaps are attributed to the three findings. Existing success cases are independent controls.

- P-001 — Only explicit numbered text from an authorized sender enters the new route. Cards and fallback questions keep their separate answer paths. See feishu/router.rs:292-375, channels/feishu.rs:888, daemon/runtime/inbound.rs:277,468-504 and inbound/feishu_cli.rs:223-235.
- P-002 — The view preserves numbering across TTL and trimming with per-page callbacks. A concurrent explicit end event can still invalidate the check. See agents/registry.rs:1022-1081,2301-2411,3925-4058, inbound/feishu_cli.rs:59-191 and runtime/select.rs:321-389,713-745.
- P-003 — Prepared Dev homes remain isolated. System profiles must identify one owner and a matching loaded top-level CLI. See integrations/agent_profiles.rs:490-520, inbound/feishu_cli.rs:11-36,337-358 and agents/codex_cli/idle.rs:71-145.
- P-004 — An exclusive reservation scopes each original event before number lookup. The controls separate a replay from a new event with the same text. See inbound/feishu_cli.rs:194-234,270-301,1330-1410,1561-1648.
- P-005 — One submission uses the original thread. History needs matching input ownership to prove a start. Preflight failures can still reach the queue in F-001. See agents/codex_cli/idle.rs:198-242,278-399 and inbound/feishu_cli.rs:376-400.
- P-006 — The preliminary receipt completes before the confirmed result. The same ordering does not extend to pending and read notices for the new queue path. See inbound/feishu_cli.rs:361-374,404-474, feishu/client.rs:28-96,198-303 and daemon/runtime/inbound.rs:737-814.
- P-007 — Original Desktop, waiting and other channel routes remain separate. The new transition into working delivery exposes F-001 and F-002. See daemon/runtime/inbound.rs:468-535,616-762, runtime/agent_control.rs:461-515 and feishu/router.rs:292-375.
- P-008 — The original fresh and resumed threads retained all history after read-only listing and two refusals. Each new command produced one turn followed by successful local input. See live-results.md:138-162, T06 and T07.

- O5-001 (F-001 at `sha256:5a867205ee0344aafa0ccd801f25d3bd0d08a8d0d3cc0fb808e14c998670de82`), verified. Both orders of unload and work are exercised with expired and trimmed registrations. The final guard rejects stale writes and appends. See agents/registry.rs:3925-4058 and inbound/feishu_cli.rs:826-927,1002-1219.
- O5-002 (F-002 at `sha256:5a867205ee0344aafa0ccd801f25d3bd0d08a8d0d3cc0fb808e14c998670de82`), verified. Publication precedes presentation suppression for same-generation waits. Both unload and finished state survive cleanup until new work at inbound/feishu_cli.rs:163-177,929-999.
- O4-001 (F-001 at `sha256:f8057532892087a1f26e15e40a1d0edd4497e06b6ec06526eddb5192a79579de`), verified. The thread is checked after enumeration and results are published before sibling reads at agents/codex_cli/idle.rs:179-194,288-302. The overlap controls in inbound/feishu_cli.rs:680-824,1054-1219 verify both orders.
- O3-001 (F-001 at `sha256:54297195770442f60f9de33223c31bcb78a49590a19dfffe55d136331851a625`), verified. Explicit unload and a completed preflight followed by refusal fence stale work across later service loss at inbound/feishu_cli.rs:517-678,1222-1327. F-001 concerns incomplete preflight.
- O2-002 (F-002 at `sha256:d69a8a93d9fca99e7c999ef62c2a06304154f02eb4208625b516d849e03e3c97`), verified. Known idle and explicit unload survive missing service. A new work generation restores working behavior. The unrelated-service control also passes at inbound/feishu_cli.rs:517-678,1278-1327.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 12 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Fork macOS 15 arm64 run 51127979101, attempt 2, job 157902410337 on SDK 26.2. Verified commit and tree before ./scripts/install.sh in Dev, with two build jobs after a machine-health load warning. Strict signature, ARM architecture and help-word, dev-routing and dev-relay smoke checks passed. The separate Mac Dev installation matched the archive, source and executable digests.
- Fork macOS 26 arm64 run 51127895996, attempt 3, job 157914189432 on SDK 26.5. Verified source and tree. Ran node scripts/machine-health.mjs before cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast and cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings. The first health check limited builds to two jobs. 5,574 main and 15 library tests passed with 15 main tests ignored. The second check reported lower pressure. Clippy passed.
- Fork macOS 26 arm64 run 51127895996, attempt 30, job 158529471351 on SDK 26.5. Pinned checkout and tree check, pnpm install --frozen-lockfile, pnpm build and pnpm test passed. All 5,129 frontend tests in 322 files and 401 script tests passed, 25 script tests skipped.
- Real Mac Dev with Codex CLI 0.179.0 on 8e8f6f0f, live-results.md:138-162. Read-only status preserved numbers and history after 3,780 idle seconds. Two unavailable-service refusals added no inputs. Two new Feishu messages after over seven hours each produced one attributable turn, ordered receipts, automatic progress and separate recall. Subsequent local typing succeeded in both windows. Dev AskHuman restarted during the local turns, after both remote completions. The original Codex thread IDs and histories were preserved.

The three completed jobs all verified tree a8316691f79fd6db3383dab663b409ecd59c3bd0. GitHub cancelled duplicate macOS 15 native and macOS 26 install jobs before any step. The two aggregate runs show failure and cancellation, respectively. The individual successful jobs supply the required evidence. No upstream CI was run. No mandatory check was omitted.

#### Coverage Gaps

No independent evidence gap. The following checks remain open because of the findings.

- O6-001 (F-001) Inspect a listed original CLI whose metadata is idle followed by a failed or malformed turn read on status and on first send. Verify the immediate outcome and a later command with no service, fresh work, genuine active clients and zero stale enqueues.
- O6-002 (F-002) Verify the actual send order when a new local turn takes priority and an interjection is consumed during pending notification. Include hook and answer drains, cancellation or failure, immediate delivery and independent sessions.
- O6-003 (F-003) Check TurnEnd and SessionEnd before and during status and submission with a loaded matching idle thread. Compare true unloading, renewed work, explicit removal, number retention and one eligible input.

[Next review](#round-7).

<a id="round-7"></a>

### Round 7 — incremental FAIL

Reviewed 0cc1b000e8b536cc50050e510139e0cd64f55c60 with fingerprint `sha256:afe492bbc9a25eed62e16b8351a2a3b81d92a70ddfbf6e81f95986cc513e62c4`. [Implementation treatment](implementation.md#event-37). [Repair](implementation.md#event-38). [Build](implementation.md#event-39) and [acceptance](implementation.md#event-40). M-001 was verified in round 8. O7-002 remained open after that round. [Previous review](#round-6).

<a id="round-7-f-001"></a>
<a id="round-7-f-002"></a>
<a id="round-7-m-001"></a>

#### Verdict

**FAIL** — Three received obligations verified. Two P2 findings remain in automatic idle shutdown and the first hook response.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 0cc1b000e8b536cc50050e510139e0cd64f55c60. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 13 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:afe492bbc9a25eed62e16b8351a2a3b81d92a70ddfbf6e81f95986cc513e62c4`. Incremental since sha256:3b639df1f540ce44cda4bceaa90cadd43938a10205a752baf2b159d657605e07. Reviewer decision mode.
- Nine changed files span the CLI client, registry, command and card handlers, hook and answer drains, and tests. Their dependencies reach all eight partitions. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The trust review covered sender, channel, profile ownership and message replay. The primary review traced lifecycle, receipts, working delivery and terminal continuity. No additional specialist was required for this Rust-only change.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Checked eligibility, negative evidence and one-write confirmation.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Traced working and idle behavior including local priority.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Reviewed authorization, binding identity and replay in the specialist scope.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Checked lock ordering, cancellation, receipt snapshots and the last shutdown check in F-001.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Reviewed malformed history, service loss and the effect of a missed first frame.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Compared the hook budget to synchronous metadata lookup in F-002.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Compared the two text parsers in M-001.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Checked ownership of guards and the release of locks before asynchronous transport.

#### Findings

[F-001][P2] src-tauri/src/daemon/runtime/mod.rs:541 Automatic idle shutdown can cut off a newly admitted numbered command. A message enters after the last idle test but before the Feishu listener closes, for example during card finalization. The command can reserve its identity and start a turn but lose the final receipt. Replaying the event cannot recover it. The last count check at daemon/runtime/mod.rs:134-136 and acquisition are independent. The listener can remain alive through eight seconds of card cleanup at lines 1836-1873. The confirmation in daemon/runtime/inbound/feishu_cli.rs:384-395 can take longer. Status and card details share this gap. Serialize automatic exit with admission before reserving a message. Test both orders independently of explicit stop.

[F-002][P2] src-tauri/src/daemon/runtime/mod.rs:2666 A turn-tagged Codex tool can run before the daemon answers an outstanding interjection. A valid same-turn tool poll needs an uncached workspace while the database is busy. The client allows the tool after 300 ms. A later queue restoration cannot undo that decision. The client deadline at client/mod.rs:1444-1469,1543-1548 matches the database busy timeout at codex_desktop/runtime.rs:250-258. PID resolution, workspace lookup and a possible scan precede the answer at daemon/runtime/mod.rs:2690-2701,2751-2786. Untagged polls answer earlier. Verify same-turn and stale polls with blocked metadata while maintaining atomic dequeue.

##### Maintenance Suggestions

[M-001] src-tauri/src/channels/feishu.rs:898 The router and the inbound handler decode the same message type, serialized content and text independently. Share an optional text extractor across both callers and keep their existing wrappers. A single definition makes it possible to check router exclusions and inbound recognition together. Keep the router's empty string fallback, distinguish invalid from valid empty text for detection, and preserve sender requirements and authorization. See channels/feishu.rs:898-927, feishu/router.rs:296-311, daemon/runtime/inbound.rs:277-293,3292-3310, daemon/runtime/detect.rs:222. Affected paths include src-tauri/src/channels/feishu.rs and src-tauri/src/daemon/runtime/inbound.rs.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The two findings affect completion under automatic shutdown and preservation of the working interjection path. The real idle exercise covers the normal paths.

- P-001 — Only authorized private numbered text with a body reaches dispatch. Wrong senders, groups, ordinary answers and waiting approvals remain separate. See feishu/router.rs:292-367, channels/feishu.rs:888-927, daemon/runtime/inbound.rs:104-115,173-209,277-293,468-535, inbound/feishu_cli.rs:231-239,1561-1583.
- P-002 — Loaded CLI numbers survive end events and pruning. Rechecks distinguish removal and new activity. Status pages and detail callbacks are separate, including the shutdown exposure in F-001. See agents/registry.rs:1032-1112,2333-2477,2644-2669, daemon/runtime/inbound/feishu_cli.rs:59-164,691-747,997-1098, runtime/select.rs:321-348,713-744,1035-1048.
- P-003 — Unique profile and loaded top-level thread checks precede a write. Invalid bindings, changed configuration, duplicates, subagents and mismatched IDs fail closed. See integrations/agent_profiles.rs:470-539,1139-1250, development/session.rs:57-109,601-615, agents/codex_cli/idle.rs:44-145,162-192,229-261, daemon/runtime/inbound/feishu_cli.rs:11-56,354-384.
- P-004 — Creation of an exclusive per-instance, bot, sender and message record precedes target resolution. Replay protection survives a change of target. F-001 concerns the lifetime of admitted work. See daemon/runtime/inbound/feishu_cli.rs:202-229,297-335,1475-1541,1659-1682,1734-1821, agents/codex_cli/idle.rs:317-389.
- P-005 — Observed idle metadata blocks stale queue fallback. Only the original loaded thread receives the one submission. Confirmation needs a new acknowledged turn with the matching first input. See agents/codex_cli/idle.rs:194-262,297-423, agents/codex_cli/idle_tests.rs:117-218,548-595,646-709, daemon/runtime/inbound/feishu_cli.rs:358-425.
- P-006 — Preliminary and final notifications stay ordered, including queued delivery. Only transient notification failures get a bounded same-identity retry. Automatic shutdown can still interrupt completion in F-001. See daemon/runtime/inbound/feishu_cli.rs:384-395, daemon/runtime/inbound.rs:629-699,828-855,884-934, feishu/client.rs:193-303,806-976.
- P-007 — Queued and immediate handling preserve independent channels, questions, approvals and Desktop. The added turn guard places work ahead of the hook response in F-002. See daemon/runtime/mod.rs:2032-2129,2666-2786, app/coordinator.rs:450-473,681-688, daemon/runtime/agent_control.rs:365-383,461-516, client/mod.rs:1444-1469.
- P-008 — A fresh terminal and a resumed tmux terminal kept their numbers and histories past one hour. Status produced no new input. One remote and one later local turn succeeded in each terminal with distinct recall and automatic progress. See live-results.md:166-185, T06 and T07.

- O6-001 (F-001 at `sha256:3b639df1f540ce44cda4bceaa90cadd43938a10205a752baf2b159d657605e07`), verified. agents/codex_cli/idle.rs:229-261 records uncertainty before reading history. agents/registry.rs:2332-2411 and daemon/runtime/inbound/feishu_cli.rs:621-689,750-951,1291-1393 cover failure, later loss and renewed work.
- O6-002 (F-002 at `sha256:3b639df1f540ce44cda4bceaa90cadd43938a10205a752baf2b159d657605e07`), verified. daemon/runtime/inbound.rs:624-699,828-853,947-1033 and daemon/runtime/mod.rs:7059-7216,7283-7333 cover pending receipt guards, cancellation and failed sends. Hook and answer consumers snapshot the same guards. Immediate sends bypass them.
- O6-003 (F-003 at `sha256:3b639df1f540ce44cda4bceaa90cadd43938a10205a752baf2b159d657605e07`), verified. agents/registry.rs:1033-1112,1135-1142,3104-3208,4074-4213 and daemon/runtime/inbound/feishu_cli.rs:691-747,997-1098 retain the number on end, reject late work and distinguish removal, renewed activity and true unloading.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 13 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Fork macOS 26 arm64 run 51338830783, attempt 1, job 158604575917 on SDK 26.5. Verified the pinned source and ran pnpm install --frozen-lockfile, pnpm build and pnpm test. All 5,129 frontend tests in 322 files and 401 script tests passed, 25 script tests skipped.
- Fork macOS 26 arm64 run 51338830783, attempt 2, job 158615277398 on SDK 26.5. Checked source and tree. Ran node scripts/machine-health.mjs before cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast and cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings. High load limited compilation to two jobs. 5,589 main and 15 library tests passed with 15 main tests ignored. The second machine check was normal. Clippy passed.
- Fork macOS 15 arm64 run 51339031939, attempt 13, job 158741180776 on SDK 26.2. Verified the pinned commit and tree before ./scripts/install.sh in Dev. High load limited compilation to two jobs. Strict signature, architecture and help-word, dev-routing and dev-relay smoke checks passed. The independent local installation verified the archive, source and executable digests, target and signature.
- Real Mac Dev with Codex CLI 0.180.0 on 0cc1b000, ninth exercise in live-results.md. After 3,755.98 seconds measured idle, Feishu status kept both numbers and histories. A message to each original thread added exactly one input and one new turn with ordered receipts and distinct recall. Both clients displayed progress automatically and accepted local input. Two local status probes timed out. The same daemon subsequently responded and no message was repeated.

All three jobs verified tree e59b5777976fe34babbf9a3489489b98e122c341. The macOS 26 run shows failure and the macOS 15 run shows cancellation. GitHub cancelled a duplicate installation and a duplicate Rust job before either received a runner. The successful individual jobs provided all mandatory checks. No upstream workflow was run.

#### Coverage Gaps

No material gaps in the selected review. The two findings follow from static execution paths. The live exercise did not force either race. The answer consumer was traced through shared code and tests without a separate live queued-answer exercise.

[Next review](#round-8).

<a id="round-8"></a>

### Round 8 — incremental FAIL

Reviewed a4a0ef796c96179d8e0288847751c63dcfaa8ddd with fingerprint `sha256:2e87d7288933f6a4246526cdb9eb1545693da40eaba48c1dc42953b8bed809e7`. [Implementation treatment](implementation.md#event-41). [Repair](implementation.md#event-42). [Build](implementation.md#event-43) and [acceptance](implementation.md#event-44). Follow-up includes O7-002 from round 7 and O8-001 and O8-002 from this round. [Previous review](#round-7).

<a id="round-8-f-001"></a>
<a id="round-8-f-002"></a>

#### Verdict

**FAIL** — The idle path can pass an unread interjection. A held hook can also lose an input after disconnection. Both defects affect delivery to an existing conversation.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at a4a0ef796c96179d8e0288847751c63dcfaa8ddd. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 14 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:2e87d7288933f6a4246526cdb9eb1545693da40eaba48c1dc42953b8bed809e7`. Incremental since sha256:afe492bbc9a25eed62e16b8351a2a3b81d92a70ddfbf6e81f95986cc513e62c4. Reviewer decision mode.
- Eight changed files span the interjection queue, registry, Feishu parser, command and card handlers, idle exit, hook replies and tests. Their dependencies reach all eight partitions. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- Authorization and trust apply to direct commands, profile selection and durable identity claims. The review included refusals, alternate clients, identities in flight, receipt ordering and failure at the hook boundary.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Traced dispatch through actual queue consumption in F-001.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Compared ordered delivery with per-command and per-turn status.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Checked sender, service, source, message identity and replay boundaries.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Compared the final idle lock with request admission and the two ready branches in F-002.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Checked timeouts, incomplete history, IPC failure and cancellation.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Compared the first-frame budget with subsequent metadata and listener work.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Checked shared text interpretation and the distinction between empty and missing content.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Traced receiver ownership, weak turn references and guards across awaits.

#### Findings

[F-001][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:384 An idle command can overtake a working interjection to the same conversation. The listener queues A after the final tool. The turn ends without another tool or answer. The listener receives B for that number while the thread is idle. B reaches Codex first. A can remain in the queue until a later tool or answer, possibly indefinitely. The listener awaits dispatch in inbound.rs:182-205, but TurnEnd in daemon/runtime/mod.rs:2888-2896 leaves unread entries in place. Only the current body enters turn/start at agents/codex_cli/idle.rs:318-327. The same transition can follow an idle observation without a completion hook. Check the handling of older accepted input before admitting a direct submission. Contrast a drained queue and message replay.

[F-002][P2] src-tauri/src/daemon/runtime/mod.rs:2737 A disconnected held poll can take a Feishu message during metadata lookup. The composer is open. The Hold frame fails or the client exits in the same turn before metadata handling finishes. An authorized command arrives before the daemon observes EOF. Feishu reports immediate delivery. The EOF branch can discard the message. A failed second write can instead restore it without its receipt channel. The earlier control loop returned the held connection directly. Here PID and workspace work and listener setup precede the handoff at daemon/runtime/mod.rs:2943. The in-memory send at agents/interject.rs:772-786 succeeds while the receiver lives. In daemon/runtime/subs.rs:495-535 a ready EOF can win even with a pending delivery. A failed write takes the other branch. Preserve the input and its receipt through hook failure and test both outcomes against an ordinary Message frame.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. REQ-005 requires ordering through the transition to idle. REQ-004 and REQ-005 also require accurate working delivery. F-001 and F-002 identify uncovered cases.

- P-001 — Only explicit numbered text in an authorized direct chat enters the idle route. Pending questions remain separate See feishu/router.rs:284-316, channels/feishu.rs:888-935, daemon/runtime/inbound.rs:173-206,277-293,468-539.
- P-002 — Expiry, reactivation, coherent projection and paged callbacks preserve numbers. A later shutdown decision respects admitted requests See agents/registry.rs:1561-1584,2450-2532,2581-2655, daemon/runtime/inbound.rs:2287-2325,3478-3798, daemon/runtime/select.rs:955-1049.
- P-003 — Profile and native binding checks reject cross-instance selection, multiple owners, wrong sources and unloaded threads See development/session.rs:70-116, integrations/agent_profiles.rs:470-539, agents/codex_cli/idle.rs:44-146,229-346.
- P-004 — Atomic reservation protects against repeated events and number reassignment. Different IDs can still cross delivery routes in F-001 See daemon/runtime/inbound/feishu_cli.rs:202-229,297-429,1479-1543,1663-1685.
- P-005 — One write and bounded attribution distinguish starts, competing input and unknown outcomes. A prior queued input is invisible to this write in F-001 See agents/codex_cli/idle.rs:194-261,297-423, agents/codex_cli/idle_tests.rs:297-466,548-778.
- P-006 — The initial idle notice precedes the outcome. Pending notices precede read receipts. F-002 permits an incorrect immediate receipt See daemon/runtime/inbound/feishu_cli.rs:384-399,432-504, feishu/client.rs:198-305,806-974, daemon/runtime/inbound.rs:621-702,833-939.
- P-007 — Reviewed working consumers, picker and Desktop, permissions and pending answers. F-001 and F-002 affect working delivery across completion and disconnection See agents/interject.rs:647-674,764-788, daemon/runtime/mod.rs:2178-2195,2712-2944, daemon/runtime/subs.rs:485-535.
- P-008 — The ordinary terminal and resumed tmux kept their history and displayed progress without intervention after over two hours. Both accepted local input See live-results.md, tenth exercise on a4a0ef79.

- O7-001 (F-001 at `sha256:afe492bbc9a25eed62e16b8351a2a3b81d92a70ddfbf6e81f95986cc513e62c4`), verified. daemon/runtime/mod.rs:112-171,565-599,1581-1585,7066-7130 serializes admission and exit. The guards at inbound.rs:477,713,898,2288 and select.rs:1037,1132 cover submission, card work and detached receipts. Cancellation releases the guards. Explicit stop and replacement remain separate.
- O7-002 (F-002 at `sha256:afe492bbc9a25eed62e16b8351a2a3b81d92a70ddfbf6e81f95986cc513e62c4`), unresolved. daemon/runtime/mod.rs:2712-2749 and agents/registry.rs:2537-2566 handle the first decision before metadata lookup, including anonymous, mismatched and late reports. Ordinary message write failure restores the batch. The held IPC failure and disconnect cases remain open under F-002.

M-001 from `sha256:afe492bbc9a25eed62e16b8351a2a3b81d92a70ddfbf6e81f95986cc513e62c4` verified independently. channels/feishu.rs:898-934,990-1014 supplies one parser to feishu/router.rs:293-316 and daemon/runtime/inbound.rs:277-293,3419-3427. Empty text stays distinguishable from unavailable content. Detection and sender validation are unchanged.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 14 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Fork macOS 26 arm64 run 51537168445 on SDK 26.5, pnpm install --frozen-lockfile, pnpm build and pnpm test. Attempt 7, job 159327005417 timed out in one attachment preview test. A single unchanged execution on attempt 12, job 159372475573, passed all 5,129 tests in 322 files and 401 script tests, with 25 skipped.
- Fork macOS 26 arm64 run 51537168445 on SDK 26.5, attempt 8, job 159335739681. Ran node scripts/machine-health.mjs before cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast and cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings. The first check reported tight resources and the next reported normal conditions. All 5,604 main and 15 library tests passed, with 15 main tests ignored. Clippy passed.
- Fork macOS 26 arm64 run 51537168445 on SDK 26.5, attempt 4, job 159301548986. Verified the pinned source before ./scripts/install.sh in Dev. High runner load limited compilation to two jobs. Verified arm64, signature, help, Dev routing and relay. Independently verified the ZIP, source, binary, target and signature before running the Dev installation on the Mac.
- Real macOS Dev with Codex CLI 0.180.0, tenth exercise in live-results.md. After 3,794.71 seconds of observed inactivity, status did not change either history. Commands after 9,020 and 9,042 seconds each added one input and one turn. The original windows displayed progress, recalled distinct words and accepted local input. The Dev process changed before the idle baseline. Several status probes timed out and subsequent probes reached the same daemon during acceptance.

All three required jobs on a4a0ef79 passed in the macOS 26 Fork workflow. The alternate macOS 15 workflow ended with a failure status after GitHub cancelled both jobs without assigning a runner or executing any steps. It supplied no test evidence. No upstream CI was run.

#### Coverage Gaps

The automated and live checks do not reproduce the unread transition or the held receiver disconnect. Both defects follow from the current code paths. The earlier frontend timeout did not recur in the full rerun.

[Next review](#round-9).

<a id="round-9"></a>

### Round 9 — complete FAIL

Reviewed 5a504c8f44ec1ff600a56eec2f601f92cb4f1362 with fingerprint `sha256:d784c6a9256320b9dc717a8c2b5b667f5fdf947d19c536292b01ebb225cdefc1`. [Implementation treatment](implementation.md#event-45). [Repair](implementation.md#event-46), [build verification](implementation.md#event-47) and [live acceptance](implementation.md#event-48). [Previous review](#round-8).

<a id="round-9-f-001"></a>
<a id="round-9-m-001"></a>

#### Verdict

**FAIL** — One P2 finding concerns an already delivered entry reaching a later idle command during recovery.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 5a504c8f44ec1ff600a56eec2f601f92cb4f1362. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 16 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:d784c6a9256320b9dc717a8c2b5b667f5fdf947d19c536292b01ebb225cdefc1`. Complete review. Reviewer decision mode.
- The review started at all public entry points and followed their effects beyond the changed files. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The specialist checked the authorized sender, CLI service, reservation and saved identities. The primary traced all queue writers, status, confirmation and original terminal behavior. No build or dependency changes apply.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Compared address selection, acknowledgment and first user input.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Followed queued, held, consumed and restored messages to the next command.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Checked sender, bot, unique owner and per-instance event identity.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Compared both shutdown orders and concurrent hook, question and direct consumers.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Compared IPC failures, invalid history, lost responses and saved-answer recovery.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked per-service pagination, the hook response window and at most ten scheduled read-only checks.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Checked shared parsing and the queue lifetime in M-001.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Traced strong and weak writer references, locks, cancellation and one-shot notifications.

#### Findings

[F-001][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:399 An idle command can repeat text already delivered by a restored answer. With Agent Notes enabled, a recoverable request saves its answer with queued Feishu input A. The daemon stops before removal and restores the decision with Agent Notes disabled. The turn ends without another tool. The sender then submits B to the same loaded thread. The restored answer includes A but leaves its queue entry. The new idle merge sends A again with B despite the original event reservation. The current Agent Notes switch controls both new interjections and cleanup of IDs already present in a saved answer. New answers created while disabled correctly leave text in the queue. Unchanged enabled recovery removes only saved IDs. The disabled restore lacks the source needed for reservation and removal. A new message ID can consume that old entry through the newly added direct submission. See app/coordinator.rs:373-400,451-486,669-698, daemon/runtime/mod.rs:2054-2096,4370-4379,4592-4597,7580-7612,7655-7703, agents/interject.rs:353-411,661-695,812-864, daemon/runtime/inbound/feishu_cli.rs:297-321,394-442.

##### Maintenance Suggestions

[M-001] src-tauri/src/agents/interject.rs:908 The poll attempts to remove an empty entry just after taking a delivery whose strong writer reference prevents that condition. Remove the unreachable cleanup in that poll branch and explain how the later sweep drops released entries. Readers can identify where an in-flight batch remains protected and when that protection ends. Keep transport ordering, requeue on failure, explicit end and ordinary sweep behavior unchanged. See agents/interject.rs:204-220, agents/interject.rs:893-914, agents/interject.rs:964-974.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The ordinary prior-consumption and delivery-order checks pass. The specialist identified an additional recovery path affecting REQ-005 and NFR-001. The coordinator confirmed the transition at the new merge site.

- P-001 — The explicit direct text route preserves the original event, rechecks the sender and excludes loose answers and pending approvals. See channels/feishu.rs:888-935, feishu/router.rs:292-369, daemon/runtime/inbound.rs:468-548, daemon/runtime/inbound/feishu_cli.rs:231-239,297-303,355-382.
- P-002 — Expiry, trimming and reactivation preserve the registered identity. Per-thread checks order observations. Paging retains current actions and isolates failures. See agents/registry.rs:1561-1580,1715-1730,2474-2634,4449-4583, daemon/runtime/inbound/feishu_cli.rs:59-199, daemon/runtime/select.rs:8-51,323-339,1034-1054.
- P-003 — System and Dev resolve distinct sources. Only the permitted owner with the loaded top-level CLI is eligible. See integrations/agent_profiles.rs:470-539, development/session.rs:601-616, agents/codex_cli/idle.rs:29-146,229-262, daemon/runtime/inbound/feishu_cli.rs:11-54,369-381.
- P-004 — Event identity is reserved before number resolution, but a distinct command can still consume a saved entry in F-001. See daemon/runtime/inbound/feishu_cli.rs:202-229,297-334,394-442,1713-1750,1944-2045.
- P-005 — One request uses the existing connection. The matching acknowledged turn and initiating client input distinguish a start from interjection or uncertainty. See agents/codex_cli/idle.rs:162-262,297-425, agents/codex_cli/idle_tests.rs:118-208,299-456,549-779.
- P-006 — Pending sends guard read receipts. An idle outcome follows the provisional notice. Retry is limited to the same notification identity. See daemon/runtime/inbound.rs:629-713,854-983,1125-1232, daemon/runtime/inbound/feishu_cli.rs:338-353,424-466, feishu/client.rs:237-322.
- P-007 — Held tools, working input and pending answers share a batch. The restoration path in F-001 can lose the source needed for cleanup. Other clients keep their own dispatch. See daemon/runtime/mod.rs:2054-2096,2724-2784,7431-7703, daemon/runtime/subs.rs:482-582, app/coordinator.rs:451-486,669-698.
- P-008 — The original new and resumed terminals retained their history, displayed progress and accepted later local input. The final test pinning change left the arm64 executable byte-identical. See live-results.md:212-233, daemon/runtime/inbound.rs:1017,1034,1163,1215-1219,4207.

- O8-001 (F-001 at `sha256:2e87d7288933f6a4246526cdb9eb1545693da40eaba48c1dc42953b8bed809e7`), unresolved. agents/interject.rs:584-695 and daemon/runtime/inbound/feishu_cli.rs:394-442,1611-1684 handle interruption, missing completion signals, normal prior consumption, independent IDs and redelivery. F-001 covers a saved answer whose prior consumption is invisible at the merge.
- O8-002 (F-002 at `sha256:2e87d7288933f6a4246526cdb9eb1545693da40eaba48c1dc42953b8bed809e7`), verified. daemon/runtime/subs.rs:482-582,596-749 and agents/interject.rs:584-656,1318-1464 preserve input through failed frames and EOF. A notification leaves the entry queued until a valid consumer takes it. A successful second write earns the immediate notice.
- O7-002 (F-002 at `sha256:afe492bbc9a25eed62e16b8351a2a3b81d92a70ddfbf6e81f95986cc513e62c4`), verified. daemon/runtime/mod.rs:2724-2784,2833-2850,7145-7275 and agents/registry.rs:2550-2589,3262-3568 place the first decision ahead of workspace and PID lookup. Closed, mismatched, anonymous and concurrent turns have separate controls. Failed IPC and late display updates preserve current ownership.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 16 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Fork macOS 26 arm64 run 51632757786, attempt 2, job 159608599442 on SDK 26.5. pnpm install --frozen-lockfile, pnpm build and pnpm test passed. All 5,129 frontend tests across 322 files and 401 script tests passed, with 25 script tests skipped.
- Fork macOS 26 arm64 run 51632757786, attempt 1, job 159595861988 on SDK 26.5. Ran node scripts/machine-health.mjs before cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast and cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings. Load was high for the first check and normal for the second. All 5,623 main tests and 15 library tests passed, including the 19 new regression cases. The main suite ignored 15 tests. Clippy passed.
- Fork macOS 15 arm64 run 51632981979, attempt 2, job 159605576279 on SDK 26.2. Verified the pinned feature commit and tree. High load limited the Dev installation via ./scripts/install.sh to two build jobs. The arm64, signature, help, Dev routing and relay checks passed. The runner recorded the same executable SHA-256 as the real Mac Dev binary, 8b06cccd364959a3856406fe89dcf29e0a84673657288da7dda7033d9077f205. The Mac copy passed a second strict signature, target and architecture check. The ZIP matched its published digest. Its proof matched the run and pinned source. A direct byte comparison of the archived executable with the Mac copy passed.
- Real Mac, Codex CLI 0.180.0, eleventh exercise in live-results.md. The installed bc736147 binary stayed unchanged. Only test futures changed in 5a504c8f. The operator confirmed availability after 3,762.84 seconds of observation. The original conversations remained unchanged through status. After 4,015 and 4,016 seconds each gained one input and turn, recalled the correct word in the original terminal and then accepted local typing. Both receipt sequences were confirmed.

The three required jobs passed across the two Fork workflows for 5a504c8f. Both workflows show cancelled overall. The macOS 26 installation and the macOS 15 Rust job were cancelled without running any steps. They supply no evidence. No upstream CI was run.

#### Coverage Gaps

G-001 — incremental baseline (non-blocking). Relocating the Git checkout changed the repository identity used for the incremental baseline. The previous eight results remain historical evidence. This complete review covers the whole target and rechecks every outstanding obligation.

[Next review](#round-10).

<a id="round-10"></a>

### Round 10 — incremental FAIL

Reviewed ed97becb74b304ddd044129dc4f4ea013eb19dd2 with fingerprint `sha256:d6992b79499ce03ce18bb563ae757a2a9d07c98501cd394eec340aeecb3fe789`. [Implementation treatment](implementation.md#event-49). [Previous review](#round-9). See the [repair](implementation.md#event-50), [installation](implementation.md#event-51) and [subsequent checks](implementation.md#event-52). The interruption policy was confirmed on December 25 at 14:57 UTC+08:00, after the thirteenth exercise. Its earlier date heading in the requirements predates that confirmation.

<a id="round-10-f-001"></a>
<a id="round-10-f-002"></a>

#### Verdict

**FAIL** — One P2 concerns the distinction between unread and previously delivered input after restart. One P3 affects successful status pages from overlapping listeners.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at ed97becb74b304ddd044129dc4f4ea013eb19dd2. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 16 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:d6992b79499ce03ce18bb563ae757a2a9d07c98501cd394eec340aeecb3fe789`. Incremental since sha256:d784c6a9256320b9dc717a8c2b5b667f5fdf947d19c536292b01ebb225cdefc1. Reviewer decision mode.
- The changed interjection queue and request recovery affect five partitions directly. Shared handoff, session routing and delivery dependencies reach the other three. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- Authorization and shared profile paths matter because a private text command may reach a local CLI. The specialist checked sender, configuration, filesystem state and identity. The primary examined concurrent listener lifetimes, recovery persistence, tool frames, provider responses and CLI compatibility. No changes to builds or dependencies.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Checked status selection, preflight and outcome attribution.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Compared previous consumption against the next command and tested page retention.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Traced sender identity, profile ownership and repeated event claims.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Examined listener replacement, competing queue readers and idle admission.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Traced restart before persistence, rejected writes and receipt failure.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked service pagination and the bounded evidence schedule.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Verified the poll guard lifetime and cleanup responsibility.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Traced lock lifetimes, weak writer identity and cancellation.

#### Findings

[F-001][P2] src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:399 The idle merge can treat a delivered working message as unread after restart. A tool reads persisted numbered text A. The daemon exits before saving removal or the write fails and no later snapshot succeeds. A new event B reaches the same idle conversation after restart. The new turn receives A and B with no indication that A may already have been delivered. The event claim protects only the original ID.

Both hook deliveries persist after the write. A saved final answer can skip later restoration. A two-process reproduction decoded A before a simulated exit or a failed disk write. The new turn included A and B in both cases. Normal cleanup gave only B. A different sender was refused. The direct idle command already checkpoints removal before writing.

[F-002][P3] src-tauri/src/daemon/runtime/select.rs:18 An old listener can evict a successful page of a newer Feishu status response. With 19 pending compose cards, two 21-row queries overlap during listener replacement. Callbacks register in order A1, B1, A2, B2. Only B2 remains from the newer query. Clicking B1 cannot select a session even though the card was delivered.

With 19 compose entries the extracted registration logic kept B1 and B2 in sequential order but only B2 when A2 arrived after B1. Normal TTL and single-listener cases do not require overlap.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The unchanged verification results cover normal operation. F-001 affects REQ-005 and NFR-001. F-002 affects REQ-002.

- P-001 — Private numbered text uses the configured sender and current bot. Pending responses stay separate from message input See channels/feishu.rs:888-934, feishu/router.rs:292-313, daemon/runtime/inbound/feishu_cli.rs:231-239,297-310,355-383, daemon/request.rs:1291-1301.
- P-002 — Original numbers survive retirement within the daemon. Publication across listeners can evict a current callback as shown in F-002 See agents/registry.rs:164-218,1715-1731,2474-2635, daemon/runtime/inbound.rs:41-85,2358-2394, daemon/runtime/select.rs:18-46.
- P-003 — Dev requires an owned prepared profile. System enumerates enabled roots. The loaded list and CLI metadata exclude ambiguous and ineligible owners See integrations/agent_profiles.rs:470-538, development/session.rs:57-108,601-615, agents/codex_cli/idle.rs:44-146.
- P-004 — The reservation precedes number lookup and protects the original event. Stale disk contents can enter a different event under F-001 See daemon/runtime/inbound/feishu_cli.rs:202-239,297-332,394-414, agents/interject.rs:353-424,661-695.
- P-005 — A unique eligible thread receives one write. Attribution needs a matching fresh turn and initiating input. An uncertain result does not cause a second write See agents/codex_cli.rs:39-161, agents/codex_cli/idle.rs:229-262,297-424.
- P-006 — Pending counts precede read notifications. Temporary notification failures reuse the notification UUID. Hook success precedes durable cleanup in F-001 See daemon/runtime/inbound.rs:644-713,859-983, feishu/client.rs:238-308, daemon/runtime/subs.rs:566-581.
- P-007 — Ordinary answers, other channels, implicit selection and Desktop retain their routes. A completed answer has the same cleanup boundary as the hooks See daemon/runtime/inbound.rs:516-546,618-625,739-876, daemon/runtime/agent_control.rs:461-516, app/coordinator.rs:373-400,451-484,693-708.
- P-008 — The invalid Dev binding was excluded. With verified bindings the original tmux and regular clients preserved history, displayed progress and accepted subsequent input See live-results.md, twelfth and thirteenth exercises.

- O9-001 (F-001 at `sha256:d784c6a9256320b9dc717a8c2b5b667f5fdf947d19c536292b01ebb225cdefc1`), verified. daemon/runtime/mod.rs:2054-2099,4241-4253,4374-4384,7697-7745 binds saved IDs even with Agent Notes off. app/coordinator.rs:451-486,693-708 uses those IDs at successful rendering. Fresh disabled answers leave the queue untouched. Later appends preserve ownership. F-001 concerns a separate failure after delivery.
- O8-001 (F-001 at `sha256:2e87d7288933f6a4246526cdb9eb1545693da40eaba48c1dc42953b8bed809e7`), unresolved. The same-session merge preserves queue order during ordinary activity, missed end events, interrupted turns and successful consumption. A different message can still import prior consumption across restart under F-001.

Round 9 M-001 verified. The writer remains live during poll delivery. agents/interject.rs:893-922,949-1010 delegates removal to the sweep after release and checks writer identity before requeue. Explicit session end invalidates older failed writes.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 16 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Fork macOS 26 arm64 run 51644557401, attempt 23, job 159793778920 on SDK 26.5. pnpm install --frozen-lockfile, pnpm build and pnpm test passed. All 5,129 frontend tests across 322 files and 401 script tests passed, with 25 script tests skipped.
- Fork macOS 26 arm64 run 51644557401, attempt 8, job 159689250493 on SDK 26.5, and macOS 15 run 51644716570, attempt 8, job 159689278862 on SDK 26.2. Each ran node scripts/machine-health.mjs before cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast and cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings. The first runner reported high load and limited compilation to two jobs. Each passed 5,624 main tests and 15 library tests, including the restored-answer regression. The main suite ignored 15 tests. Both Clippy checks passed.
- Fork macOS 26 arm64 run 51644557401, attempt 2, job 159643397363 on SDK 26.5. After a high-load warning the Dev install via ./scripts/install.sh used two build jobs. Architecture, signature, help, routing and relay checks passed. The ZIP matched the published digest. Its proof matched the run, commit, tree, source and executable. All 77,296,032 bytes matched the installed Dev copy on the real Mac. Its SHA-256 was 01ee454862c4300494ce78be635a52b1cc3977fc44c187c9efa9cdaff89b502d. Target, signature and architecture passed a second check on the Mac.
- Real Mac, Codex CLI 0.180.0 on ed97becb. See live-results.md. The twelfth exercise stopped on loss of a Dev owner file. In the thirteenth exercise both verified bindings survived registration expiry. Querying status left history and activity unchanged. The original terminals received one Feishu input and one turn each after 9,225 and 9,235 seconds, recalled their own words and accepted one subsequent local input each. The operator confirmed both numbers and ordered receipt pairs.

All three required jobs passed in the macOS 26 Fork workflow for ed97becb. The additional macOS 15 Rust job passed. Its installation job had no assigned runner or executed steps, so that workflow ended as cancelled. No upstream CI was run.

#### Coverage Gaps

None.

[Next review](#round-11).

<a id="round-11"></a>

### Round 11 — incremental FAIL

Reviewed f9614c97d2dff1856ea569fdc8ba50d5eb6608d3 with fingerprint `sha256:4cb4c716ec62ec5dca4d68512aea9a33206be588c74fac6b0a47c101e49c1912`. [Implementation treatment](implementation.md#event-53). [Previous review](#round-10). See the [repairs and later aggregate status for the macOS 15 run](implementation.md#event-54), [installation](implementation.md#event-55) and [live exercise](implementation.md#event-56). The following report preserves the initial workflow status.

<a id="round-11-f-001"></a>
<a id="round-11-f-002"></a>
<a id="round-11-f-003"></a>
<a id="round-11-f-004"></a>

#### Verdict

**FAIL** — Three P2 findings affect mixed batches, confirmed answers and callback delivery. A P3 finding affects a read receipt after rebinding.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at f9614c97d2dff1856ea569fdc8ba50d5eb6608d3. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 16 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:4cb4c716ec62ec5dca4d68512aea9a33206be588c74fac6b0a47c101e49c1912`. Incremental since sha256:d6992b79499ce03ce18bb563ae757a2a9d07c98501cd394eec340aeecb3fe789. Reviewer decision mode.
- The changes to hook and answer checkpoints and Feishu status responses affect five partitions directly. Shared handoff, session routing and delivery dependencies reach the other three. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The specialist followed event identity, ownership at dispatch and receipt time and the queue across consumers. The primary reviewer traced registration, reply delivery, termination and client continuity. Execution evidence was collected separately.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Compared each entry and its receipts before and after a checkpoint.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Checked the distinction between an unresolved hook write and a confirmed answer.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Traced sender identity across different bindings in one session.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Examined page registration, independently refreshed routes and concurrent appends.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Traced cleanup errors for an IPC frame and a saved final result.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked that empty polls skip persistent work and status ordering does not serialize submissions.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Checked reservation lifetimes across finish, cancellation and restore.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Checked weak batch references, explicit drops and pinned futures.

#### Findings

- **F-001 (P2)** src-tauri/src/agents/interject.rs:475 — A checkpoint can discard the other entries of a mixed hook batch. A regular hook takes a Slack message or note alongside a numbered command. The process stops after checkpointing and before the first frame reaches the client. Only the numbered text is on disk. Unrelated text, note metadata, attachments and receipt channels can disappear. The poll moves the whole batch out of entries. The checkpoint projects only numbered items from the writer. A plain batch skips the new checkpoint. A caught failure requeues the original batch. See agents/interject.rs:471-527,995-1016,1080-1114, daemon/runtime/mod.rs:2177-2208, daemon/runtime/notes.rs:390-410.
- **F-002 (P2)** src-tauri/src/agents/interject.rs:419 — An acknowledged answer can still be treated as uncertain on restart. A numbered entry was checkpointed and rendered. Queue cleanup failed, but the successful final answer and caller acknowledgment were saved. Restart happens before any other queue save. A later consumer can receive already confirmed text with a recovery warning. The exception applies only to unresolved delivery. The stale queue carries no evidence of the successful final answer. The request store already owns the terminal result and the caller can acknowledge it. Decisions alone can also exist for failed renders. Hook writes do not have this durable answer path. See app/coordinator.rs:454-490,693-722, daemon/runtime/mod.rs:2111-2131,4701-4720, daemon/runtime/live_update.rs:323-332,905-909, daemon/recovery.rs:1146-1156.
- **F-003 (P2)** src-tauri/src/daemon/runtime/inbound.rs:75 — A stale callback installation can disconnect a later successful status page. A background refresh snapshots the first page then waits for another channel to reconnect. A separate page refresh installs both Feishu pages first. The older task completes last. Replacing the new route with the earlier set stops the only receiver for page two even though the picker still exists. Publishing queries in order protects the picker ledger. A separate lifecycle refresh still uses a snapshot taken before other channel awaits. Different channel iteration orders can install an old subset last. A stopped receiver drops its remaining routes. This crosses a pre-existing route refresh path and the new multi-page response. See daemon/runtime/select.rs:713-745,812-844,941-950, daemon/runtime/inbound.rs:70-105,191,2383-2397, daemon/runtime/mod.rs:1784-1785,5399-5439, feishu/router.rs:185-189,227-233.
- **F-004 (P3)** src-tauri/src/agents/interject.rs:153 — A mixed numbered batch loses the current sender's read receipt. A working session still has a queued entry from an earlier binding. The newly bound sender queues another numbered entry. A hook or answer reads both. The current sender receives the queued count but no subsequent read notice for their own entry. A batch with different owners drops the channel before the send-time binding check. Suppression is appropriate for a sender with no matching item, but it also suppresses a notice for a current sender who has an item in that batch. See agents/interject.rs:145-163,681-725,940-966,1634-1655, daemon/runtime/inbound.rs:916-918,943-981.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The real Mac and standard command paths passed. The findings affect REQ-002, REQ-005 and NFR-001 under interruption, overlap or rebinding.

- P-001 — Direct-chat sender and event checks still govern command entry. Read attribution needs the additional check in F-004. See channels/feishu.rs:888-934 and daemon/runtime/inbound.rs:498-536.
- P-002 — Current status groups keep their buttons in the ledger. Callback installation has a separate lifetime, addressed by F-003. See agents/registry.rs:2474-2635 and daemon/runtime/inbound.rs:42-105,2379-2431.
- P-003 — Only eligible bound profiles can supply the original thread. See integrations/agent_profiles.rs:490-537 and agents/codex_cli/idle.rs:44-145.
- P-004 — Event replay still cannot create a second attempt. A fresh command can pick up an acknowledged answer after a cleanup failure. See daemon/runtime/inbound/feishu_cli.rs:202-229,297-332 and agents/interject.rs:419-421.
- P-005 — A single submission is followed by read-only attribution. Ambiguous responses never trigger another start. See agents/codex_cli/idle.rs:229-261,297-424.
- P-006 — Recovery is bounded for numbered hook input. Mixed sources, saved outcomes and mixed owners still need work. See agents/interject.rs:145-163,471-590 and daemon/runtime/inbound.rs:654-734,943-981.
- P-007 — A known write failure restores the batch. The disk projection of the mixed first frame is incomplete. See daemon/runtime/subs.rs:528-595 and app/coordinator.rs:693-722.
- P-008 — Byte comparison tied both original terminals to the final program. The sole test change has no runtime effect. See live-results.md, fourteenth exercise and daemon/runtime/inbound.rs:3825.

- O10-001 (F-001 at `sha256:d6992b79499ce03ce18bb563ae757a2a9d07c98501cd394eec340aeecb3fe789`), unresolved. The hook paths record uncertain IDs before output. F-001 and F-002 show remaining problems in mixed batches and acknowledged answers. F-004 affects a batch with a changed owner.
- O10-002 (F-002 at `sha256:d6992b79499ce03ce18bb563ae757a2a9d07c98501cd394eec340aeecb3fe789`), unresolved. The list lock protects the latest successful ledger entries through replacement. F-003 identifies a different race when installing routes.
- O8-001 (F-001 at `sha256:2e87d7288933f6a4246526cdb9eb1545693da40eaba48c1dc42953b8bed809e7`), unresolved. Unread text remains ordered and event replay is blocked. F-002 still allows a confirmed answer to join a subsequent command.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 16 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Fork macOS 26 arm64, run 51762047878, attempt 2, job 160026468944 with SDK 26.5. pnpm build and pnpm test passed. All 5,129 frontend tests in 322 files and 401 script tests passed, with 25 script tests skipped.
- Fork macOS 26 arm64, run 51762047878, attempt 1, job 160019306586 with SDK 26.5. The runner reported tight resources. cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast passed 5,630 main and 15 library tests, with 15 ignored main tests. All 27 targeted names passed. cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings passed.
- Fork macOS 15 arm64, run 51762293689, attempt 1, job 160020090251 with SDK 26.2. High load limited compilation to two jobs. The Dev installation script, help, routing and relay smoke checks passed. The signed arm64 program matched both verified archives byte for byte.
- Local queue and CLI isolation passed 61 tests and Clippy. A simulation of 11 restart scenarios used separate processes with a stubbed Codex connection. Both live clients on the same Mac passed continuation, recall, receipt and subsequent local input checks after more than one real hour. See live-results.md, fourteenth exercise. The test-only change after 3745c9bc has no effect on the binary.

The three required jobs passed across the two Fork workflows for f9614c97. Both workflows ended as cancelled overall. No step ran in the additional macOS 26 install or macOS 15 Rust job. No upstream CI was run.

#### Coverage Gaps

None.

[Next review](#round-12).

<a id="round-12"></a>

### Round 12 — incremental FAIL

Reviewed e9d670eeaf145fbcd6821009ad60ddda4193bd85 with fingerprint `sha256:441b3a96c8741b6976d31684f2fdfb9fcf0214cc7b2db23a63ab1203605b9834`. [Implementation treatment](implementation.md#event-57). [Previous review](#round-11). See the [repairs and maintenance](implementation.md#event-58), [intermediate checks](implementation.md#event-59), [additional delivery fixes](implementation.md#event-60), [mixed input correction](implementation.md#event-61), [automated acceptance](implementation.md#event-62) and [live exercise](implementation.md#event-63).

<a id="round-12-f-001"></a>
<a id="round-12-f-002"></a>
<a id="round-12-f-003"></a>
<a id="round-12-m-001"></a>

#### Verdict

**FAIL** — Three P2 defects remain in restored answer settlement, current tool admission and queue retention across history eviction.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at e9d670eeaf145fbcd6821009ad60ddda4193bd85. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 18 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:441b3a96c8741b6976d31684f2fdfb9fcf0214cc7b2db23a63ab1203605b9834`. Incremental since sha256:4cb4c716ec62ec5dca4d68512aea9a33206be588c74fac6b0a47c101e49c1912. Reviewer decision mode.
- Eight changed files affect all eight partitions, including shared recovery and expiry. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer followed current page ownership, turn boundaries and answer delivery. The specialist independently traced identity and input retention across senders, consumers and daemon lifetimes.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Traced planned and rendered input separately.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Examined submission, start, queued, read and unresolved outcomes.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Compared the binding at admission and read time and checked thread ownership.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Traced overlapping page registration, stale tool reports and consumer exclusion.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Checked a failed second write, retention and expiry across process boundaries.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked that empty polls avoid file IO and registration locks exclude connection waits.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Examined the handoff API and the documented exception needed for numbered writes.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Inspected weak lifetimes, serialized snapshots and error paths around SQLite results.

#### Findings

- **F-001 (P2)** src-tauri/src/daemon/runtime/mod.rs:2060 — Replaying an answer after a failed second checkpoint can erase an undelivered numbered entry. A first attempt saves its decision and queue checkpoint but stops before the final outcome. During recovery a queue write fails. The coordinator omits the interjection while returning a successful ordinary answer. A later restart finds the old decision and the new success code. The original input is removed even though the final answer did not include it. Both review paths traced the mismatch. An offline probe made only the second queue rename fail. The subsequent load erased the entry. A first write failure has no old association. An ordinary reply can contain the same text and markup as a real interjection. See app/coordinator.rs:454-490,698-716, daemon/recovery.rs:806,876-904, daemon/runtime/mod.rs:2056-2067,4721,7748-7846, agents/interject.rs:417-425,463-464,658-697.
- **F-002 (P2)** src-tauri/src/agents/registry.rs:273 — A closed turn can prevent the first tool of the next turn from reading queued input. The registry has an identified active turn whose end event was lost. The server confirms that turn finished. A later turn first reports a tool with a new ID before a start event. The shared record still contains the previous ID. The daemon can accept a working command but repeatedly decline the new tool poll and skip its registration. Prior anonymous reports and a new explicit start exercise different guards. The closed ID list blocks the old tool correctly. The fallback to the old recorded ID also blocks a new identified tool. See agents/registry.rs:267-318,2519-2528,2558-2588, daemon/runtime/mod.rs:2771-2795, daemon/runtime/inbound/feishu_cli.rs:468-483.
- **F-003 (P2)** src-tauri/src/agents/registry.rs:1722 — An interrupted first hook can lose its queue after history eviction and restart. A PID-less registration expires and is displaced from recent history. The daemon still retains unread numbered text in memory. A new first hook checkpoints the text before registration, then the daemon stops. On restart the sweep runs before a new report. The only saved input is removed before the next eligible delivery, even though there was no explicit end. The in-memory retired set protects entries only while the daemon lives. The saved registry omits it. An early new registration protects the queue and an explicit end should clear it. The same loss is possible for ordinary unread numbered input. See agents/registry.rs:1715-1730,2558-2588,2722-2727,4436-4480, daemon/runtime/mod.rs:1675,1728-1730,2197-2205,2777-2795,2880, agents/interject.rs:1164-1174.

##### Maintenance Suggestions

- **M-001** src-tauri/src/agents/interject.rs:4 — The module still describes all hook work as free of file IO. Numbered delivery now requires a synchronous durable checkpoint before output. State where empty polls remain memory-only and where numbered output requires the atomic write. Maintainers can reason about first-frame latency and lock ordering from the correct contract. Documentation only. Preserve checkpoint order and the empty-poll path. See agents/interject.rs:4-6,606-617,658-697 and daemon/runtime/mod.rs:2197-2205.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The daily continuation scenario passed. REQ-005 and NFR-001 remain affected by the three interruptions and lifecycle cases.

- P-001 — Explicit direct text stays separate from answers and approvals. Sender checks precede dispatch. See channels/feishu.rs:888-935, feishu/router.rs:292-316 and daemon/runtime/inbound.rs:489-545.
- P-002 — List publication and installed callback ownership track the current response. The loopback test exercises delayed refresh and deletion. See agents/registry.rs:2602-2634, daemon/runtime/inbound.rs:20-105,2389-2439 and daemon/runtime/select.rs:713-855,972-1054.
- P-003 — Only the original loaded thread on a uniquely authorized service qualifies. See integrations/agent_profiles.rs:490-546 and agents/codex_cli/idle.rs:44-146,229-262.
- P-004 — Atomic registration rejects event replay. Failed answer settlement and pruning can still lose already admitted input. See daemon/runtime/inbound/feishu_cli.rs:202-229,297-333 and agents/registry.rs:1715-1730.
- P-005 — Evidence must match both turn and initiating input. Unrelated activity and lost acknowledgments cannot authorize a retry. See agents/codex_cli/idle.rs:297-425 and agents/codex_cli/idle_tests.rs:472-618.
- P-006 — Sender-aware reads and mixed checkpoints preserve ordinary batches. Interrupted decisions and turn identity still affect delivery. See agents/interject.rs:540-599,1010-1065 and daemon/runtime/inbound.rs:875-1005.
- P-007 — Disconnected holds requeue. A stale turn comparison can still prevent an eligible tool from consuming the queue. See daemon/runtime/subs.rs:606-796, app/coordinator.rs:698-716 and daemon/runtime/mod.rs:2771-2795.
- P-008 — Remote recall and subsequent typing passed in both original clients after over an hour idle. See live-results.md, fifteenth exercise.

- O11-001 (F-001 at `sha256:4cb4c716ec62ec5dca4d68512aea9a33206be588c74fac6b0a47c101e49c1912`), verified. The mixed projection and receipt channels survive checkpoint and restart. Failed writes restore the full ordered batch and the next interruption spends only numbered recovery. See agents/interject.rs:525-601,1301-1356 and daemon/runtime/subs.rs:606-796.
- O11-002 (F-002 at `sha256:4cb4c716ec62ec5dca4d68512aea9a33206be588c74fac6b0a47c101e49c1912`), unresolved. A matching successful answer now retires its entry. F-001 shows that a restored answer can succeed while omitting the input.
- O11-003 (F-003 at `sha256:4cb4c716ec62ec5dca4d68512aea9a33206be588c74fac6b0a47c101e49c1912`), verified. The route lock protects installation from late connections. A loopback test controls the connection gate and verifies ownership after deletion. See daemon/runtime/select.rs:713-855,972-1054.
- O11-004 (F-004 at `sha256:4cb4c716ec62ec5dca4d68512aea9a33206be588c74fac6b0a47c101e49c1912`), verified. The consumed sender set is rechecked against the current binding after pending notices. See daemon/runtime/inbound.rs:934-1005 and inbound/feishu_cli.rs:1139-1205.
- O10-001 (F-001 at `sha256:d6992b79499ce03ce18bb563ae757a2a9d07c98501cd394eec340aeecb3fe789`), unresolved. The checkpoint covers mixed items. F-001 and F-003 still permit loss across an interrupted answer or registry eviction.
- O10-002 (F-002 at `sha256:d6992b79499ce03ce18bb563ae757a2a9d07c98501cd394eec340aeecb3fe789`), verified. The current multi-page response survives listener replacement, compose pressure and stale refresh. A failed page alone falls back to text. See daemon/runtime/inbound.rs:3715-3967 and daemon/runtime/select.rs:972-1054.
- O8-001 (F-001 at `sha256:2e87d7288933f6a4246526cdb9eb1545693da40eaba48c1dc42953b8bed809e7`), unresolved. The ordinary transition preserves order. F-002 blocks new tools and F-003 can discard unread input after turnover.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 18 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Fork macOS 26 arm64, run 51768347941, attempt 1, job 160039540620 with SDK 26.5. pnpm build and pnpm test passed. All 5,129 frontend tests in 322 files and 401 script tests passed, with 25 script tests skipped.
- Fork macOS 26 arm64, run 51768347941, attempt 1, job 160039540277 with SDK 26.5. The runner reported tight resources. cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast passed 5,635 main and 15 library tests, with 15 ignored main tests. All 32 targeted names passed. cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings passed.
- Fork macOS 15 arm64, run 51768524146, attempt 6, job 160072623173 with SDK 26.2. High load limited compilation to two jobs. The Dev installation script, help, routing and relay smoke checks passed. The signed arm64 program matched the verified archive byte for byte.
- Local queue and CLI isolation passed 63 tests and Clippy. Ten additional offline interruption cases passed. The installed Dev binary passed the real terminal and tmux exercise with distinct recall, ordered notifications and subsequent local input after more than a real hour of inactivity. See live-results.md, fifteenth exercise.

The three required jobs passed across the two Fork workflows for e9d670ee. GitHub marked the macOS 26 workflow as failed and macOS 15 as cancelled. The redundant macOS 26 installation and macOS 15 Rust jobs had no runner or executed steps. No upstream CI ran.

#### Coverage Gaps

None.

[Next review](#round-13).

<a id="round-13"></a>

### Round 13 — incremental FAIL

Reviewed 25d29afa55b33826f7eafcc742d2eda64fe12b76 with fingerprint `sha256:8851fa156bbc06e667889e6adcf9a14ba2869914eec00c03dc26cf5e0ca9b7e8`. [Implementation treatment](implementation.md#event-64). [Previous review](#round-12).

<a id="round-13-f-001"></a>
<a id="round-13-f-002"></a>
<a id="round-13-f-003"></a>

#### Verdict

**FAIL** — The two original terminals passed the live procedure. Three recovery and routing defects remain.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 25d29afa55b33826f7eafcc742d2eda64fe12b76. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 18 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:8851fa156bbc06e667889e6adcf9a14ba2869914eec00c03dc26cf5e0ca9b7e8`. Incremental since sha256:441b3a96c8741b6976d31684f2fdfb9fcf0214cc7b2db23a63ab1203605b9834. Reviewer decision mode.
- Eleven files changed since the last review, directly affecting all eight partitions. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer checked retirement, entry ownership and ordered delivery. The specialist checked authorization, profile binding and revalidation of work after restart.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Compared loaded, unreadable and empty states.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Compared commanded delivery with the exact consumer and order.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Checked authorization and the distinction between a sender and a receiving conversation.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Examined simultaneous answers, tool polls, status updates and held writes.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Traced restart, checkpoint failures and partial evidence.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked bounded status pages and confirmation reads.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Checked the revised description of memory lookups and durable handoffs.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Examined ownership, turn lifetimes and serialized fields.

#### Findings

- **F-001 (P2)** src-tauri/src/agents/interject.rs:453 — Unreadable queue state is treated as proof that no earlier input exists. A working command is saved, the daemon restarts and the queue cannot be read or decoded. A later command can see an empty queue during idle submission. Another writer can replace the unread file. The later input can overtake or erase earlier accepted text. Offline probes reproduced a permissions failure followed by an empty admission and a malformed file overwritten during persistence. A genuinely missing file and a readable batch behaved correctly. Failure to remove a previously loaded batch has a separate guard. See agents/interject.rs:448-458,568-576,732-755,836-845,958-975, daemon/runtime/mod.rs:1404-1407, daemon/runtime/inbound/feishu_cli.rs:392-412.
- **F-002 (P2)** src-tauri/src/agents/interject.rs:1220 — Another agent with the same opaque session ID can receive or remove numbered CLI text. A numbered entry survives eviction, restart and pruning. A different agent reporting the same ID polls first. The ordinary queue lookup lacks the agent kind. Session end and answer delivery also use that ID alone. The original CLI can lose text to another conversation. A matching active record of another kind can also hide its retained number. A probe used the ordinary poll before the identified Codex poll in the shared-ID restart scenario. The ordinary poll returned the retained message. The existing test covers Codex arriving first. A separate ID cannot address the batch. See agents/interject.rs:302-324,1113-1144,1220-1243,1276-1287, agents/registry.rs:2685-2696, daemon/runtime/inbound.rs:1154-1185, daemon/runtime/mod.rs:2081-2119,2172,2778-2811,2958-2963.
- **F-003 (P2)** src-tauri/src/agents/registry.rs:2577 — Restart can restore a working label without the evidence that ruled out queueing. After a missed turn end, a read reports idle, incomplete history following idle metadata or explicit unload. A prompt daemon restart preserves the working record alone. The original service subsequently cannot be reached or no longer lists the thread. A new numbered input can be queued against disproved work without a new turn. The old ID can also block a first tool after confirmed closure. The stop and load path retains active records, including the prior turn ID. The check and closed turn maps are absent from the serialized form. Same-process refusal, a fresh work event and a previously independent working client provide controls. See agents/registry.rs:156-162,294-342,623-654,2577-2614,2805-2810, daemon/runtime/mod.rs:1381-1383,1899-1900, daemon/runtime/inbound/feishu_cli.rs:468-481,610-668,687-753,839-915.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. REQ-002 and REQ-005 remain affected by agent identity, queue availability and restart behavior.

- P-001 — Sender and direct text checks precede numbered routing. Pending answers and approvals keep their separate paths. See channels/feishu.rs:888-936, feishu/router.rs:292-316 and daemon/runtime/inbound.rs:194-221,498-536.
- P-002 — A first tool can reserve a new number before registration. An unrelated agent sharing the session ID can mask an inactive CLI. See agents/registry.rs:2656-2717 and daemon/runtime/inbound.rs:2495-2543,3701-4060.
- P-003 — Profile discovery checks the original loaded owner. A restart loses the evidence that invalidated a stale fallback. See agents/codex_cli/idle.rs:44-145,229-263 and agents/registry.rs:2577-2614,2805-2810.
- P-004 — Atomic message claims precede dispatch. Ordered input depends on successfully restoring the previous queue. See daemon/runtime/inbound/feishu_cli.rs:200-227,295-331 and agents/interject.rs:836-925,958-995.
- P-005 — One text submission is attributed to the new turn by the client ID of its initiating input. A later match is an interjection. See agents/codex_cli/idle.rs:298-425 and agents/codex_cli/idle_tests.rs:174-188,458-468,655-681.
- P-006 — Queue persistence precedes the working acknowledgment. Failure to load an old queue escapes that protection. See daemon/runtime/inbound.rs:650-769,893-1010 and daemon/runtime/inbound/feishu_cli.rs:336-352,412-493.
- P-007 — A successful answer records the rendered IDs with its terminal result. A different agent can still access the numbered batch by its bare session ID. See app/coordinator.rs:774-809, daemon/recovery.rs:470-487,943-961 and daemon/runtime/mod.rs:2078-2119,2775-2815.
- P-008 — Both terminals showed progress and retained their separate words after more than an hour of inactivity. Local input worked afterward. See live-results.md, final candidate exercise on 25d29afa.

- O12-001 (F-001 at `sha256:441b3a96c8741b6976d31684f2fdfb9fcf0214cc7b2db23a63ab1203605b9834`), verified. Only the successful result's rendered IDs can settle the old request. A failed second preparation leaves omitted input queued. See daemon/recovery.rs:943-961 and daemon/runtime/mod.rs:8048-8109.
- O12-002 (F-002 at `sha256:441b3a96c8741b6976d31684f2fdfb9fcf0214cc7b2db23a63ab1203605b9834`), verified. The first new tool after a confirmed end is accepted in the running daemon and late tools for that closed turn are rejected. See agents/registry.rs:286-350,3423-3561. F-003 tracks a separate restart case.
- O12-003 (F-003 at `sha256:441b3a96c8741b6976d31684f2fdfb9fcf0214cc7b2db23a63ab1203605b9834`), unresolved. Pruning preserves restored numbered work on a normal load. F-002 still permits another agent to clear it.
- O11-002 (F-002 at `sha256:4cb4c716ec62ec5dca4d68512aea9a33206be588c74fac6b0a47c101e49c1912`), verified. Result settlement survives failed cleanup and acknowledgment without consuming identical later input. See daemon/runtime/live_update.rs:516,590,670 and daemon/runtime/mod.rs:7853-8109.
- O10-001 (F-001 at `sha256:d6992b79499ce03ce18bb563ae757a2a9d07c98501cd394eec340aeecb3fe789`), unresolved. The one-warning allowance and sender checks work for the original agent. F-002 still admits a different consumer.
- O8-001 (F-001 at `sha256:2e87d7288933f6a4246526cdb9eb1545693da40eaba48c1dc42953b8bed809e7`), unresolved. Ordered merging, prior consumption and redelivery are covered on a readable queue. F-001 permits bypass on initial read failure.

Round 12 M-001 verified. The module header at agents/interject.rs:4-7 distinguishes in-memory lookups from synchronous checkpoints before a numbered frame or answer. The boundaries match agents/interject.rs:659-718 and daemon/runtime/mod.rs:2190-2237.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 18 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Fork macOS 26 arm64, run 51866520084, attempt 13, job 160421306406 with SDK 26.5. pnpm build and pnpm test passed with 5,129 frontend tests across 322 files, 401 script tests and 25 skipped script cases.
- Fork macOS 26 arm64, run 51866520084, attempt 5, job 160375573478 with SDK 26.5. The runner reported high load and used two build jobs. cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast passed 5,651 main and 15 library tests with 15 ignored. All 64 selected names passed. cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings passed.
- Fork macOS 15 arm64, run 51866586721, attempt 12, job 160414325301 with SDK 26.2. The Dev installation and help, routing and relay checks passed. The signed binary, source, tree and commit matched the verified artifact.
- Local Mac verification passed pnpm build, 5,129 frontend and 402 script tests (24 skipped), 67 isolated Rust tests, Clippy and three isolated binary smoke checks.
- Real Mac exercise on 25d29afa passed S7.1 through S7.3. The resumed and fresh threads continued after 4,088 and 4,085 idle seconds. See [final candidate exercise](live-results.md#final-candidate-exercise-on-25d29afa).

All three required jobs passed for 25d29afa across the two Fork runs. GitHub reported both workflows as cancelled. The extra macOS 26 installation and macOS 15 Rust jobs were cancelled without a runner or executed steps. No upstream CI ran for this change.

#### Coverage Gaps

None.

[Next review](#round-14).

<a id="round-14"></a>

### Round 14 — incremental FAIL

Reviewed 934c9c06c9e56859099cacef57615972f89abad0 with fingerprint `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`. [Implementation treatment](implementation.md#event-67). [Previous review](#round-13).

<a id="round-14-f-001"></a>
<a id="round-14-f-002"></a>

#### Verdict

**FAIL** — Reusing a question can revive an invalid work report, and new work can retain a previous tool.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 934c9c06c9e56859099cacef57615972f89abad0. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`. Incremental since sha256:8851fa156bbc06e667889e6adcf9a14ba2869914eec00c03dc26cf5e0ca9b7e8. Reviewer decision mode.
- The change includes 17 updated files and the operator-approved restart rule. All eight partitions were rechecked. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer traced status, startup, receipts, terminal behavior and recovery. The specialist traced sender and profile authority, identity and single delivery.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Compared new registrations with restored calls and process resolution.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Checked which tool can take a numbered message.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Traced sender binding and same-ID agent separation.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Examined enumeration, cancellation, late process resolution and held hooks.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Compared failed initial reads with interrupted history and restart.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked pagination limits and single materialization of files.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Compared the branches that clear a work observation.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Checked weak references and lock ownership at delivery.

#### Findings

- **F-001 (P2)** src-tauri/src/agents/registry.rs:1593 — Rebuilding an old question can erase the observation that invalidated a working label. An ordinary shell question registers during thread enumeration. The check contradicts its working label. Automatic activation repeats the registration while restoring that question or resolving its process ID. The next command can promise queued delivery without a fresh work report, even after the service disappears. Both recovery and delayed process resolution reuse the registration path. Merely updating a known record leaves the observation intact. Across idle, incomplete history and unload, the extracted synchronous and delayed paths each lifted the guard. The six activity-only controls rejected the input. See daemon/runtime/live_update.rs:323-328,447-453, daemon/runtime/mod.rs:4296-4345,4588-4597,5624-5672, agents/registry.rs:1462-1484,1592-1593, daemon/runtime/inbound/feishu_cli.rs:123-184,368-373,486-500.
- **F-002 (P2)** src-tauri/src/agents/registry.rs:280 — A new work report can clear an idle observation without retiring the earlier tool. The CLI reports idle, history fails and turn hooks are missing. A new shell question registers work, or a named poll follows an anonymous one. The old waiter can take the new message and trigger an immediate receipt. A recorded old turn can also reject the new tool. The service path rotates the waiter after idle. Direct registration and first-tool promotion clear the observation without the same retirement. An isolated run admitted the stale waiting tool and refused the new tool. Without a waiter, the old ID took the queued text. Completed history closed that old ID. See agents/registry.rs:280-284,403-405,1272,1593,2677-2696,2759-2769,3959-4021,4057-4093, agents/codex_cli/idle.rs:254-259, agents/interject.rs:1020-1045,1065-1075,1415-1419, daemon/runtime/subs.rs:565-570,605-614.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The open defects affect REQ-005 and the one-delivery requirement of NFR-001. Code review precedes the next operator exercise.

- P-001 — Authorized private text and a numbered command reach dispatch. Other answers retain their routes. See channels/feishu.rs:888-934, feishu/router.rs:284-375 and daemon/runtime/inbound.rs:194-228,490-579.
- P-002 — The numbered status view survives expiry, preserves callbacks and falls back per page. See agents/registry.rs:1708-1734,2807-2842 and daemon/runtime/select.rs:329-365,453-480,738-877.
- P-003 — Only a uniquely bound service can submit to a loaded eligible TUI thread. See integrations/agent_profiles.rs:488-537 and agents/codex_cli/idle.rs:44-151,235-271.
- P-004 — A private marker prevents replay before number lookup. F-002 concerns which tool receives accepted input. See daemon/runtime/inbound/feishu_cli.rs:203-230,298-334 and agents/interject.rs:1020-1045.
- P-005 — One submission carries its own ID and confirmation checks the receiving turn and input position. See agents/codex_cli/idle.rs:307-435 and daemon/runtime/inbound/feishu_cli.rs:375-430.
- P-006 — Notices and final receipts follow the observed result. A stale tool can still trigger an incorrect immediate receipt. See feishu/client.rs:26-84,237-307 and daemon/runtime/subs.rs:565-614.
- P-007 — Question ownership and the terminal answer transaction protect unrelated input. Repeated activation is still mistaken for new work. See daemon/request.rs:1291-1312, app/coordinator.rs:775-826 and daemon/runtime/mod.rs:4296-4345,5660-5665.
- P-008 — The write addresses the same thread. Terminal progress and local follow-up on the final version remain a separate operator check. See agents/codex_cli/idle.rs:333-368 and plan.md:52.

- O13-001 (F-001 at `sha256:8851fa156bbc06e667889e6adcf9a14ba2869914eec00c03dc26cf5e0ca9b7e8`), verified. Missing, valid and unreadable queues have distinct startup and write behavior. Both numbered paths stop before service contact on failure. See agents/interject.rs:516-555,817-846 and daemon/runtime/inbound/feishu_cli.rs:339-347.
- O13-002 (F-002 at `sha256:8851fa156bbc06e667889e6adcf9a14ba2869914eec00c03dc26cf5e0ca9b7e8`), verified. Polls, answers, waiters, status actions, cleanup and receipts preserve the Codex owner through history eviction and same-ID collisions. See agents/interject.rs:343-362,1253-1286,1379-1419 and daemon/ask_dedup.rs:126-142.
- O13-003 (F-003 at `sha256:8851fa156bbc06e667889e6adcf9a14ba2869914eec00c03dc26cf5e0ca9b7e8`), unresolved. Restored evidence blocks unsupported work until a question is reconstructed or an earlier process lookup finishes. F-001 and F-002 show the remaining entry paths.
- O12-003 (F-003 at `sha256:441b3a96c8741b6976d31684f2fdfb9fcf0214cc7b2db23a63ab1203605b9834`), verified. Unread and interrupted entries survive history pruning. A matching explicit end invalidates them. See agents/interject.rs:366-388,1449-1474 and daemon/runtime/subs.rs:681-788.
- O10-001 (F-001 at `sha256:d6992b79499ce03ce18bb563ae757a2a9d07c98501cd394eec340aeecb3fe789`), verified. Request checkpoints distinguish rendered, failed and interrupted batches. The last recipient is checked in the result transaction. See daemon/recovery.rs:476-491,915-995 and daemon/runtime/mod.rs:7949-8215.
- O8-001 (F-001 at `sha256:2e87d7288933f6a4246526cdb9eb1545693da40eaba48c1dc42953b8bed809e7`), unresolved. The same-sender merge preserves order in agents/interject.rs:1081-1124. F-002 still allows an earlier tool to consume the batch after missed events.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Local isolated pnpm build and pnpm exec vitest run --maxWorkers=1 exited 0 with 5,129 tests in 322 files. The serial Node script run exited 0 with 402 passed and 24 skipped.
- Local cargo test --lib --offline and cargo clippy --all-targets --offline with warnings denied exited 0 on copied CLI and queue code (73 tests) and the extracted final result transaction (5 tests). The transaction harness uses the checked-in SQLite tables and a simulated queue recipient.
- Local registry and queue extraction passed 23 tests, including two supplemental controls, with clippy-driver warnings denied. Additional independent probes for the two review findings are reported separately.
- The operator requested final Mac acceptance after the clean review. The historical exercises on 25d29afa cover the procedure only.

Fork macOS 26 run 51902058181 and macOS 15 run 51902119113 both selected 934c9c06. GitHub cancelled their initial jobs with no runner and no executed steps. The jobs were requeued. No upstream check or successful installation is claimed.

#### Coverage Gaps

G-001 (blocking) — Complete Rust execution, installation and binary checks are outstanding for this candidate.

[Next review](#round-15).

<a id="round-15"></a>

### Round 15 — incremental FAIL

Reviewed a2213e0dfbedc36d1f65885fd0b7d18290d29207 with fingerprint `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`. [Implementation treatment](implementation.md#event-70). [Previous review](#round-14).

<a id="round-15-f-001"></a>

#### Verdict

**FAIL** — An idle history query that fails leaves the old turn blocking the next named tool.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at a2213e0dfbedc36d1f65885fd0b7d18290d29207. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`. Incremental since sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801. Reviewer decision mode.
- Two files changed. Seven partitions depend on them directly. All eight partitions were reviewed. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer traced status, startup, receipts, terminal behavior and recovery. The specialist traced sender and profile authority, identity and single delivery.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Compared new registrations with restored calls and process resolution.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Checked which tool can take a numbered message.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Traced sender binding and same-ID agent separation.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Examined enumeration, cancellation, late process resolution and held hooks.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Compared failed initial reads with interrupted history and restart.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked pagination limits and single materialization of files.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Compared the branches that clear a work observation.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Checked weak references and lock ownership at delivery.

#### Findings

- **F-001 (P2)** src-tauri/src/agents/codex_cli/idle.rs:256 — An unsuccessful history read leaves the earlier tool identity in force indefinitely. The original turn has queued text and a known ID but no end hook. The server reports idle, then the history read fails. After a missed turn start, the first tool identifies a new turn. The new tool and all further tools for the same turn are rejected until another work source intervenes. The queued text misses the next normal handoff. The lifecycle transport is best effort. While the history response is pending a different ID must not take over. No transition records that the read has failed. A new question or a completed history check already retires the old identity. The finding uses a named tool, with no assumption about anonymous CLI support. See agents/codex_cli/idle.rs:235-271, agents/registry.rs:386-418,755-776,2683-2703,2747-2777,3835-3840,3905-3909, daemon/runtime/mod.rs:2821-2845,2930-2939, integrations/agent_lifecycle.rs:133-140 and client/mod.rs:1163-1187,1216-1220. In an isolated socket fixture the server disconnected after reporting idle. Two successive named tools were rejected, the queue still contained one message and the old turn remained eligible. Matching completed history released it.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The remaining first-tool path affects ordered consumption under REQ-005. Real acceptance remains separate.

- P-001 — Authorized private text and a numbered command reach dispatch. Other answers retain their routes. See channels/feishu.rs:888-934, feishu/router.rs:284-375 and daemon/runtime/inbound.rs:194-228,490-579.
- P-002 — The numbered status view survives expiry, preserves callbacks and falls back per page. See agents/registry.rs:1708-1734,2807-2842 and daemon/runtime/select.rs:329-365,453-480,738-877.
- P-003 — Only a uniquely bound service can submit to a loaded eligible TUI thread. See integrations/agent_profiles.rs:488-537 and agents/codex_cli/idle.rs:44-151,235-271.
- P-004 — The private event marker precedes lookup and prevents re-admission across later work and number reassignment. See daemon/runtime/inbound/feishu_cli.rs:203-229,298-334,1799-1836,2030-2235.
- P-005 — One submission carries its own ID and confirmation checks the receiving turn and input position. See agents/codex_cli/idle.rs:307-435 and daemon/runtime/inbound/feishu_cli.rs:375-430.
- P-006 — Provisional and final messages reflect the matched result. F-001 can prevent the read receipt by blocking a legitimate consumer. See feishu/client.rs:26-84,237-307 and daemon/runtime/subs.rs:565-614.
- P-007 — Request reconstruction and late enrichment retain newer observations. F-001 is reached before post-tool registration. See daemon/runtime/mod.rs:3804-3834,4315-4355,5692-5707 and agents/registry.rs:280-289,2747-2777.
- P-008 — The write addresses the same thread. Terminal progress and local follow-up on the final version remain a separate operator check. See agents/codex_cli/idle.rs:333-368 and plan.md:52.

- O14-001 (F-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), verified. The shared activity handler separates new calls, reconstruction and PID enrichment. The extracted control cases passed. See daemon/runtime/mod.rs:3804-3834,4315-4355,5692-5707.
- O14-002 (F-002 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), unresolved. The original test protects the pending read. The first named tool after the read actually fails is still blocked, as shown by F-001.
- O14-003 (G-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O13-003 (F-003 at `sha256:8851fa156bbc06e667889e6adcf9a14ba2869914eec00c03dc26cf5e0ca9b7e8`), verified. The restored veto and closed turns survive duplicate question and PID handling. Unrelated independent clients retain permission. See agents/registry.rs:755-776,2654-2742,3626-3857.
- O8-001 (F-001 at `sha256:2e87d7288933f6a4246526cdb9eb1545693da40eaba48c1dc42953b8bed809e7`), verified. Unconsumed input precedes new numbered text with the same sender. Receipt and checkpoint identities survive interruptions and distinct equal inputs, including after a missed end. See agents/interject.rs:516-634,954-1124 and daemon/runtime/inbound/feishu_cli.rs:410-458,1697-1768. F-001 concerns admission of a later local tool.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Local isolated pnpm build and pnpm exec vitest run --maxWorkers=1 exited 0 with 5,129 tests in 322 files. The serial Node script run exited 0 with 402 passed and 24 skipped.
- Local cargo test --lib --offline and cargo clippy --all-targets --offline with warnings denied exited 0 on copied CLI and queue code (73 tests) and the extracted final result transaction (5 tests). The transaction harness uses the checked-in SQLite tables and a simulated queue recipient.
- Local clippy-driver with warnings denied passed the 38-case registration and queue harness. The coordinator separately checked the failed history path.
- Fork macOS 26, run 51905076588, attempt 1, job 160477194605. The frontend build and tests passed on SDK 26.5 with 5,129 frontend and 401 script tests, 25 skipped.
- The operator requested final Mac acceptance after the clean review. The historical exercises on 25d29afa cover the procedure only.

The macOS 26 (run 51905076588) and macOS 15 (run 51905151308) jobs for a2213e0d run separately from local repair and review. At this review only the frontend was confirmed. No upstream result is claimed.

#### Coverage Gaps

G-001 (blocking) — Complete Rust execution, installation and binary checks are outstanding for this candidate.

[Next review](#round-16).

<a id="round-16"></a>

### Round 16 — incremental FAIL

Reviewed 3cdbcd787e7238623eceacccbdf06d3778c605ea with fingerprint `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`. [Implementation treatment](implementation.md#event-73). [Previous review](#round-15).

<a id="round-16-f-001"></a>
<a id="round-16-f-002"></a>

#### Verdict

**FAIL** — The history checks are fixed. Confirmed unloading and overlapping card callbacks still leave delivery gaps.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 3cdbcd787e7238623eceacccbdf06d3778c605ea. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`. Incremental since sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae. Reviewer decision mode.
- Four files changed. All eight partitions depend on them directly. All eight partitions were reviewed. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer traced status retention, startup, receipts, request lifetime, compatibility and terminal continuity. The specialist checked sender authority, the original profile and duplicate suppression through queue recovery. A second isolated pair examined the complete feature concurrently and identified the two additional paths. The coordinator reproduced both before repair.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Traced each observation through new work and delayed callbacks.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Compared working interjections, idle continuation and waiting questions.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Verified the private sender, current recipient and original profile at the last decision.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Inspected the queue claim, registry lock, delivery ticket and shutdown boundary.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Distinguished initial failure, pending history, terminal failure and an active last turn.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Examined bounded confirmation and per-profile enumeration.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Checked the state transitions and regression cases at their owning layers.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Traced the lifetime of weak tool references and the request guard across asynchronous handoff.

#### Findings

- **F-001 (P2)** src-tauri/src/agents/registry.rs:2714 — Explicit unloading retires the previous turn only if its tool has already polled. A working CLI has an identified turn A without a tool. The original service lists the thread then reports notLoaded. The end of A and start of B go unreported. A later active reply has no turn ID and a numbered command queues successfully. The first tool for B cannot read that input. A late tool for A is still eligible. Conversely a reply for the wrong identity currently closes an existing poll despite lacking proof of unload. A local socket, registry and queue probe reproduced the missed delivery before and after restart without an earlier poll. With a poll, B received the pending message. A separate probe found a mismatched response wrongly closing an existing turn. Missing services and unlisted threads have no equivalent lifecycle observation. See agents/codex_cli/idle.rs:84-101,242-254, agents/registry.rs:314-344,399-411,755-783,2690-2714,2766-2789, daemon/runtime/mod.rs:2827-2842, daemon/runtime/inbound/feishu_cli.rs:498-505.
- **F-002 (P2)** src-tauri/src/daemon/runtime/select.rs:875 — Adding a status page replaces the receiver of earlier cards and can lose a click. The reader has selected the first page sender. The next page registers on the same live router before the reader sends the action. The old task exits. The send fails although the first page is still active. A callback already queued can also be lost if the stop notification wins the selection. In an isolated Tokio extraction the still-live router mapped the first page to a different sink after the second page registered. Sending through the previously selected sender failed. The selected path uses a substitute handler and requires no network call. The existing stale-refresh check inspects the card list and current owner only. See daemon/runtime/inbound.rs:69-87, daemon/runtime/select.rs:349-370,868-887,984-1077, feishu/router.rs:227-278.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The two defects affect REQ-005 and the status actions for REQ-002. The previous live run documents the test procedure only.

- P-001 — Authorized private text, an explicit number and a nonempty body enter this path. The handler checks the current bot before admission and again before writing. Waiting questions and approvals keep their original routes. See feishu/router.rs:292-315, channels/feishu.rs:888-938 and daemon/runtime/inbound.rs:194-222,490-546.
- P-002 — After cleanup a daemon-local number still selects the same eligible conversation. Display rechecks availability and keeps current pages and compose actions. The 401-row fixture covers pagination and per-page fallback. F-002 affects an action spanning registration of the next page. See agents/registry.rs:423-441,1721-1744,2825-2943, daemon/runtime/inbound/feishu_cli.rs:62-201 and daemon/runtime/select.rs:740-881.
- P-003 — The enabled profiles and Dev binding constrain discovery. The handler checks for a single loaded owner, an original TUI thread, readiness and usable history. A failed initial read grants no permission. See integrations/agent_profiles.rs:470-539, daemon/runtime/inbound/feishu_cli.rs:11-53,123-166,381-436 and agents/codex_cli/idle.rs:44-151,237-279.
- P-004 — An atomic marker binds one original event to the bot and sender before lookup. The marker survives reassignment and listener replacement. The queue tracks the receiving conversation through handoff and recovery. See daemon/runtime/inbound/feishu_cli.rs:203-230,304-340, agents/interject.rs:533-815,950-1124 and daemon/runtime/subs.rs:521-619.
- P-005 — A single turn/start on the verified connection includes earlier eligible text before the new body. Read-only confirmation distinguishes a matching first input from an interjection and an unknown outcome. See agents/codex_cli/idle.rs:202-280,316-443 and daemon/runtime/inbound/feishu_cli.rs:381-516.
- P-006 — The initial notice completes before a final receipt. The working path verifies the waiting turn and write result, restores undelivered text and protects the receipt order. An interrupted handoff has a bounded recovery path. See daemon/runtime/inbound/feishu_cli.rs:447-486, feishu/client.rs:237-311, daemon/runtime/subs.rs:506-617 and daemon/recovery.rs:920-987.
- P-007 — A new question may establish work. Restored questions and PID enrichment cannot. Failed history invalidates the old tool and permits the next current tool. Other agent types retain their own queues. F-001 concerns a separate transition after explicit unloading. See daemon/runtime/mod.rs:2075-2142,3811-3835,4333-4356, daemon/request.rs:1292-1312 and agents/registry.rs:2661-2791.
- P-008 — The command addresses the original loaded conversation without creating or resuming a thread. Terminal progress and subsequent local input are separate operator checks. See agents/codex_cli/idle.rs:335-376 and agents/codex_cli/idle_tests.rs:118-210,721-748.

- O15-001 (F-001 at `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`), verified. The socket fixture and first-tool cases in agents/registry.rs:3917-4076 confirm that a terminal read failure retires a previous tool with or without a waiter. A named first tool can receive the queued message after missed lifecycle events. Restart finishes a saved idle check. A matching active reply preserves the old hook.
- O15-002 (G-001 at `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O14-002 (F-002 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), verified. The registry tests at agents/registry.rs:3803-3841,4081-4359 and the registration path at daemon/runtime/mod.rs:3804-3834,4313-4355 distinguish named or anonymous tools and new questions from reconstruction and enrichment. Late closed tools cannot restore work.
- O14-003 (G-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Local isolated pnpm build and pnpm exec vitest run --maxWorkers=1 exited 0 with 5,129 tests in 322 files. The serial Node script run exited 0 with 402 passed and 24 skipped.
- Local cargo test --lib --offline and cargo clippy --all-targets --offline with warnings denied passed on the command and queue harness (74 tests). The coordinator checked that the observer, test and queue sources matched the reviewed files byte for byte.
- The registry harness passed 54 checks and four supplemental probes with overlapping coverage. They covered the first tool after failed history with missing lifecycle events, held and delayed polls, and guard reload. This is separate from the full native suite.
- The operator deferred final real Mac acceptance to the reviewed build. The earlier 25d29afa exercise is historical.

The five Fork jobs across the two runs were cancelled before any runner or step was recorded. No upstream CI ran. The operator directed local review and repair to proceed independently.

#### Coverage Gaps

G-001 (blocking) — Complete Rust execution, installation and binary checks are outstanding for this candidate.

[Next review](#round-17).

<a id="round-17"></a>

### Round 17 — incremental FAIL

Reviewed 42cdba6f8cb08776e5a1d6464dd359f8d5414cef with fingerprint `sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd`. [Implementation treatment](implementation.md#event-76). [Previous review](#round-16).

<a id="round-17-f-001"></a>
<a id="round-17-m-001"></a>
<a id="round-17-m-002"></a>

#### Verdict

**FAIL** — Unloading and callback retention are fixed. Initial registration of a later page can still depend on an unrelated channel.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 42cdba6f8cb08776e5a1d6464dd359f8d5414cef. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd`. Incremental since sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e. Reviewer decision mode.
- Seven files changed. All eight partitions depend on them directly. All eight partitions were reviewed. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer traced discovery, submission, receipt ordering, answer delivery and terminal continuity. The specialist followed credentials and native bindings through deduplication and recovery. A second independent pair examined the complete change.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Separated positive evidence of unload from an identity mismatch.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Checked retained numbers, card actions and interjections on current work.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Traced current bot, sender, client and checkpoint recipient.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Checked route ownership, status serialization, hook lifetime and delayed callbacks.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Examined restoration with and without previous polls and legacy guard data.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked page limits, card refresh and confirmation bounds.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Compared receiver changes with the established router replacement policy.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Inspected weak ownership, mutex scopes and receiver lifetime during asynchronous dispatch.

#### Findings

- **F-001 (P2)** src-tauri/src/daemon/runtime/select.rs:369 — A new status page waits for unrelated channel setup before its first callback can be routed. A multi-page Feishu status reply starts while an existing DingTalk picker is awaiting reconnection. The refresh installs page one but still awaits the other channel. Page two registers during that wait. The second card is visible but its View action receives an empty acknowledgment and no detail until the other connection and a later refresh complete. An extracted local fixture with a live Feishu router and a held DingTalk connection gate had both Feishu pages on the ledger. The first had a sender and the second had none. Even the first page had no sender until the background refresh ran. The fixture used the real connection slot and picker logic with simulated network setup. See daemon/runtime/inbound.rs:69-87,141-153, daemon/runtime/select.rs:356-370,740-768,821-897, daemon/runtime/mod.rs:1793-1796,5486-5494,6749-6754,6807-6831, feishu/router.rs:266-272,299-326.

##### Maintenance Suggestions

- **M-001** src-tauri/src/agents/registry.rs:2658 — The comment describes prior generations but leaves the distinct same-generation return value unexplained. A matching older reply can return true without updating the newer state. Identify which work report owns the checks and when an older reply may agree with the latest result without replacing it. Readers can tell why a successful observation need not have mutated the registry when tracing the new unload and mismatch branches. Change documentation only. Preserve the first-check boundary and the latest value. See agents/registry.rs:2658-2690,2816-2822.
- **M-002** src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:244 — The matching and mismatched unload branches and the two history branches are now mapped to the same reasons in two separate matches. Centralize the common reason mapping and keep the idle and working transition decisions at the submit site. The work refusal and final check paths can use one exhaustive mapping for the same states. Keep the current localized text and all actions on absent, idle and active observations. See daemon/runtime/inbound/feishu_cli.rs:244-256,574-582.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. REQ-002 includes working actions on every successful page. One schedule can leave a new page without an action. Prior live results remain historical.

- P-001 — The dedicated path requires authorized private text and explicit numbering. Answers, approvals and unsupported channels retain their previous routes. See channels/feishu.rs:899-934, feishu/router.rs:340-363 and daemon/runtime/inbound.rs:499-536.
- P-002 — The same daemon number resolves an available CLI after registry expiry. A live selection receiver keeps its earlier callback senders as the page set changes. F-001 concerns the new page before its initial binding. See agents/registry.rs:2828-2862,3071-3109 and daemon/runtime/select.rs:821-897.
- P-003 — The lookup uses the approved profile set, checks for one loaded owner and distinguishes a mismatched identity from an explicit unload. See integrations/agent_profiles.rs:490-544, development/session.rs:76-109 and agents/codex_cli/idle.rs:44-159,248-279.
- P-004 — One persistent admission precedes number lookup. Checkpoints identify the original conversation and recipient through delivery and restart. See daemon/runtime/inbound/feishu_cli.rs:203-230,318-345,426-470 and agents/interject.rs:954-1123,1253-1285.
- P-005 — Only one submission is possible. Matching turn, input identity and position determine the final result. Confirmation cannot retry an uncertain send. See agents/codex_cli/idle.rs:248-279,314-442 and agents/codex_cli/idle_tests.rs:302-451,724-904.
- P-006 — Ordered receipts follow verified delivery. The working path checks both frames. An undelivered result restores queue order. See daemon/runtime/inbound/feishu_cli.rs:361-378,425-525,553-598, daemon/runtime/subs.rs:553-617 and daemon/recovery.rs:454-493.
- P-007 — Explicit unload retires earlier work even without a tool. Mismatched metadata leaves the previous identity intact. The integration preserves separate agent queues and waiting questions. See agents/registry.rs:2669-2718,2768-2792,3733-3825 and daemon/runtime/mod.rs:2060-2191.
- P-008 — Submission refers only to the existing loaded thread. The terminal remains an operator test on the reviewed build. See agents/codex_cli/idle.rs:314-375 and plan.md:52.

- O16-001 (F-001 at `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`), verified. The registry coverage at agents/registry.rs:3733-3825 exercises both poll states with and without restart. Only an original CLI unload closes the earlier turn. Missing owners and mismatched metadata do not supply that proof.
- O16-002 (F-002 at `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`), verified. The current router check and sender reuse at daemon/runtime/select.rs:821-897,1106-1155 and feishu/router.rs:189-203 preserve in-flight callbacks, release removed keys and leave transferred routes alone. Connection replacement selects a new receiver.
- O16-003 (G-001 at `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O15-002 (G-001 at `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O14-003 (G-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Local isolated pnpm build and pnpm exec vitest run --maxWorkers=1 exited 0 with 5,129 tests in 322 files. The serial Node script run exited 0 with 402 passed and 24 skipped.
- The local CLI and queue harness passed 75 tests and Clippy, the registry harness passed 60 checks with overlap. Three extracted callback tests passed with warnings denied. Full verification is tracked separately.
- The operator requested independent review before the final real Mac exercise. The earlier live records do not count as evidence for this revision.
- An extracted two-channel case on this revision held a connection gate. It failed with a missing callback sender for the second Feishu status page. See F-001.

The Fork checks have no verified native results for this revision. Local review and repair proceeded independently. No upstream CI ran.

#### Coverage Gaps

G-001 (blocking) — Complete Rust execution, installation and binary checks are outstanding for this candidate.

[Next review](#round-18).

<a id="round-18"></a>

### Round 18 — incremental FAIL

Reviewed ba939b0ac631fb434ef1320b77d9987771669b72 with fingerprint `sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef`. [Implementation treatment](implementation.md#event-79). [Previous review](#round-17).

<a id="round-18-f-001"></a>
<a id="round-18-f-002"></a>

#### Verdict

**FAIL** — Immediate page binding works. Two waits can outlive the permissions for their later actions.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at ba939b0ac631fb434ef1320b77d9987771669b72. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef`. Incremental since sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd. Reviewer decision mode.
- Three files changed. All eight partitions depend on them directly. All eight partitions were reviewed. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer traced discovery, submission, receipt ordering, answer delivery and terminal continuity. The specialist followed credentials and native bindings through deduplication and recovery. A second independent pair examined the complete change.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Separated positive evidence of unload from an identity mismatch.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Checked retained numbers, card actions and interjections on current work.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Traced current bot, sender, client and checkpoint recipient.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Checked route ownership, status serialization, hook lifetime and delayed callbacks.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Examined restoration with and without previous polls and legacy guard data.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked page limits, card refresh and confirmation bounds.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Compared receiver changes with the established router replacement policy.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Inspected weak ownership, mutex scopes and receiver lifetime during asynchronous dispatch.

#### Findings

- **F-001 (P2)** src-tauri/src/daemon/runtime/inbound.rs:2559 — Status details can be generated for a former recipient after asynchronous discovery. While a direct status detail or a detached card click awaits CLI discovery, the operator disables the channel or replaces the recipient or credentials. The old recipient can receive details read after the change. A delayed click can also activate the channel after access or automatic activation is withdrawn. The extracted direct and card handlers replied to the old recipient after a change. Disabling the channel during the reply also failed to suppress subsequent activation. Receipt of a previous submission result is a separate operation and reads no new transcript. See daemon/runtime/inbound.rs:42-105,205-225,2539-2585, daemon/runtime/select.rs:1239-1329,1414-1418, daemon/runtime/mod.rs:6743-6753,6817-6831, autochannel.rs:923,1005-1020.
- **F-002 (P2)** src-tauri/src/daemon/runtime/inbound.rs:510 — A numbered command can activate a channel after its original binding changes. An incoming command waits behind another listener. While it waits the operator changes the Feishu binding or turns off auto-activation. The handler can switch the active channel, trigger backfill and send a receipt before dispatch rechecks the sender. A credential or endpoint change can also leave dispatch eligible. The isolated handler activated the channel and requested backfill across five binding changes. The app and recipient checks ran only afterward. An unchanged binding provided the positive control. See daemon/runtime/inbound.rs:499-531,2781-2861, daemon/runtime/inbound/feishu_cli.rs:306-318,358-407, daemon/runtime/mod.rs:6807-6831.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The status and ordered message paths need to preserve the original authorization through their effects. See F-001 and F-002. Final terminal checks are deferred until clean review.

- P-001 — The channel filters explicit commands and protects answers. F-001 and F-002 cover authorization checks lost across newly added waits. See feishu/router.rs:340-365, daemon/runtime/inbound.rs:194-221,499-535 and daemon/runtime/inbound/feishu_cli.rs:232-240,306-318.
- P-002 — The original number and callbacks survive cleanup and overlapping refreshes. F-001 affects the subsequent detail reply. See agents/registry.rs:2829-2864,3072-3119 and daemon/runtime/select.rs:54-65,754-920,1182-1228,1313-1329.
- P-003 — The lookup uses the approved profile set, checks for one loaded owner and distinguishes a mismatched identity from an explicit unload. See integrations/agent_profiles.rs:490-544, development/session.rs:76-109 and agents/codex_cli/idle.rs:44-159,248-279.
- P-004 — One persistent admission precedes number lookup. Checkpoints identify the original conversation and recipient through delivery and restart. See daemon/runtime/inbound/feishu_cli.rs:203-230,318-345,426-470 and agents/interject.rs:954-1123,1253-1285.
- P-005 — Only one submission is possible. Matching turn, input identity and position determine the final result. Confirmation cannot retry an uncertain send. See agents/codex_cli/idle.rs:248-279,314-442 and agents/codex_cli/idle_tests.rs:302-451,724-904.
- P-006 — Ordered receipts follow verified delivery. The working path checks both frames. An undelivered result restores queue order. See daemon/runtime/inbound/feishu_cli.rs:361-378,425-525,553-598, daemon/runtime/subs.rs:553-617 and daemon/recovery.rs:454-493.
- P-007 — Closed turns cannot claim fresh input. Waiting questions keep their own answer path. F-002 affects automatic channel activation before dispatch. See agents/registry.rs:2634-2814, agents/interject.rs:663-817 and daemon/runtime/inbound.rs:509-522,2845-2861.
- P-008 — Submission refers only to the existing loaded thread. The terminal remains an operator test on the reviewed build. See agents/codex_cli/idle.rs:314-375 and plan.md:52.

- O17-001 (F-001 at `sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd`), verified. Immediate registration on the live Feishu router keeps the new page actionable during another channel's delayed refresh. No connection is created by this path. See daemon/runtime/select.rs:54-65,846-920,1182-1228.
- O17-002 (G-001 at `sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O16-003 (G-001 at `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O15-002 (G-001 at `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O14-003 (G-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.

Round 17 M-001 and M-002 verified. The documentation at agents/registry.rs:2658-2660 separates new work from a matching older observation within one work report. The generation comparisons did not change. The submission path and work refusal share an exhaustive reason mapping at daemon/runtime/inbound/feishu_cli.rs:244-251,570-581. The extracted before-and-after comparison passed all 16 transition cases and seven refusal reasons.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Local isolated pnpm build and pnpm exec vitest run --maxWorkers=1 exited 0 with 5,129 tests in 322 files. The serial Node script run exited 0 with 402 passed and 24 skipped.
- The extracted live routing checks passed four tests, including a simulated second channel waiting for connection. Full verification is pending separately.
- The CLI and queue harness passed 75 checks and Clippy with identical source. The registry harness predates a comment-only edit.
- An isolated before and after comparison verified all 16 transition combinations and seven refusal reasons.
- The operator requested real Mac acceptance after clean code review. The earlier operator runs are historical.
- Local Rust probes used in-memory request and activation counters. Two cases failed with an unchanged control passing. The separate card probe reproduced an old-recipient reply and an incorrect channel activation.

No verified native execution or installation was available for this commit when the two regressions were reproduced. The operators of the local checks did not wait for the Fork queue. No upstream CI ran.

#### Coverage Gaps

G-001 (blocking) — Complete Rust execution, installation and binary checks are outstanding for this candidate.

[Next review](#round-19).

<a id="round-19"></a>

### Round 19 — incremental FAIL

Reviewed 79ee4d4762dd2ac7b955346f12e9437439e43137 with fingerprint `sha256:70acb7bccf1dd462fd8ae6eed12ee3996290b73dfafad32be4e85929ca2a77dd`. [Implementation treatment](implementation.md#event-82). [Previous review](#round-18).

<a id="round-19-f-001"></a>

#### Verdict

**FAIL** — The checks across discovery and activation hold. An evicted registration can still receive previously queued text that its sender can no longer inspect or withdraw.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 79ee4d4762dd2ac7b955346f12e9437439e43137. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:70acb7bccf1dd462fd8ae6eed12ee3996290b73dfafad32be4e85929ca2a77dd`. Incremental since sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef. Reviewer decision mode.
- Three files changed. All eight partitions depend on them directly. All eight partitions were reviewed. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer followed discovery, delivery, pending controls, receipts and the terminal handoff. A trust specialist checked sender, profile and durable recipient identity. A second independent pair reviewed the full change.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Compared recent and retired registration identity through every numbered command.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Checked the advertised ability to inspect and revoke unread interjections.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Followed the original app, recipient, endpoint and credentials across waits.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Checked guards, listener order and response delivery under replacement.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Traced expiry, loss of registration history, recovery and uncertain deliveries.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked page limits, bounded verification and connection reuse.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Compared registration lookup in each dispatch path and reuse of the binding check.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Checked lock lifetimes, canceled futures and ownership of pending receipts.

#### Findings

- **F-001 (P2)** src-tauri/src/daemon/runtime/inbound.rs:499 — A retained Feishu number loses its pending message controls. After an unread numbered message outlives the PID-less registration, enough other sessions end to evict the record from ordinary history. The number can still appear in status. Inspection and withdrawal both report it missing. The next eligible numbered input can still deliver the old text. The regular lookup omits a retained number. Delivery still resolves it and keeps the unread text. The existing tests and help promise inspection and withdrawal even without an active send channel. See daemon/runtime/inbound.rs:485-535,603-623,1575-1596, daemon/runtime/inbound/feishu_cli.rs:62-66,416-433,1090-1132, agents/registry.rs:2829-2864,5604-5648, agents/interject.rs:1081-1123,1180-1208, i18n.rs:784-785,926-929.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. F-001 limits existing queue controls when a numbered command must preserve earlier unread input. The final real Mac exercises follow a clean review.

- P-001 — Explicit direct commands stay separate from answers. Waiting handlers check the recipient before activating and dispatching. See feishu/router.rs:340-365, daemon/runtime/inbound.rs:251-269,538-590 and daemon/runtime/inbound/feishu_cli.rs:306-315,390-403.
- P-002 — The list retains numbers and callbacks after turnover. F-001 identifies inconsistent resolution for pending queue controls. See agents/registry.rs:423-439,2829-2864,3072-3119, daemon/runtime/inbound/feishu_cli.rs:123-200 and daemon/runtime/select.rs:8-65,472-493.
- P-003 — The observer checks the approved roots, unique CLI thread, original service and prior turn before admitting an idle write. See integrations/agent_profiles.rs:492-544, development/session.rs:601-615 and agents/codex_cli/idle.rs:44-159,248-278.
- P-004 — An atomic admission uses the original message ID and sender. The checkpoint and merge preserve the destination and order. See daemon/runtime/inbound/feishu_cli.rs:203-230,306-338 and agents/interject.rs:663-814,954-963,1057-1123.
- P-005 — Only the submitted turn and initiating client input establish a start. The confirmation path cannot repeat the write. See agents/codex_cli/idle.rs:248-279,314-441 and agents/codex_cli/idle_tests.rs:302-440,743-904.
- P-006 — Submission precedes the verified result. Pending counts precede read receipts and retry of an idle receipt keeps its UUID. See daemon/runtime/inbound/feishu_cli.rs:414-484, feishu/client.rs:239-304 and daemon/runtime/inbound.rs:736-809,1022-1099.
- P-007 — Answers and hook delivery keep distinct handoffs. F-001 affects the ability to withdraw input before the next handoff. See daemon/runtime/inbound.rs:485-535,603-623,1575-1596, daemon/runtime/subs.rs:552-620 and daemon/recovery.rs:941-990.
- P-008 — The code submits once to the loaded thread. Terminal continuity remains a separate test of the reviewed build. See agents/codex_cli/idle.rs:325-374 and plan.md:52.

- O18-001 (F-001 at `sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef`), verified. The handler checks the original Feishu binding before and after discovery and before responding. Card acknowledgment and admission ownership survive revocation. Automatic activation is checked again before the effect. See daemon/runtime/inbound.rs:42-102,2588-2645 and daemon/runtime/select.rs:1313-1344,1424-1455.
- O18-002 (F-002 at `sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef`), verified. Waiting numbered sends check the original sender and binding before activation and dispatch, with another check before writing. The isolated replacement and unchanged cases passed. See daemon/runtime/inbound.rs:547-577,4042-4073 and daemon/runtime/inbound/feishu_cli.rs:306-315,388-407.
- O18-003 (G-001 at `sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O17-002 (G-001 at `sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O16-003 (G-001 at `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O15-002 (G-001 at `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.
- O14-003 (G-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), unresolved. Full Rust execution and installation evidence for the reviewed code remain pending. See G-001.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Local isolated pnpm build and pnpm exec vitest run --maxWorkers=1 exited 0 with 5,129 tests in 322 files. The serial Node script run exited 0 with 402 passed and 24 skipped.
- Isolated Rust handlers with simulated network, storage and slot effects passed nine command checks. Eight callback cases and three extracted card tests passed.
- Local CLI and queue checks passed 75 cases and strict Clippy on identical sources. The coordinator tracks complete native verification separately.
- The operator deferred final real Mac acceptance until clean code review. T07 records on 25d29afa are historical.
- An isolated handler and queue probe simulated CLI state and transport. The ninth subsequent session end allowed inspection and withdrawal. After the tenth, the number stayed visible but both operations failed and the next input included the old text.

The native jobs had not started when the local review identified a reproducible queue control problem. The operator requested independent local review and repairs while the Fork tests wait. No upstream CI ran.

#### Coverage Gaps

G-001 (blocking) — Complete Rust execution, installation and binary checks are outstanding for this candidate.

[Next review](#round-20).

<a id="round-20"></a>

### Round 20 — incremental FAIL

Reviewed f3212d788268987654587b662e2dee94591e7cf3 with fingerprint `sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a`. [Implementation treatment](implementation.md#event-85). [Previous review](#round-19).

<a id="round-20-f-001"></a>
<a id="round-20-f-002"></a>
<a id="round-20-f-003"></a>

#### Verdict

**FAIL** — Recent history bypasses the sender filter, ordinary queries change the daemon lifetime and a withdrawal can race a rendered answer.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at f3212d788268987654587b662e2dee94591e7cf3. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a`. Incremental since sha256:70acb7bccf1dd462fd8ae6eed12ee3996290b73dfafad32be4e85929ca2a77dd. Reviewer decision mode.
- Three files changed. All eight partitions depend on them directly. All eight partitions were reviewed. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer followed discovery, delivery, pending controls, receipts and the terminal handoff. A trust specialist checked sender, profile and durable recipient identity. A second independent pair reviewed the full change.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Traced the overlap between recent history and retained numbers.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Checked pending message control, delivery and withdrawal notices.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Tracked the original sender after rebinding and compared the two number lookups.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Compared edits on both sides of an answer checkpoint and detached hook handoffs.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Checked storage failure, recovery and the idle shutdown assertion.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Inspected pagination and the effect of command admission on daemon lifetime.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Compared queue filters and the two paths for clearing input.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Traced ownership of queue guards, sender handles and receipt batches.

#### Findings

- **F-001 (P2)** src-tauri/src/daemon/runtime/inbound.rs:513 — Recent history can bypass the sender and withdrawal checks on a retained registration. The PID-less CLI registration expires and remains in ordinary history as well as the retained set. A replacement recipient can view or remove earlier pending input. The ordinary clear can report success when persistence fails. After expiry, the local probe returned the previous sender's input after changing the bot. After eviction the filtered path refused it. See agents/registry.rs:1875-1889,2829-2863,2892-2896, daemon/runtime/inbound.rs:503-527,648,1493,1620-1623, daemon/runtime/inbound/feishu_cli.rs:71-110, agents/interject.rs:1189-1246.
- **F-002 (P2)** src-tauri/src/daemon/runtime/inbound.rs:571 — Ordinary inspection now prevents automatic idle exit. A query such as /msg 7 without text is awaiting an ordinary reply about a missing number. The daemon remains active for a command that previously needed no protection. The native regression expected automatic exit to remain possible. An isolated counter observed one active guard while this reply was pending. See daemon/runtime/inbound.rs:571-597, daemon/runtime/mod.rs:582-602,7542-7594.
- **F-003 (P2)** src-tauri/src/agents/interject.rs:342 — A withdrawal can erase input already included in a rendered answer. An answer carrying a numbered interjection has passed its queue checkpoint and is waiting for terminal storage. The user clears or replaces pending input before that transaction finishes. The clear can report withdrawal while the caller still receives the old input. Removing the original entries also loses the consumption receipt. Before checkpoint a missing ID prevents the handoff. After checkpoint a waiting caller receives the saved answer even if the general queue operation discarded its entries. See agents/interject.rs:342-351,777-811,875,1194,1360-1385, app/coordinator.rs:780-836, daemon/recovery.rs:476-490,947-987, daemon/runtime/live_update.rs:673-691, daemon/runtime/inbound.rs:1620-1626.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. F-001 and F-003 affect ordered working delivery and withdrawal. F-002 extends the admission policy to ordinary queries. Real Mac acceptance follows clean review.

- P-001 — Sender checks prevent delivery by a former recipient. F-001 affects ownership of earlier queue contents. See feishu/router.rs:340-365, daemon/runtime/inbound.rs:257-269,346-358,586-603 and daemon/runtime/inbound/feishu_cli.rs:416-448.
- P-002 — Page actions and retained number lookup work. F-001 concerns the overlap with ordinary history. See agents/registry.rs:2829-2864,3072-3119, daemon/runtime/inbound.rs:104-153,2620-2678 and daemon/runtime/select.rs:8-66.
- P-003 — The verified roots and loaded owner exclude ambiguous or unrelated clients. See integrations/agent_profiles.rs:486-543, daemon/runtime/inbound/feishu_cli.rs:11-35 and agents/codex_cli/idle.rs:71-159,325-346.
- P-004 — Claims and single submission preserve original identity. F-001 and F-003 affect separate queue controls. See daemon/runtime/inbound/feishu_cli.rs:247-274,350-381 and agents/interject.rs:695-717,1090-1132,1216-1245.
- P-005 — Only the submitted turn and initiating client input establish a start. The confirmation path cannot repeat the write. See agents/codex_cli/idle.rs:248-279,314-441 and agents/codex_cli/idle_tests.rs:302-440,743-904.
- P-006 — Pending count and receipt ordering hold. F-002 changes activity lifetime and F-003 can lose a receipt. See daemon/runtime/mod.rs:113-171,7542-7594, daemon/runtime/inbound.rs:760-839 and feishu/client.rs:248-304.
- P-007 — Question and hook handling remain distinct. F-003 identifies a destructive edit after the answer was prepared. See agents/interject.rs:342-351,777-811,875,1194 and daemon/recovery.rs:947-987.
- P-008 — The code submits once to the loaded thread. Terminal continuity remains a separate test of the reviewed build. See agents/codex_cli/idle.rs:325-374 and plan.md:52.

- O19-001 (F-001 at `sha256:70acb7bccf1dd462fd8ae6eed12ee3996290b73dfafad32be4e85929ca2a77dd`), unresolved. The exclusive lookup works once the number leaves ordinary history. Before that, both snapshots contain it and pending controls skip the original sender filter. See F-001.
- O19-002 (G-001 at `sha256:70acb7bccf1dd462fd8ae6eed12ee3996290b73dfafad32be4e85929ca2a77dd`), unresolved. The native job reported one idle-exit regression. A clean complete build, Clippy and signed installation remain outstanding. See G-001.
- O18-003 (G-001 at `sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef`), unresolved. The native job reported one idle-exit regression. A clean complete build, Clippy and signed installation remain outstanding. See G-001.
- O17-002 (G-001 at `sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd`), unresolved. The native job reported one idle-exit regression. A clean complete build, Clippy and signed installation remain outstanding. See G-001.
- O16-003 (G-001 at `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`), unresolved. The native job reported one idle-exit regression. A clean complete build, Clippy and signed installation remain outstanding. See G-001.
- O15-002 (G-001 at `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`), unresolved. The native job reported one idle-exit regression. A clean complete build, Clippy and signed installation remain outstanding. See G-001.
- O14-003 (G-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), unresolved. The native job reported one idle-exit regression. A clean complete build, Clippy and signed installation remain outstanding. See G-001.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- Local isolated pnpm build and pnpm exec vitest run --maxWorkers=1 exited 0 with 5,129 tests in 322 files. The serial Node script run exited 0 with 402 passed and 24 skipped.
- Isolated command probes on the repair compared nine subsequent session endings with ten. Owner filtering, preservation of unrelated entries and failed withdrawal were exercised. The command transport and CLI service were simulated.
- A queue-only rustc harness passed 50 checks. The coordinator handles current native execution, installation and smoke checks separately.
- The operator deferred real Mac acceptance until after a clean code review. The T07 exercise on 25d29afa is historical.
- The local command comparison reproduced the binding issue before history eviction. A separate guard counter reproduced the unexpected activity during an ordinary query.
- Fork macOS 26 arm64, run 51920354457, attempt 1, job 160525903314 with SDK 26.5. cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast passed 15 library tests and 5,696 main tests with 15 ignored. The failure in feishu_commands_prevent_idle_exit_only_while_their_replies_are_in_flight prevented Clippy.

The source and tree were pinned to the reviewed commit in the isolated Fork job. The regression is reproduced locally. No upstream CI ran.

#### Coverage Gaps

G-001 (blocking) — Complete Rust execution, installation and binary checks are outstanding for this candidate.

[Next review](#round-21).

<a id="round-21"></a>

### Round 21 — incremental FAIL

Reviewed fbf61f6cb4e655d906ad65aa06929bc3f883df8b with fingerprint `sha256:70be166684067ea7d4f626f0090c7c08c033292ddb186a112e8f8f067f0da886`. [Implementation treatment](implementation.md#event-88). [Previous review](#round-20).

<a id="round-21-f-001"></a>
<a id="round-21-f-002"></a>

#### Verdict

**FAIL** — An activation wait precedes the retained request guard. A competing local turn can also arrive before its registration update.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at fbf61f6cb4e655d906ad65aa06929bc3f883df8b. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:70be166684067ea7d4f626f0090c7c08c033292ddb186a112e8f8f067f0da886`. Incremental since sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a. Reviewer decision mode.
- Two files changed. Five partitions depend on them directly. All eight partitions were reviewed. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer followed discovery, delivery, pending controls, receipts and the terminal handoff. A trust specialist checked sender, profile and durable recipient identity. A second independent pair reviewed the full change.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Followed the transition from idle to an identified running turn.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Compared the two competing-input outcomes and pending queue controls.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Examined sender identity from activation to withdrawal and work admission.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Traced activation and reply guards and the delay between local work and its start hook.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Verified mixed-answer persistence, abandonment and later editing.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Checked ordinary reply lifetimes, bounded confirmation and stale history turnover.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Compared paired admission and registration checks at each effect.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Tracked the weak answer owner, pending iterators and asynchronous request guards.

#### Findings

- **F-001 (P2)** src-tauri/src/daemon/runtime/inbound.rs:577 — A retained queue operation can lose its chance to complete before activation finishes. A retained number is inspected or cleared when automatic activation has to switch the channel and send a receipt. The daemon can exit while activation is waiting and leave the requested withdrawal undone. A local probe found zero active guards in the activation future for a retained number. The original query test disables activation. See daemon/runtime/inbound.rs:516-523,577-596,2894-2903,2958-2968, daemon/runtime/mod.rs:148-172,1595,7542-7595.
- **F-002 (P2)** src-tauri/src/daemon/runtime/inbound/feishu_cli.rs:540 — A local turn that wins during the idle check can still cause a refusal. The service reports idle and then identifies a new running turn. Its lifecycle hook has not updated the idle registration yet. The numbered input neither joins the local work nor reaches the queue. An isolated command using a running turn identity produced an empty queue. The preflight test recognizes the state but ends before the enqueue decision. See agents/codex_cli/idle.rs:253-266, agents/registry.rs:339-345,2702,2752-2755, daemon/runtime/inbound/feishu_cli.rs:540-557,631, agents/codex_cli/idle_tests.rs:640-675.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. F-001 affects the lifetime of a pending operation. F-002 concerns the agreed race between local and remote input. Terminal exercises remain deferred until clean review.

- P-001 — The sender and configuration are checked after listener waits. F-001 concerns admission before activation. See feishu/router.rs:340-365, daemon/runtime/inbound.rs:257-269,577-608 and daemon/runtime/inbound/feishu_cli.rs:415-447.
- P-002 — The retained set also covers recent history. Pages and queue controls keep the original number. See agents/registry.rs:2829-2864,3072-3119, daemon/runtime/select.rs:346-380 and daemon/runtime/inbound.rs:505-526.
- P-003 — Verified System profiles and Dev isolation restrict submissions to a unique loaded CLI. See development/session.rs:70-109, integrations/agent_profiles.rs:489-535 and agents/codex_cli/idle.rs:44-159,248-277.
- P-004 — One durable reservation covers the original identity. Retained withdrawal leaves unrelated input and receipts intact. See daemon/runtime/inbound/feishu_cli.rs:247-274,458-506 and agents/interject.rs:1222-1263,1695-1784.
- P-005 — The write and confirmation cannot repeat the submission. F-002 affects the transition before that write. See agents/codex_cli/idle.rs:253-266,314-442 and agents/registry.rs:2741-2758.
- P-006 — The submission notice precedes attribution and pending counts precede read receipts. F-001 and F-002 concern admission. See daemon/runtime/inbound/feishu_cli.rs:489-557, daemon/runtime/inbound.rs:577-596,760-839 and feishu/client.rs:243-301.
- P-007 — Editing pending input preserves the prepared batch and its receipts until commitment or abandonment. See agents/interject.rs:256-273,352-371,797-830,2073-2133 and daemon/recovery.rs:921-987.
- P-008 — Only the original loaded thread receives direct input. Both terminal forms require separate live verification. See agents/codex_cli/idle.rs:342-374 and plan.md:52.

- O20-001 (F-001 at `sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a`), verified. The retained queue path takes precedence even for a recently ended row. The sender check, failed-save rollback and mixed-source controls passed at zero, nine, ten and twenty later endings. See daemon/runtime/inbound.rs:505-526,4043-4111.
- O20-002 (F-002 at `sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a`), unresolved. Ordinary queries again use no activity guard. F-001 concerns the later acquisition of protection for retained queue actions.
- O20-003 (F-003 at `sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a`), verified. A checkpointed answer keeps its batch and its receipts while later entries remain editable. The abandonment test restores the batch. See agents/interject.rs:256-273,352-371,2073-2133.
- O20-004 (G-001 at `sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a`), unresolved. The current revision still requires a clean complete run and installation. See G-001.
- O19-001 (F-001 at `sha256:70acb7bccf1dd462fd8ae6eed12ee3996290b73dfafad32be4e85929ca2a77dd`), verified. Inspection and withdrawal preserve the original recipient through recent history and eviction. Neither operation starts a turn. The isolated mixed-owner and save failure probes passed. See agents/interject.rs:1222-1263.
- O19-002 (G-001 at `sha256:70acb7bccf1dd462fd8ae6eed12ee3996290b73dfafad32be4e85929ca2a77dd`), unresolved. The current revision still requires a clean complete run and installation. See G-001.
- O18-003 (G-001 at `sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef`), unresolved. The current revision still requires a clean complete run and installation. See G-001.
- O17-002 (G-001 at `sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd`), unresolved. The current revision still requires a clean complete run and installation. See G-001.
- O16-003 (G-001 at `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`), unresolved. The current revision still requires a clean complete run and installation. See G-001.
- O15-002 (G-001 at `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`), unresolved. The current revision still requires a clean complete run and installation. See G-001.
- O14-003 (G-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), unresolved. The current revision still requires a clean complete run and installation. See G-001.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- A low-priority isolated rustc test binary passed 80 tests on the exact CLI observer and queue sources. Clippy with warnings denied passed. The coordinator tracks complete native verification separately.
- An isolated command probe compared zero, nine, ten and twenty later session endings. It checked the original sender, mixed queues, failed saves and guard ownership with simulated endpoints.
- The operator deferred real Mac acceptance until after clean review. T07 on 25d29afa is historical.
- Local pnpm build and 402 script checks passed with 24 skipped. Single-worker Vitest passed 5,128 tests with one timeout. The same file passed all 22 tests on its unchanged 5-second limit when repeated separately.
- Local probes observed no request guard during retained queue activation and no interjection when a local turn won before its hook arrived.

No complete macOS verification was available when the independent reviewers identified the two new races. The Fork runs target the same revision. No upstream CI ran.

#### Coverage Gaps

G-001 (blocking) — Complete Rust execution, installation and binary checks are outstanding for this candidate.

[Next review](#round-22).

<a id="round-22"></a>

### Round 22 — incremental FAIL

Reviewed 7a28b3dcaa39a833e9b32dcc800d204566379a46 with fingerprint `sha256:429ea4d3bb21ab4fd2eff57f88133259c148c6709cb582865e949c38312f88ed`. [Implementation treatment](implementation.md#event-91). [Previous review](#round-21).

<a id="round-22-f-001"></a>

#### Verdict

**FAIL** — The activation and local input issues are fixed. A later numbered message can still inherit an unrelated receipt from an earlier answer.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 7a28b3dcaa39a833e9b32dcc800d204566379a46. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:429ea4d3bb21ab4fd2eff57f88133259c148c6709cb582865e949c38312f88ed`. Incremental since sha256:70be166684067ea7d4f626f0090c7c08c033292ddb186a112e8f8f067f0da886. Reviewer decision mode.
- Six files changed across all eight partitions. All eight partitions were reviewed. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer followed discovery, delivery, pending controls, receipts and the terminal handoff. A trust specialist checked sender, profile and durable recipient identity. A second independent pair reviewed the full change.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Traced delivery from an answer snapshot to a subsequent idle claim.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Compared mixed sources and the required order of same-owner inputs.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Verified sender, profile and receipt binding.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Checked the request guard and both orders of local work. F-001 occurs during asynchronous answer completion.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Followed durable removal and restoration of consumed answer IDs.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Verified history bounds, paged selection and one-shot submission.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Compared partial delivery handling across the answer and poll APIs.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Checked weak turn guards and lifetimes around asynchronous operations.

#### Findings

- **F-001 (P2)** src-tauri/src/agents/interject.rs:1397 — A completed Codex answer can leave ordinary receipt channels attached to later numbered text. A numbered message arrives after a Slack or mobile answer snapshot but before its consumption. The earlier reader gets no receipt and a later idle submission cannot merge the pending text because the queue still lists another channel. Two local regressions received no ordinary receipt after a later numbered append. Recovery of consumed IDs also retains unrelated ordinary channels. See agents/interject.rs:631-648,1110-1136,1324-1362,1382-1409,1464-1487, app/coordinator.rs:539,654,809-818, daemon/runtime/mod.rs:2143-2192,8393.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. F-001 affects ordered continuation and receipt ownership. The operator will exercise both terminals after review.

- P-001 — Explicit commands are separated from answers. Retained controls acquire protection before the first await. See feishu/router.rs:340-362 and daemon/runtime/inbound.rs:257-269,577-617.
- P-002 — The same number survives retirement and reactivation. Pages retain their selection identity. See agents/registry.rs:423-431,2857-2904 and daemon/runtime/select.rs:348-383.
- P-003 — A unique service, a loaded CLI and current profile ownership are required before submission. See integrations/agent_profiles.rs:490-537 and agents/codex_cli/idle.rs:44-158,248-277.
- P-004 — A durable identity prevents duplicates. F-001 leaves stale ordinary channels during checkpoint recovery. See daemon/runtime/inbound/feishu_cli.rs:247-274,350-381 and agents/interject.rs:692-739,1110-1152.
- P-005 — An accepted turn can reserve one interjection before the hook. An invalidated check cannot authorize a retired row. See agents/registry.rs:2671-2709,2758-2785 and daemon/runtime/inbound/feishu_cli.rs:469-479,559-569.
- P-006 — The ordered reply guards are correct. F-001 affects partial answer receipts. See daemon/runtime/inbound.rs:577-608,812-853 and agents/interject.rs:1397-1405.
- P-007 — The ordinary poll splits receipts. A Codex answer and restoration miss that distinction when numbered input arrives later. See app/coordinator.rs:539,654,809-818 and agents/interject.rs:631-648,1134,1464-1487.
- P-008 — Direct input targets the original thread. Both terminal forms require independent live evidence after repair. See agents/codex_cli/idle.rs:342-374 and plan.md:52.

- O21-001 (F-001 at `sha256:70be166684067ea7d4f626f0090c7c08c033292ddb186a112e8f8f067f0da886`), verified. The guard precedes listener ordering and automatic activation. Live handler tests and the isolated activation probe passed. See daemon/runtime/inbound.rs:577-605,4063-4096.
- O21-002 (F-002 at `sha256:70be166684067ea7d4f626f0090c7c08c033292ddb186a112e8f8f067f0da886`), verified. Only this check's identified running turn permits an early append. Competing work can still establish normal interjection. Socket and native tests passed. See agents/registry.rs:2752-2785 and daemon/runtime/inbound/feishu_cli.rs:1317-1467.
- O21-003 (G-001 at `sha256:70be166684067ea7d4f626f0090c7c08c033292ddb186a112e8f8f067f0da886`), unresolved. The native tests and installer passed. Complete local binary verification remains open for the required repair. See G-001.
- O20-002 (F-002 at `sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a`), verified. Ordinary queries leave the activity counter unchanged. Retained controls and numbered submissions hold the request until the reply. See daemon/runtime/mod.rs:7542-7595 and daemon/runtime/inbound.rs:516-526,577-605.
- O20-004 (G-001 at `sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a`), unresolved. The native tests and installer passed. Complete local binary verification remains open for the required repair. See G-001.
- O19-002 (G-001 at `sha256:70acb7bccf1dd462fd8ae6eed12ee3996290b73dfafad32be4e85929ca2a77dd`), unresolved. The native tests and installer passed. Complete local binary verification remains open for the required repair. See G-001.
- O18-003 (G-001 at `sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef`), unresolved. The native tests and installer passed. Complete local binary verification remains open for the required repair. See G-001.
- O17-002 (G-001 at `sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd`), unresolved. The native tests and installer passed. Complete local binary verification remains open for the required repair. See G-001.
- O16-003 (G-001 at `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`), unresolved. The native tests and installer passed. Complete local binary verification remains open for the required repair. See G-001.
- O15-002 (G-001 at `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`), unresolved. The native tests and installer passed. Complete local binary verification remains open for the required repair. See G-001.
- O14-003 (G-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), unresolved. The native tests and installer passed. Complete local binary verification remains open for the required repair. See G-001.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- The local single-threaded test binary passed 84 tests on the CLI and queue sources. Clippy with warnings denied passed. Other daemon dependencies were isolated.
- Six isolated socket tests passed including all three competing-input tests. A retained queue activation probe passed across four history sizes.
- The operator deferred real Mac acceptance until after clean review. T07 on 25d29afa is historical.
- Local pnpm build, 402 script tests with 24 skips and 5,129 frontend tests across 322 files passed on 7a28b3dc.
- Fork macOS 26 on SDK 26.5, run 51928117648 attempt 1. Job 160550700506 passed cargo test with 5,703 main and 15 library tests, 15 ignored, and strict Clippy. Job 160550700197 passed the Dev installation and three isolated smoke checks on the runner.
- Two additional regressions failed locally on the reviewed revision. Both reproduced a missing read receipt from an earlier answer when a later numbered message was present.

The native tests and Dev installer passed on the Fork. The newly reproduced queue defect requires a new revision. The local signed artifact checks and final terminal trial must use the repaired source. No upstream CI ran.

#### Coverage Gaps

G-001 (blocking) — The signed Dev binary and local smoke checks still need verification on the revised candidate.

[Next review](#round-23).

<a id="round-23"></a>

### Round 23 — incremental FAIL

Reviewed 13be19c6d665da4d8d71ce0a25ae9c527f591cae with fingerprint `sha256:f44300fd2279bc9acf4d62ae0bbfb4973a426755a0aec2db019801eeb66ffc41`. [Implementation treatment](implementation.md#event-94). [Previous review](#round-22).

<a id="round-23-f-001"></a>

#### Verdict

**FAIL** — The ordinary settlement issue is fixed. A mixed-channel regression still affects unnumbered Feishu reads.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 13be19c6d665da4d8d71ce0a25ae9c527f591cae. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:f44300fd2279bc9acf4d62ae0bbfb4973a426755a0aec2db019801eeb66ffc41`. Incremental since sha256:429ea4d3bb21ab4fd2eff57f88133259c148c6709cb582865e949c38312f88ed. Reviewer decision mode.
- One file changed across two partitions. All eight partitions were reviewed. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer followed discovery, delivery, pending controls, receipts and the terminal handoff. A trust specialist checked sender, profile and durable recipient identity. A second independent pair reviewed the full change.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Followed the queue from both explicit and picker entry points.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Checked existing receipt behavior for working clients.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Tested the numbered-only filter when ownership changes.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Compared a binding change and a later append with an in-flight answer.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Replayed saved input and partial completion through a restart.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Compared direct identity lookup with the legacy snapshot path.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Checked the common receipt builder serving both delivery paths.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Verified per-entry flags across the delivery and removal iterators.

#### Findings

- **F-001 (P3)** src-tauri/src/daemon/runtime/inbound.rs:1110 — The current sender can lose a read receipt for an unnumbered Feishu input in a mixed batch. After a rebind, a working CLI consumes numbered text from the old sender together with unnumbered Feishu text from the current sender. The receipt filter only sees the previous numbered owner and suppresses the ordinary read notification. A regression test and four additional probes returned no Feishu notification for the new sender. The duplicated paths use the same receipt construction. See agents/interject.rs:174-182,1184,1407,1480, daemon/runtime/inbound.rs:754,1008,1076-1115, daemon/runtime/select.rs:1748, daemon/runtime/mod.rs:6743-6754.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. F-001 affects existing unnumbered behavior under OUT-002 and the working receipt contract. Both terminal checks remain deferred until review is clean.

- P-001 — Explicit commands are separated from answers. Retained controls acquire protection before the first await. See feishu/router.rs:340-362 and daemon/runtime/inbound.rs:257-269,577-617.
- P-002 — The same number survives retirement and reactivation. Pages retain their selection identity. See agents/registry.rs:423-431,2857-2904 and daemon/runtime/select.rs:348-383.
- P-003 — A unique service, a loaded CLI and current profile ownership are required before submission. See integrations/agent_profiles.rs:490-537 and agents/codex_cli/idle.rs:44-158,248-277.
- P-004 — The atomic message claim precedes lookup. Interrupted delivery and a known idle attempt have separate recovery policies. See daemon/runtime/inbound/feishu_cli.rs:247-273,350-381 and agents/interject.rs:697-745,1115-1157.
- P-005 — An accepted turn can reserve one interjection before the hook. An invalidated check cannot authorize a retired row. See agents/registry.rs:2671-2709,2758-2785 and daemon/runtime/inbound/feishu_cli.rs:469-479,559-569.
- P-006 — Pending counts and numbered identity are preserved. F-001 affects a mixed read after the binding changes. See daemon/runtime/inbound.rs:1008,1076-1115 and agents/interject.rs:174-182,1184.
- P-007 — Ordinary receipts settle after a partial answer. The legacy picker path can still lose its read when the batch also includes a numbered input. See daemon/runtime/select.rs:1748 and agents/interject.rs:339-355,645-653,1402-1408.
- P-008 — Direct input targets the original thread. Both terminal forms require independent live evidence after repair. See agents/codex_cli/idle.rs:342-374 and plan.md:52.

- O22-001 (F-001 at `sha256:429ea4d3bb21ab4fd2eff57f88133259c148c6709cb582865e949c38312f88ed`), verified. Partial answer consumption now settles ordinary receipts. Recovery retains only channels that still have a source. The ordinary, mixed and restored fixtures passed. See agents/interject.rs:339-355,645-653,1402-1408,2136-2200.
- O22-002 (G-001 at `sha256:429ea4d3bb21ab4fd2eff57f88133259c148c6709cb582865e949c38312f88ed`), unresolved. The repaired candidate needs complete native and binary verification. See G-001.
- O21-003 (G-001 at `sha256:70be166684067ea7d4f626f0090c7c08c033292ddb186a112e8f8f067f0da886`), unresolved. The repaired candidate needs complete native and binary verification. See G-001.
- O20-004 (G-001 at `sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a`), unresolved. The repaired candidate needs complete native and binary verification. See G-001.
- O19-002 (G-001 at `sha256:70acb7bccf1dd462fd8ae6eed12ee3996290b73dfafad32be4e85929ca2a77dd`), unresolved. The repaired candidate needs complete native and binary verification. See G-001.
- O18-003 (G-001 at `sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef`), unresolved. The repaired candidate needs complete native and binary verification. See G-001.
- O17-002 (G-001 at `sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd`), unresolved. The repaired candidate needs complete native and binary verification. See G-001.
- O16-003 (G-001 at `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`), unresolved. The repaired candidate needs complete native and binary verification. See G-001.
- O15-002 (G-001 at `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`), unresolved. The repaired candidate needs complete native and binary verification. See G-001.
- O14-003 (G-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), unresolved. The repaired candidate needs complete native and binary verification. See G-001.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- An isolated Rust test binary on this revision passed all 86 tests, including two new cases that failed before the repair. Isolated strict Clippy passed.
- The latest change only affects the interjection queue and its tests. Native installation and end-to-end tests are tracked separately.
- The operator deferred the final two-terminal exercise until after clean review. The T07 record from 25d29afa is historical.
- Local pnpm build, 402 script tests with 24 skips and 5,129 frontend tests across 322 files passed.
- A working-client receipt harness reproduced the mixed batch failure in five of nine cases on the reviewed version. The isolated repair passed all nine.

Full native verification is still open. No jobs were assigned in either Fork run at the point of diagnosis. No upstream workflow was triggered.

#### Coverage Gaps

G-001 (blocking) — The repaired source requires full macOS tests, installation, signature and smoke checks.

[Next review](#round-24).

<a id="round-24"></a>

### Round 24 — incremental PASS

Reviewed 6baebf71448282246c8e7f638e40b9cf6d8efcfe with fingerprint `sha256:7c426eb8ffa58fdffcdac3a42a0b4d79e6282ea444ee9b4f6a0bc972ea6f5c60`. [Implementation treatment](implementation.md#event-97). [Previous review](#round-23).

#### Verdict

**PASS** — The mixed Feishu receipt is preserved. The numbered-only path still enforces recipient identity. All follow-up items were verified.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 6baebf71448282246c8e7f638e40b9cf6d8efcfe. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:7c426eb8ffa58fdffcdac3a42a0b4d79e6282ea444ee9b4f6a0bc972ea6f5c60`. Incremental since sha256:f44300fd2279bc9acf4d62ae0bbfb4973a426755a0aec2db019801eeb66ffc41. Reviewer decision mode.
- Three files changed across all eight partitions. All eight partitions were reviewed. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer followed discovery, submission, delivery and terminal continuity. An authorization specialist traced the sender and profile boundaries. A separate pair examined the full branch.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Traced each entry point through the single submission and read-only confirmation.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Checked legacy reads, numbered delivery, pending answers and active-client compatibility.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Verified the sender, enabled service, current profile and message identity through dispatch and reply.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Checked shutdown guards, competing local work, notification order and overlapping answers.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Checked consumed IDs, interrupted handoffs, signal loss and uncertain inputs.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Reviewed shared inventory reads, bounded confirmation, pagination and lazy snapshots.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Compared receipt construction for hook delivery and answered requests.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Checked lifetimes for guards, weak turn ownership, requeue and asynchronous receipt work.

#### Findings

None.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The two entry points share receipt construction while preserving their separate eligibility rules. The real terminal exercise is a separate acceptance step after review.

- P-001 — Only authorized explicit private text reaches the numbered submission path. Pending answers and approvals remain separate. See feishu/router.rs:340-364, daemon/runtime/inbound.rs:242-270,568-630 and daemon/runtime/inbound/feishu_cli.rs:276-284,436-468.
- P-002 — Retirement preserves the number. Active records take precedence and current page callbacks still check the target. See agents/registry.rs:423,2869-2904,3135-3147 and daemon/runtime/select.rs:346-380,845-920.
- P-003 — The prepared Dev binding stays isolated from enabled System profiles. An eligible loaded CLI must have exactly one owner. See integrations/agent_profiles.rs:490-537, daemon/runtime/inbound/feishu_cli.rs:11-59 and agents/codex_cli/idle.rs:71-159,314-347.
- P-004 — An atomic event claim precedes number lookup. Uncertain idle submissions cannot be replayed through ordinary recovery. See daemon/runtime/inbound/feishu_cli.rs:247-274,350-381, agents/interject.rs:703-750,1121-1164 and daemon/recovery.rs:945-990.
- P-005 — Only one write can start a turn. Turn and input identity distinguish an attributed start, an interjection and uncertainty. See agents/codex_cli/idle.rs:248-278,314-442 and agents/registry.rs:2752-2785.
- P-006 — Pending receipts precede reads. Mixed reads honor legacy input and the numbered-only path retains its recipient check. See daemon/runtime/inbound/feishu_cli.rs:397-434,523-553,1247-1355, daemon/runtime/inbound.rs:1106-1118 and agents/interject.rs:174-190,345-361.
- P-007 — Working delivery and pending answers respect one another. A failed write requeues its original batch and a committed answer removes its saved IDs. See feishu/router.rs:340-364, daemon/runtime/mod.rs:2149-2205, daemon/runtime/subs.rs:565-615 and daemon/recovery.rs:934-986.
- P-008 — The original loaded conversation remains the target. The two terminal displays and subsequent local input need independent live verification. See agents/codex_cli/idle.rs:333-375 and plan.md:52.

- O23-001 (F-001 at `sha256:f44300fd2279bc9acf4d62ae0bbfb4973a426755a0aec2db019801eeb66ffc41`), verified. The ordinary marker survives delivery and restoration. Numbered-only and Slack controls do not notify the wrong Feishu recipient. Nine isolated cases and the native regression passed. See agents/interject.rs:175-190,620-632 and daemon/runtime/inbound/feishu_cli.rs:1247-1355.
- O23-002 (G-001 at `sha256:f44300fd2279bc9acf4d62ae0bbfb4973a426755a0aec2db019801eeb66ffc41`), verified. The same 6baebf71 tree passed native tests and Clippy in job 160573771255, frontend checks in 160568404712 and installation in 160573813030. The local signature, fingerprints and isolated smoke checks matched. See implementation.md event 96.
- O22-002 (G-001 at `sha256:429ea4d3bb21ab4fd2eff57f88133259c148c6709cb582865e949c38312f88ed`), verified. The same 6baebf71 tree passed native tests and Clippy in job 160573771255, frontend checks in 160568404712 and installation in 160573813030. The local signature, fingerprints and isolated smoke checks matched. See implementation.md event 96.
- O21-003 (G-001 at `sha256:70be166684067ea7d4f626f0090c7c08c033292ddb186a112e8f8f067f0da886`), verified. The same 6baebf71 tree passed native tests and Clippy in job 160573771255, frontend checks in 160568404712 and installation in 160573813030. The local signature, fingerprints and isolated smoke checks matched. See implementation.md event 96.
- O20-004 (G-001 at `sha256:cf843f0312726f6f89d4397a03fb944ce49f956b5d0d6c8704d49e06315a810a`), verified. The same 6baebf71 tree passed native tests and Clippy in job 160573771255, frontend checks in 160568404712 and installation in 160573813030. The local signature, fingerprints and isolated smoke checks matched. See implementation.md event 96.
- O19-002 (G-001 at `sha256:70acb7bccf1dd462fd8ae6eed12ee3996290b73dfafad32be4e85929ca2a77dd`), verified. The same 6baebf71 tree passed native tests and Clippy in job 160573771255, frontend checks in 160568404712 and installation in 160573813030. The local signature, fingerprints and isolated smoke checks matched. See implementation.md event 96.
- O18-003 (G-001 at `sha256:0d1d8f894573ce25cf3779c6bf311b6e35c16068d0218fa5228df6d39d1debef`), verified. The same 6baebf71 tree passed native tests and Clippy in job 160573771255, frontend checks in 160568404712 and installation in 160573813030. The local signature, fingerprints and isolated smoke checks matched. See implementation.md event 96.
- O17-002 (G-001 at `sha256:710cd1220ae3c8ffb828ff3476e91508b3a2481596188a85dd5187b486e91efd`), verified. The same 6baebf71 tree passed native tests and Clippy in job 160573771255, frontend checks in 160568404712 and installation in 160573813030. The local signature, fingerprints and isolated smoke checks matched. See implementation.md event 96.
- O16-003 (G-001 at `sha256:888b2f3d35735d31db1228b2e0da1bb204d13283e597b79be36db0afa16c8a1e`), verified. The same 6baebf71 tree passed native tests and Clippy in job 160573771255, frontend checks in 160568404712 and installation in 160573813030. The local signature, fingerprints and isolated smoke checks matched. See implementation.md event 96.
- O15-002 (G-001 at `sha256:3e01067591c939cd844702adf4e7f0532cedabfc3ddec459ada44a96781ee5ae`), verified. The same 6baebf71 tree passed native tests and Clippy in job 160573771255, frontend checks in 160568404712 and installation in 160573813030. The local signature, fingerprints and isolated smoke checks matched. See implementation.md event 96.
- O14-003 (G-001 at `sha256:67bec32f21095c092fb8c803be823df101f044b3c19fe65740c1e30af2ad0801`), verified. The same 6baebf71 tree passed native tests and Clippy in job 160573771255, frontend checks in 160568404712 and installation in 160573813030. The local signature, fingerprints and isolated smoke checks matched. See implementation.md event 96.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- The isolated queue and CLI suite passed 86 tests with strict Clippy. The nine mixed-receipt checks passed on the same sources after five failures on the prior revision.
- Local pnpm build, 5,129 tests across 322 files, 402 script tests (24 skipped), strict signature verification and three isolated smoke checks passed.
- Fork job 160568404712 (run 51933732608, attempt 1, macOS 26 SDK 26.5) passed pnpm build and pnpm test with 5,129 frontend and 401 script passes, 25 skipped.
- Fork job 160573771255 (run 51933732608, attempt 2, macOS 26 SDK 26.5) passed cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast with 5,706 main and 15 library passes and 15 ignored. All 228 checked names passed. cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings passed.
- Fork job 160573813030 (run 51933765804, attempt 2, macOS 15 SDK 26.2) passed scripts/install.sh and the help, routing and relay checks. The local Dev program matched the signed artifact and the exact source, tree and revision.
- The operator reserved the real Mac exercise until after review. Earlier T07 records are historical.

The three successful jobs cover the same reviewed tree on the temporary Fork. Some duplicate jobs expired before assignment. This is a combined verification result. No upstream CI ran. See [verification details](implementation.md#event-96).

#### Coverage Gaps

None.

[Next review](#round-25).

<a id="round-25"></a>

### Round 25 — complete PASS

Reviewed 6baebf71448282246c8e7f638e40b9cf6d8efcfe with fingerprint `sha256:7c426eb8ffa58fdffcdac3a42a0b4d79e6282ea444ee9b4f6a0bc972ea6f5c60`. [Implementation treatment](implementation.md#event-98). [Previous review](#round-24).

#### Verdict

**PASS** — Fresh full review found no reproducible change-induced defect or outstanding maintenance in the 23 changed files and their dependencies.

#### Scope

- Default selector on `2026-1220-2232mg-feishu-idle-codex-cli` at 6baebf71448282246c8e7f638e40b9cf6d8efcfe. The pinned upstream/main and merge base are 8f000417d0134c383e50cd699ebf524480480525. Reviewed all 23 committed Rust files. No staged, unstaged or untracked entries.
- Complete feature context from the feature directory. The review scope excludes only implementation.md and review-code.md. Fingerprint `sha256:7c426eb8ffa58fdffcdac3a42a0b4d79e6282ea444ee9b4f6a0bc972ea6f5c60`. Complete review. Reviewer decision mode.
- The review started at all public entry points and followed their effects beyond the changed files. All eight contracts and all eight partitions were checked afresh with no carried results. The primary reviewer owned P-002 and P-005 through P-008. A separate authorization/trust specialist owned P-001, P-003 and P-004. Both used new isolated contexts for scope, system contracts, behavior, risk and verification. The coordinator verified execution evidence and inventory identity.
- The primary reviewer examined the complete behavior from selection through the terminal handoff. A separate reviewer checked authorization, instance ownership and single dispatch. Both started with the complete feature and its verification evidence.
- Applicable sections of LOG, BUS, SEC, CON, ROB, PER, MAI and the Rust overlay were examined. Other language overlays have no changed runtime. Paths below are relative to src-tauri/src unless otherwise indicated.

- LOG — command flow and exact turn attribution (P-001, P-005), complete. Compared eligible and rejected paths across all states and confirmations.
- BUS — message identity, status and receipts (P-002, P-006, P-007), complete. Checked original numbering, history, pending behavior and terminal continuity.
- SEC — authorized sender, local profiles and persistence (P-001, P-003, P-004), complete. Reviewed authorization before routing and after waits, instance confinement and the durable claim.
- CON — claim races, registry transitions and in-flight work (P-002, P-004, P-005), complete. Traced ordering and receipt guards through callbacks, competing input and shutdown.
- ROB — malformed data and transport errors (P-003, P-005, P-006), complete. Reviewed partial reads, mixed sources, unknown results and interrupted delivery.
- PER — loaded pagination and bounded history checks (P-002, P-005), complete. Confirmed paged discovery, shared inventory and bounded attribution reads.
- MAI — separation of new control, observer and shared delivery (P-001, P-005, P-007), complete. Reviewed queue, status, recovery and client boundaries with their test coverage.
- LANG-RUST — ownership, fallible IO and Tokio lifetimes (P-003, P-005, P-006), complete. Checked mutex scopes, cancellation cleanup, asynchronous ownership and platform guards.

#### Findings

None.

##### Maintenance Suggestions

None.

#### Requirements Coverage

Complete. All five functional and two nonfunctional requirements, seven tasks and 24 enumerated scenarios were assessed. The code meets the reviewed contracts. Final acceptance also requires direct observation in both original terminals after the agreed idle interval.

- P-001 — Private numbered messages retain authorization and cannot answer a question or an approval. See feishu/router.rs:340-361, daemon/runtime/inbound.rs:257-269,346-360,577-617 and daemon/request.rs:1297-1314.
- P-002 — One current record wins over remembered candidates. Status checks retain identifiers and page callbacks. See agents/registry.rs:423-431,1721-1744,2869-2904, daemon/runtime/inbound/feishu_cli.rs:115-245 and daemon/runtime/select.rs:1313-1344.
- P-003 — Only prepared profiles can identify the unique eligible loaded CLI. Desktop and unrelated instances cannot supply a fallback. See integrations/agent_profiles.rs:490-536, daemon/runtime/inbound/feishu_cli.rs:11-47,455-467 and agents/codex_cli/idle.rs:44-159.
- P-004 — Listener order and the durable claim protect a single dispatch. An uncertain write does not trigger an automatic retry. See daemon/runtime/inbound.rs:586-616, daemon/runtime/inbound/feishu_cli.rs:247-274,350-382,485-558 and agents/interject.rs:994-1164.
- P-005 — History must establish readiness. The leading client input of a confirmed turn distinguishes a new turn from an interjection. See agents/codex_cli/idle.rs:248-279,314-442.
- P-006 — Submission precedes confirmation. Read receipts follow pending counts and current recipient checks. A repeated notice uses the same UUID. See daemon/runtime/inbound/feishu_cli.rs:537-555,628-647, feishu/client.rs:237-310 and daemon/runtime/inbound.rs:754-859,1043-1141.
- P-007 — Expired polls cannot accept a later turn. Cancellation, partial answers and recovery preserve the corresponding batch. See agents/registry.rs:2662-2822, agents/interject.rs:703-846,1335-1502, app/coordinator.rs:775-822 and daemon/recovery.rs:923-989.
- P-008 — The write uses the already loaded thread. Only the final Mac exercise can verify both displays, recall and subsequent local use. See agents/codex_cli/idle.rs:333-375 and agents/codex_cli/idle_tests.rs:735-783.

#### Verification Summary

- `git --no-optional-locks diff --check upstream/main...HEAD` passed locally without modifying the target.
- `rustfmt --edition 2021 --config skip_children=true --check` on all 23 changed files passed locally without modifying the target.
- `node scripts/lint-public-hygiene.mjs` passed locally without modifying the target.
- `node scripts/lint-comments.mjs --range upstream/main..HEAD` passed locally without modifying the target.
- The isolated queue and CLI suite passed 86 tests with strict Clippy. The nine mixed-receipt checks passed on the same sources after five failures on the prior revision.
- Local pnpm build, 5,129 tests across 322 files, 402 script tests (24 skipped), strict signature verification and three isolated smoke checks passed.
- Fork job 160568404712 (run 51933732608, attempt 1, macOS 26 SDK 26.5) passed pnpm build and pnpm test with 5,129 frontend and 401 script passes, 25 skipped.
- Fork job 160573771255 (run 51933732608, attempt 2, macOS 26 SDK 26.5) passed cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast with 5,706 main and 15 library passes and 15 ignored. All 228 checked names passed. cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings passed.
- Fork job 160573813030 (run 51933765804, attempt 2, macOS 15 SDK 26.2) passed scripts/install.sh and the help, routing and relay checks. The local Dev program matched the signed artifact and the exact source, tree and revision.
- The operator reserved the real Mac exercise until after review. Earlier T07 records are historical.

The three successful jobs cover the same reviewed tree on the temporary Fork. Some duplicate jobs expired before assignment. This is a combined verification result. No upstream CI ran. See [verification details](implementation.md#event-96).

#### Coverage Gaps

None.
