# Implementation tasks

Checked items record the earlier candidate `6baebf71`. See [integration checks](implementation.md#integration-checks) for the current verification scope.

Rust paths below are relative to `src-tauri/src`. See [plan](plan.md) and [acceptance criteria](spec.md).

## P1 — Foundations

- [x] T01 [P] Preserve retired CLI numbers in `agents/registry.rs` without changing normal cleanup.
  - Covers: REQ-002. Plan: P1. Dependencies: none.
  - **Test Scenarios**
    - S1.1 PID-less idle record passes the one-hour cutoff and survives ended-list turnover with the same number.
    - S1.2 A revived registration keeps that number, without a duplicate active projection.
    - S1.3 Other agents and Desktop records retain normal expiry.

- [x] T02 [P] Implement and exercise the narrow client in `agents/codex_cli.rs` and its module.
  - Covers: REQ-002, REQ-003, REQ-004, REQ-005. Plan: P1. Dependencies: none.
  - **Test Scenarios**
    - S2.1 Read loaded pages and matching idle CLI metadata without writing or restoring, including when a terminal closes or a turn ends during the check. Reject delayed signals from the same closed turn.
    - S2.2 Send a multiline body once to the same thread and prove the initiating input identity, including when early reads reveal an older turn or empty items. Check the ten approved offsets, skip missed slots and stop on evidence or disconnect.
    - S2.3 A concurrent user input wins. Identify the matching later item as an interjection.
    - S2.4 Unloaded, mismatched, Desktop, child, waiting or unreachable targets cause no write.
    - S2.5 An acknowledgment without identity, unrelated activity or a lost response yields uncertainty and no retry. Reject malformed status and blank identifiers before making claims or taking another read.
    - S2.6 The observer still refuses mutation.

## P2 — Routing and status

- [x] T03 Expose verified CLI candidates to Feishu status and direct lookup in `daemon/runtime/inbound.rs` and its module.
  - Covers: REQ-001, REQ-002. Plan: P2. Dependencies: T01, T02.
  - **Test Scenarios**
    - S3.1 The card and text list retain the number across concurrent expiry. Check numbered pages, View actions on each successful card and failed-page fallback. Retain callbacks with 19 pending inputs and 21 rows even across overlapping status queries on listener replacement, and across 401 rows. Direct submission can resolve it without a list query. Slow detail reads must leave the callback route able to acknowledge other cards.
    - S3.2 An unknown number or thread unloaded after listing causes no write and a reason for non-delivery.
    - S3.3 System and Dev bindings stay isolated. Include enabled extra roots, ambiguous ownership, unreadable profile configuration or enabled roots and legacy unbound Dev.

- [x] T04 Connect authorized delivery, receipts and once-only dispatch in `daemon/runtime/inbound.rs` and its module.
  - Covers: REQ-001, REQ-003, REQ-004, REQ-005, NFR-001. Plan: P2. Dependencies: T02, T03.
  - **Test Scenarios**
    - S4.1 An authorized direct numbered command and existing aliases work without prior interaction.
    - S4.2 Wrong senders, groups, attachments, implicit selection, other clients and channels acquire no wake path.
    - S4.3 A replay during dispatch, after reassignment from unknown or non-CLI, or after transition to working causes no duplicate. Two distinct IDs with identical text both proceed.
    - S4.4 Missing identity or failed reservation fails closed.
    - S4.5 Working delivery retains immediate and queued-then-read receipt text and order. Check that a later command on the same listener cannot overtake an earlier one during validation. Verify stale working labels against actual idle state in the list and on send. Check unloading after idle and ordinary working delivery without an observable service. After incomplete history following idle metadata, verify that a later command cannot queue against the old registration until fresh work arrives. Verify pending counts precede read notifications during rapid consumption, including failed or cancelled sends. Check that identified tool polls answer before optional metadata queries without draining a later turn. Keep the earlier hook connected across a turn change and verify ordered, single consumption of two later messages by the current turn. Queue input after the last tool, end the turn and verify one combined delivery in order on the next numbered command. Compare prior consumption and unrelated queues. Cover both failed frames, pending answer races, listener replacement, receipt binding, expiry and explicit end. Check restarts before and after cleanup for both hook frames and answers, checkpoint failures, a second interruption and concurrent appends. Only uncertain numbered working input receives one warning at the next regular delivery. Preserve later text and decline a different sender. Cover recovery when the queue is unreadable, a different agent shares the same session ID or the daemon restarts after disproving a working record. Preserve ordinary working clients.
    - S4.6 Pending approval or question remains pending. The command cannot start a turn.
    - S4.7 After a valid acknowledgment the idle path sends one provisional notice before the final receipt. The final receipt reflects a verified start, actual interjection, known failure or uncertainty. Only the idle receipt may retry a temporary Feishu send failure once under the same UUID. Confirm no repeated input, no retry on permanent failure, sanitized diagnostics and unchanged working delivery. Exercise automatic idle exit during active status queries and numbered messages, including failure, cancellation and detached replies. When automatic exit wins first, verify that a late command cannot reserve, queue or start work during finalization.

- [x] T05 [P] Prevent loose answer delivery of the explicit command in `feishu/router.rs` or `channels/feishu.rs`.
  - Covers: REQ-001, REQ-005. Plan: P2. Dependencies: none.
  - **Test Scenarios**
    - S5.1 Card and fallback questions do not receive an explicit numbered command as the answer.
    - S5.2 Ordinary answers still reach the active route.

## P3 — Verification

- [x] T06 Run isolated checks and `scripts/install.sh` in a Dev target. Inspect the diff, hygiene, test results, source and binary fingerprints, signature and target before use.
  - Covers: REQ-005, NFR-001, NFR-002. Plan: P3. Dependencies: T01, T02, T03, T04, T05.
  - Checkpoint: verify test and install logs against the exact source and the isolated Dev target.

- [x] T07 Verify the live Mac workflow in `spec.md` and record sanitized observations in the feature directory.
  - Covers: REQ-001, REQ-002, REQ-003, REQ-004, NFR-002. Plan: P3. Dependencies: T06.
  - **Test Scenarios**
    - S7.1 In a regular terminal use a fresh conversation, verify status, exactly one input and new turn, code-word recall, accurate receipt, automatic progress and subsequent local input.
    - S7.2 In tmux repeat the same checks with an already resumed conversation.
    - S7.3 In at least one of these sessions, verify that the ordinary registration without a dedicated process ID has expired before status and submission. Record whether it expired naturally or after aging the isolated test registration.

## Coverage

| Requirement | Coverage |
| --- | --- |
| REQ-001 | T03 (P2), T04 (P2), T05 (P2), T07 (P3) |
| REQ-002 | T01 (P1), T02 (P1), T03 (P2), T07 (P3) |
| REQ-003 | T02 (P1), T04 (P2), T07 (P3) |
| REQ-004 | T02 (P1), T04 (P2), T07 (P3) |
| REQ-005 | T02 (P1), T04 (P2), T05 (P2), T06 (P3) |
| NFR-001 | T04 (P2), T06 (P3) |
| NFR-002 | T06 (P3), T07 (P3) |

| Task | Plan | Scenarios or check |
| --- | --- | --- |
| T01 | P1 | S1.1, S1.2, S1.3 |
| T02 | P1 | S2.1, S2.2, S2.3, S2.4, S2.5, S2.6 |
| T03 | P2 | S3.1, S3.2, S3.3 |
| T04 | P2 | S4.1, S4.2, S4.3, S4.4, S4.5, S4.6, S4.7 |
| T05 | P2 | S5.1, S5.2 |
| T06 | P3 | Build and test evidence |
| T07 | P3 | S7.1, S7.2, S7.3 |

No unmapped tasks. An aged timestamp covers expiry only. Verify Feishu delivery, recall and subsequent input in the original terminals.
