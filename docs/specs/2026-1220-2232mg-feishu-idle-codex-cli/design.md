# Design for numbered Feishu input to an idle CLI

## Context

This design realizes [the specification](spec.md) under the [confirmed requirements](requirements.md). The daemon owns the Feishu connection and existing session numbers. The local Codex App Server owns live threads and their turns. A working interjection already has a delivery contract.

## Architecture & Components

### A. Authorized inbound command

Covers: REQ-001, REQ-004, REQ-005, NFR-001

In the macOS Feishu text listener, keep the existing sender and direct-chat checks and command parser. Preserve the original message ID through dispatch. Reserve the explicit numbered command with content for the command observer so a loose question route cannot consume it. Await validation and dispatch before taking the next event from the same listener. Only detach idle confirmation and receipt work after submission so a later command cannot overtake an earlier one during validation. Reuse existing delivery for working sessions and all unmodified targets. Check registration, client type and pending responses again before starting. Do not widen generic messaging capabilities. Scope activity tracking to the status or numbered message operation through any detached receipt. Release it on completion, cancellation or failure, leaving passive listening and explicit shutdown unchanged. Serialize the last idle check and exit decision with request admission under a single lock. Keep I/O outside that lock. Once automatic exit wins, reject new status and numbered message requests before activation, reservation or delivery. A status card still receives its empty callback acknowledgment. Keep unrelated channels independent.

### B. Feishu status projection

Covers: REQ-002, REQ-001

Keep lightweight daemon-local registration information for retired CLI candidates, including thread ID and original number. Ordinary registry eviction and ended-history limits remain intact. On Feishu status requests, intersect retired candidates with loaded CLI threads from the correct profile and project verified idle matches into the existing list and detail view. Resolve a direct number without requiring a prior status query. Capture ordinary records and retired candidates under the same registry lock before querying the server. Active records take precedence over retired duplicates. Preserve the number on reactivation and never discover a thread by scanning unregistered windows.

A registered CLI can outlive its completion hook. In both Feishu commands a stale working label may yield to verified idle state with a finished previous turn. Preserve interjections for ordinary working registrations without proof of completion. Keep enough instance-local evidence to prevent a restart from reviving a disproved working record. Preserve the original activity time and scope the refusal to the affected CLI. An unrelated agent with the same session ID cannot displace a retained CLI or consume its numbered text. A new work signal invalidates that observation even if both events have the same timestamp. Explicit unload, or loss of the service or thread after confirmed idle with no newer work, precludes queue fallback. Record a matching idle response before reading turn history. During that read or on missing evidence, withhold both an idle promotion and stale queue admission. A later valid idle check may allow a new submission. The old working record remains ineligible for queueing until fresh work arrives. Closing the terminal and ending a turn do not signal new work. Retain a bounded set of recently closed turn identities in memory through history eviction. Reject late activity from a known closed turn. An identified tool poll must still belong to the current working turn when taking its batch. Write the first decision before optional PID or workspace lookup to protect the existing 300 ms response window. A suspended hook holds only a weak reference to the current turn. Ended or superseded turns cannot receive a later message. A separate short-lived reference protects delayed updates to the tool display. Do not promote pending requests. Split the ordered Feishu status options into pages of 20 with separate titles and button identities. The View action resolves the selected session using the sending card and the row on that card. Acknowledge the action before checking availability and keep the callback route free for other cards. If sending a page fails, present only its rows as text. Reserve callbacks for every successful page from this response. Preserve outstanding compose cards and allow this set to exceed the normal per-channel soft limit. Older queries remain subject to eviction and the existing expiry.

### C. Local Codex client

Covers: REQ-002, REQ-003, REQ-004, REQ-005

Use the existing Unix WebSocket transport and a distinct narrow control interface. Keep the observer read-only. Resolve the exact loaded ID across the System default and explicitly enabled extra roots. Verify unique ownership and check the permitted profile set again before submission. Propagate failures to enumerate enabled roots or inspect them. Distinguish missing configuration from a failure to read it. Honor prepared Dev profiles, deny unbound Dev sessions including legacy instances and never fall through to the system home there. Read paginated `thread/loaded/list` and exact `thread/read` metadata without turns. Require CLI provenance, a matching ID and eligible status. The shared TUI can report source `vscode` with originator `codex-tui`. Reject nested subagent sources and Desktop records. A closed terminal requires no separate check.

For an idle target, bind a unique client input ID to a single `turn/start` with the original thread ID and one text input. Preserve inherited settings. After a valid in-progress acknowledgment, send a provisional receipt while verifying the returned turn and initiating input ID against the full latest turn on that thread. Use bounded read-only requests to `thread/turns/list`. Await completion of the provisional notification before sending the outcome. Do not subscribe to file changes or access the local history files. Return started, interjected, known unsent, or unconfirmed. No historical loading, explicit resume, queue submission or replay. Present localized receipts. Use the existing terminal subscription for visual updates.

### E. Verification boundary

Covers: REQ-001, REQ-002, REQ-003, REQ-004, REQ-005, NFR-001, NFR-002

Use synthetic registry, private state and local fake server fixtures. Exercise status, duplicate events, questions, working delivery and failure paths without real credentials. For final acceptance use a separate Dev instance and a dedicated Feishu bot. Record how the test reached expiry and verify continuity for both terminal forms and launch modes. If setting the last activity directly, change only the isolated test registration and run the normal sweep. Keep private evidence local.

## Key Design Decisions

### D1. Claim once before delivery

Covers: REQ-001, REQ-005, NFR-001

A redelivery can arrive after a state change. Claim the authorized Feishu message identity atomically in instance-local private state before interpreting the number, including unknown and non-CLI targets. Preserve existing Desktop delivery even when only the queue identifies the target. A digest key separates the bot and message from other control operations. Keep no message body in the receipt marker. A missing identity or failed reservation must not start an untracked attempt. This trades a small persistent record per message for replay protection and preserves deliberate repeated text. Working delivery keeps its existing immediate or queued receipts. Capture pending count notifications when the hook or an answer drains a queue. The read notice waits for those sends to finish, including failure or cancellation, without holding up the consumer or another channel. A pending response may receive an ordinary interjection only through existing working delivery.

Serialize numbered Feishu dispatch across listener replacement. Use one operation ID for admission, the shared delivery journal and native input or queue attribution. Check the original listener binding before submission and before each reply. The unified AgentMessenger plan allows one direct start on the unique verified idle CLI connection. General Codex delivery retains native queue admission. A local start that cancels a queued wake can convert that same unwritten operation into a working interjection after another eligibility check.

A working CLI with a verified active turn may accept a guarded steer. Older unread entries, an in-flight handoff or a pending human request restrict delivery to the shared hook queue. An independent working terminal keeps the upstream no-wake route. The hook returns a single response. Opening the standalone composer never delays a hook. A pending answer claims only its eligible entry IDs. Feishu previews and withdrawal restrict numbered entries to the sending app and user, including after a retained registration becomes active again. Keep unread numbered text through ordinary history eviction for a retained CLI registration. Refuse a new command when the queue cannot be read or reconciled.

Persist the identity of each numbered working entry at handoff before writing a hook frame or returning an answer. Preserve it across concurrent queue snapshots. A restart with no final record permits one warning on that entry at the next delivery. Consume this allowance durably before the recovery handoff. Keep the original ID, sender and receipt association. A definite failure restores the original state. Never infer success or failure from identical text or thread inactivity.

Reserve earlier input without deleting it from disk during discovery, authorization and operation reservation. Checkpoint removal immediately before the idle write. Restore on a conclusive refusal and report any failure to save the restored queue. On a later confirmed idle command, combine unread numbered text for the same sender, app and session in queue order with the new body. Use the interjection separator. Mixed sources, attachments, a pending writer or a failed removal checkpoint prevent submission. Recheck the binding, permissions and history observation after the checkpoint. Restore the original entries on definitive rejection. An uncertain result prevents replay. Confirmed delivery also earns the previous read notice. Check its recipient at send time and use the retained registration if the recent row has expired.

### D2. Resolve availability on demand

Covers: REQ-002, REQ-005

Idle PID-less registrations can expire before the user returns. The Feishu projection retains identity independently of the ordinary ended list. This costs local metadata for the daemon lifetime and avoids remote polling, new keepalive modes, fabricated activity and changes to other clients. Serialize Feishu status responses across listener replacement so a late page of an older query cannot evict the latest reply. List results are advisory. Revalidate on send.

### D3. Correlate before reporting a start

Covers: REQ-003, REQ-004

Codex may steer an intervening turn. Only credit a new turn when the first initiating user item of a fresh matching turn has this client ID. A matching subsequent input is an interjection. An acknowledgment, missing items, unrelated progress, malformed response or disconnect after dispatch gives no proof of a start. Report uncertainty and recommend checking before resending. A known rejection or pre-write failure explains non-delivery. No speculative retry or forcing a second turn.

The operator authorized at most ten read-only checks at 0, 0.25, 0.75, 1.5, 2.5, 3.5, 4.5, 8, 13 and 20 seconds from acknowledgment. Use a monotonic clock. Skip missed slots, never overlap reads and stop on proof, disconnection or an invalid response. A single local request retains its four-second timeout. This explicit exception to the project rule on delayed verification is confined to checking evidence for the one previously submitted input. A valid acknowledgment permits only the provisional notice. Reject blank identifiers and malformed history states before classification, including when items are temporarily absent. The latest turn may briefly show an older ID, empty items or an unrelated message. No input is ever resubmitted. This replaces the file notification design following the second live trial in [live observations](live-results.md).

The provisional receipt and the outcome have independent notification IDs. On a transient notification failure the existing Feishu delivery mechanism may retry the same receipt once with its original UUID. The receipt sender never receives a user command or a submission callback. Ordinary working receipts retain their existing transport. Diagnostics include the outcome class, transport result class and elapsed time, excluding the text, user or message IDs and credentials. This user-approved refinement followed a missing start receipt on the first long-idle run.

## Assumptions and risks

The target daemon is running and able to receive Feishu messages. A supported local server must expose loaded state and client attribution. Server versions may differ in how quickly full items are visible. A live test must establish attribution and original terminal progress. Missing proof never qualifies as a pass.

## Requirements coverage

| Requirement | Coverage |
| --- | --- |
| REQ-001 | A, B, D1, E |
| REQ-002 | B, C, D2, E |
| REQ-003 | C, D3, E |
| REQ-004 | A, C, D3, E |
| REQ-005 | A, C, D1, D2, E |
| NFR-001 | A, D1, E |
| NFR-002 | E |
