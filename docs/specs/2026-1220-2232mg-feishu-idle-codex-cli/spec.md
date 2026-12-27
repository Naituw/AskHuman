# Continue an idle Codex CLI conversation from Feishu

In a private Feishu chat, send `/status` and find the number of an available Codex CLI conversation. For example, `/msg 7 Summarize our last decision` continues conversation 7 if its original thread is still loaded and ready on the Mac.

[Confirmed requirements](requirements.md) · [Design](design.md) · [Plan](plan.md) · [Tasks](tasks.md) · [Integration checks](implementation.md#integration-checks) · [Pre-integration review](review-code.md#round-25) · [Earlier automated checks](implementation.md#event-96) · [Earlier Mac acceptance](implementation.md#event-99)

## Context and goals

A user who ended a turn may leave its terminal open for hours. A shared local server can keep the conversation available after AskHuman's ordinary inactivity cutoff. The user needs to find the conversation by number and continue it once, with an accurate outcome.

## User stories and acceptance criteria

1. Away from the Mac, I can rediscover a conversation with `/status` and send `/msg <session-number> <message>` without preparing the session. Verify REQ-001 and REQ-002.
2. On returning, I can see progress and type in that same terminal. Verify REQ-003 and REQ-004.
3. While work is in flight, I can distinguish a delivered interjection, a queued instruction and an uncertain submission. Verify REQ-004, REQ-005 and NFR-001.

## ADDED Requirements

### REQ-001 — Address a registered CLI conversation

Sources: NEED-001, CON-001, OUT-001, OUT-002

In a direct chat the configured Feishu sender may use the existing numbered message command on macOS. Require a nonempty text body and an explicit session number. Accept the parser's existing equivalent spellings. A registered CLI conversation need not have asked a question. No watch, new switch, special launcher or local confirmation is required. All existing permission checks still apply.

### REQ-002 — Discover and check the original thread

Sources: NEED-004, DEC-001, OUT-003, NEED-007

The Feishu status list must retain the same daemon-run number for a registered, loaded and available CLI conversation even after hours without activity or a dedicated PID. Listing leaves the Codex conversation, its activity time and its history unchanged. Before submitting, check that the original local server still has that exact thread loaded, idle and accepting input. A recently closed terminal is eligible while those conditions hold. Preserve cleanup for other sessions.

Use the default and enabled extra System profiles, refusing uncertain ownership. Keep prepared Dev bindings isolated. Apply verified idle state to stale working rows for both list and send, without overwriting the shared lifecycle state. AskHuman retains the minimum evidence needed to reject a disproved working state after restart (REQ-005). Render more than 20 options as numbered Feishu status cards. On each card the View action must open the selected session. Fall back to text only for a failed page. Retain the callbacks of this response alongside outstanding compose cards even when together they exceed the soft limit. Keep normal expiry and allow eviction of older queries. An error reading the enabled profiles cannot establish exclusive ownership.

### REQ-003 — Continue the conversation

Sources: NEED-002, NEED-003, DEC-001, OUT-003

Submit the parsed body, including internal line breaks, as one user message in the original thread. With no competing input, exactly one new turn uses its existing history. The original open terminal must display progress automatically and accept subsequent local input without refresh, reopen or resume.

### REQ-004 — Report delivery accurately

Sources: NEED-005, CON-002, DEC-002, NEED-007

Only an idle attempt may show a preliminary submission notice. Confirm a started turn only when its initiating input is attributable to this message on this thread. An acknowledgment, queue entry or unrelated activity alone cannot establish that. If local input wins the race, allow one interjection and report that outcome. Never force another turn. For an unknown number, unloaded thread or known pre-send outage, explain why nothing was sent. If delivery is uncertain, advise checking the original conversation before resending. Do not retry automatically. Protect active Feishu queries and numbered submissions through their final receipts from daemon idle exit. Release that protection on completion, failure or cancellation. The final automatic idle exit decision must close admission to these requests at the same time. Later arrivals cannot claim or submit a message during shutdown.

### REQ-005 — Respect in-progress work

Sources: CON-003, DEC-001, NEED-005, NEED-007

Preserve working CLI interjections, including ordinary active clients without a shared server. Explicit unloading or loss of a verified idle thread before new work invalidates any fallback to its stale working label. Once the service reports idle, a pending, failed or incomplete prior-turn read cannot authorize either submission or queueing. A later command may start a turn after a successful eligibility check. Only new work can restore queueing after this observation, including across a daemon restart. A restart alone must leave independent working clients eligible. Deliver each accepted message once to the original conversation, in the order the listener received the commands, subject to NFR-001. A waiting tool from a previous turn cannot consume a later message. If a later numbered command arrives after the turn ends while the sender's earlier numbered text is still unread, submit one input in queue order with the existing blank line separator. Preserve unrelated pending messages and refuse the new command if delivery in order cannot be established. Never start a turn on completion alone. Immediate delivery retains its current receipt. Queued delivery retains the pending count then a read receipt upon consumption. Neither adds a submission notice. A question or approval, including a card or a plain-text fallback, remains pending until answered separately. The command must never supply an answer, approve an action or start another turn while waiting.

### NFR-001 — Prevent repeat delivery

Sources: DEC-003, NEED-007

An original Feishu message ID within the authorized context may be admitted only once across the idle and working paths, including in-flight duplication and a replay after the state changes. Different message IDs are independent even for identical bodies.

Only an interrupted handoff of numbered working input with no reliable outcome may be repeated after restart. Include the uncertain entry once with the next ordinary hook, answer or eligible same-sender idle input. Attach a warning to that entry alone. Require checking the original conversation, execution records and actual results, following ongoing work, skipping completed work and asking the user before risking a duplicate side effect when uncertain. Preserve later text unchanged. A second interruption cannot authorize another repeat. Restart alone never submits input. Definite failures stay queued, confirmed consumption stays final and uncertain idle submissions are never retried.

### NFR-002 — Verify real and isolated behavior

Sources: NEED-006, NEED-007, OUT-001, OUT-002, OUT-003

Require both the real exercises and the isolated checks below for acceptance. Record evidence for each. The one-hour condition depends on registration state. Record whether the test used elapsed time or an aged registration.

## Acceptance procedure

**Real Mac.** Cover a regular terminal and tmux, a fresh `codex` conversation and an already open `codex resume` conversation. In each, establish a random code word in a previous turn, record the number and thread ID locally, end the turn and leave it open. For at least one conversation without a dedicated process ID, wait past the cutoff or set its isolated test registration’s `last_activity` to at least 3,601 seconds ago. Run the normal sweep and verify that the ordinary registration has ended while the daemon, terminal and original thread remain open. Query Feishu status and verify stable numbering and zero new inputs or turns. From Feishu ask for the word without including it. Check that the same thread gains exactly one user input and one turn, the receipt agrees, progress appears automatically, the response recalls the word, and subsequent terminal input continues that thread.

**Isolated checks.** Exercise a PID-less session past one hour and controls for unrelated cleanup, a closed terminal with a still-loaded thread, unknown and unloaded targets, pre-send failure, lost confirmation, a queue-only acknowledgment, unrelated turns, concurrent local input, duplicate IDs before and after the state transition and distinct IDs with identical text. Verify both working receipt sequences and pending questions and approvals on cards and in text. Deny unauthorized or excluded wake-ups and verify existing delivery remains available.

## Constraints and decisions

The number identifies a registration, the thread ID identifies the conversation and the Feishu message ID identifies one send. Thread availability governs eligibility. No terminal inspection is required. Preserve existing access, approval and command semantics. Accept a race as an interjection and distinguish uncertain submission from known non-delivery.

## Out of scope

No new wake-up for other platforms, agents, Codex Desktop, other channels, desktop or mobile controls, implicit selection, unnumbered commands, picker or composer cards, groups or attachments. Never restore an unloaded thread from history or create, copy, fork or switch threads to fulfill the command. No discovery of unregistered windows or stable numbering across daemon restarts.

## Open questions

None. Terminal synchronization and receipt attribution require runtime verification.

## Requirements traceability

| Confirmed entry | Coverage |
| --- | --- |
| CON-001 | REQ-001 |
| CON-002 | REQ-004 |
| CON-003 | REQ-005 |
| DEC-001 | REQ-002, REQ-003, REQ-005 |
| DEC-002 | REQ-004 |
| DEC-003 | NFR-001 |
| NEED-001 | REQ-001 |
| NEED-002 | REQ-003 |
| NEED-003 | REQ-003 |
| NEED-004 | REQ-002 |
| NEED-005 | REQ-004, REQ-005 |
| NEED-006 | NFR-002 |
| NEED-007 | REQ-002, REQ-004, REQ-005, NFR-001, NFR-002 |
| OUT-001 | REQ-001, NFR-002 |
| OUT-002 | REQ-001, NFR-002 |
| OUT-003 | REQ-002, REQ-003, NFR-002 |
