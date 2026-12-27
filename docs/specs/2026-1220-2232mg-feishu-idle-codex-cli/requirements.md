# Confirmed Requirements for Starting a New Turn in an Idle Codex CLI Session from Feishu

**Feature ID**: `2026-1220-2232mg`

**Status**: Confirmed

**Last Confirmed**: 2026-12-27 (UTC+08:00)

## Authority and terminology

Only entries marked `Status: confirmed` are binding. Open questions and implementation notes carry no product authority. Keep any replaced entry with `Status: superseded` and a link to its replacement.

A **session number** is the number AskHuman assigns to a tracked conversation and shows in Feishu through `/status`. A **thread ID** identifies the underlying Codex conversation. A **Feishu message ID** identifies one message sent by the user. These identifiers serve separate purposes.

An **idle** conversation has finished its previous turn and is waiting for the next user input. A **loaded** thread is present in the local Codex App Server's memory. An **interjection** supplies an additional message to a turn already in progress.

## Needs

### NEED-001 — Address an existing conversation from Feishu

- **Status**: confirmed
- **Statement**: An authorized user sends `/msg <session-number> <message>` in a direct chat with the Feishu bot. AskHuman resolves the number to the registered Codex CLI conversation. The user can do this without first watching the conversation, enabling a new switch, changing how they launch Codex, or confirming the wake-up at the computer.
- **User Evidence**: The user selected the complete, explicitly numbered command and existing access settings. An existing AskHuman registration is sufficient even if the conversation has never asked the user a question.

### NEED-002 — Start a turn with the original context

- **Status**: confirmed
- **Statement**: When the previous turn has ended and the original thread is loaded, idle and able to accept input, submit the message body as a user input to that thread. Start one new turn with its existing conversation history. Preserve the body as parsed by the existing command, including internal line breaks.
- **User Evidence**: After choosing to end a turn, the user wants to continue the same conversation while away from the computer.

### NEED-003 — Keep the open terminal in sync

- **Status**: confirmed
- **Statement**: When the original terminal still has that conversation open, it must display the new turn's progress automatically. The user must be able to continue typing in the same conversation afterward without refreshing, reopening or resuming it.
- **User Evidence**: The user requires progress to appear in the original terminal and local input to remain usable.

### NEED-004 — Keep long-idle conversations discoverable

- **Status**: confirmed
- **Statement**: Feishu `/status` must continue to list a registered, loaded and available Codex CLI conversation after hours of inactivity. Preserve its number within the same AskHuman daemon run. The lack of a dedicated process ID and more than one hour of silence must never by themselves make an eligible conversation disappear. The user must still be able to address it by number.
- **Presentation**: Split long Feishu lists into numbered status cards with up to 20 options each. Preserve the view action on every successful page of the current response, even when the pages and outstanding compose cards together exceed the channel's soft limit of 20 cards. Retain the existing expiry interval and let subsequent queries evict older cards. Fall back to text for only the page whose card failed.
- **Constraint**: Checking availability for the list is read-only. It must send no probe messages, start no turns and load no historical threads.
- **User Evidence**: A conversation left idle in the morning must still be visible and usable from Feishu in the afternoon, even if the user has forgotten its number.

### NEED-005 — Report the actual outcome in Feishu

- **Status**: confirmed
- **Statement**: AskHuman may give an initial submission notice only for an idle wake-up attempt in the new CLI path. Report that a new turn started only after confirming that this message started it on the intended thread. Enqueueing, receiving an acknowledgment or observing unrelated activity is insufficient. If the input became an interjection, report the actual interjection outcome. Apply CON-002 when the attempt fails or the result is uncertain.
- **Compatibility**: For a Codex CLI conversation already working when the message arrives, preserve the existing receipts and their order. Immediate delivery gives the existing delivery receipt. Queued delivery gives the existing pending count and a read receipt upon consumption. Neither path gains an initial submission notice. Preserve input order for messages received by the same listener. An expired tool waiting for input must not consume a later message or cause a false immediate delivery. Keep each accepted message available for one delivery to the original conversation, subject to the interrupted handoff exception in DEC-003.
- **Transition to idle**: If earlier numbered Feishu text for this conversation remains unread when a new numbered command arrives after the turn ends, deliver the earlier text first and the new text second as one input, using the usual blank line between messages. Turn completion alone must never start a turn.
- **User Evidence**: The user explicitly required the existing interaction for working sessions to stay unchanged.
- **Request lifetime**: Count active Feishu status and numbered message work through the final response when evaluating automatic idle exit. Completion, errors and cancellation release that protection. Passive listening alone does not change the idle policy. Deciding to exit automatically and stopping admission of these requests must take effect together. Later arrivals cannot reserve a message ID, submit a turn or queue input during shutdown. No reply is guaranteed after that decision.

### NEED-006 — Verify the workflow on a real Mac

- **Status**: confirmed
- **Acceptance criteria**: Use real Feishu messages and Codex CLI on macOS. Across the checks, cover a regular terminal, tmux, a conversation started with `codex` and one opened by the user with `codex resume` and left open. Before checking status and delivery, take at least one open CLI conversation without a dedicated process ID past the one-hour registration cutoff. Either wait or set only the isolated test registration’s `last_activity` to more than 3,600 seconds ago. Run the normal expiry sweep. Keep the daemon, conversation number and loaded thread unchanged.
- **Procedure**:
  1. Give the conversation a random code word in a prior turn. Record its AskHuman number and Codex thread identity for local verification. Finish the turn and leave the terminal waiting for input.
  2. Query Feishu `/status`. Verify that the same conversation is listed under the same number and that the query creates no user input or turn.
  3. Send the numbered command asking for the previous code word without including the word in the message. Verify that the original thread receives exactly one new user input and starts exactly one new turn in this uncontended case.
  4. Verify that Codex returns the previous code word, that the Feishu receipt reflects the actual outcome and that the original terminal automatically shows progress. Continue the conversation from that terminal without reopening it.
- **User Evidence**: The user confirmed that the test may establish the expired state directly. The live Feishu and terminal checks still apply.

### NEED-007 — Verify isolation, failures and compatibility

- **Status**: confirmed
- **Acceptance criteria**: Use isolated tests for the following cases. These checks supplement NEED-006.

| Scenario | Required observation |
| --- | --- |
| A tracked, available thread has no dedicated process ID and has been idle for more than one hour | The list retains its number and a numbered message can still start a turn. Other sessions retain their existing cleanup behavior. |
| The terminal closes while the original thread remains loaded, idle and able to accept input | The command remains eligible under DEC-001. |
| The number is unknown, the thread has unloaded since the list query, or the server is unavailable before submission | No message is sent, no thread is created or restored, and Feishu explains the failure. |
| Submission may have succeeded but confirmation is lost, or only a queue acknowledgment is available | No false success or automatic resend. The user is told when the outcome cannot be confirmed. |
| A local submission starts a turn during the wake-up attempt | The remote input may join that turn once. No second turn is forced and the receipt reflects what happened. |
| Feishu repeats one event, including after the thread starts working | The repeated message ID produces no second input, interjection or turn. Two independently sent messages with identical text remain distinct. |
| A working CLI conversation receives a message immediately or consumes it later | The immediate and queued paths retain their respective receipt text and order from NEED-005, with no added submission notice. |
| A question or approval is pending, including card and plain-text delivery | The existing turn continues to wait for the user's separate response. The command neither answers it nor starts another turn. |
| An unauthorized sender, an excluded entry point or an unrelated agent is involved | No new wake-up capability is exposed. Existing commands and delivery behavior remain available as before. |

## Constraints

### CON-001 — Preserve authorization and command semantics

- **Status**: confirmed
- **Statement**: Retain the existing Feishu sender and direct-chat checks and Codex permission and approval rules. Require an explicit session number and a nonempty text body. Preserve equivalent spellings already recognized by the message command parser. A wake-up grants no additional permissions.

### CON-002 — Distinguish failure from an unknown result

- **Status**: confirmed
- **Statement**: If the number cannot be resolved, the original thread is unloaded or the channel is known to be unavailable before submission, tell the user that nothing was sent and explain why. If submission may have occurred but the result cannot be confirmed, tell the user to check the original conversation before sending again. Never automatically resubmit an uncertain attempt.

### CON-003 — Preserve questions, approvals and working turns

- **Status**: confirmed
- **Statement**: Waiting for an answer or approval remains part of an active turn. Preserve the existing interjection behavior. The message must never submit an answer, grant approval or start another turn while a response is pending. Cover both cards and plain-text fallback as compatibility checks. Redesigning the question flow is outside this feature.

## Decisions

### DEC-001 — Use availability of the original thread

- **Status**: confirmed
- **Decision**: Recheck the original thread on its local Codex App Server before attempting an idle submission, even after a recent list query. An available, loaded thread may receive input even if the terminal has just closed. No terminal-window check, screen reading or dedicated process ID is required. NEED-003 applies whenever the original terminal still has the conversation open.
- **Clarification**: Resolve the original service among the default and explicitly enabled extra System profiles. Never submit to an ambiguous owner. Dev is restricted to its own prepared binding. If a stale working registration corresponds to a verifiably completed, available thread, show it as idle in Feishu and revalidate on direct send. A waiting question or approval remains protected. If the service explicitly reports that the original thread has unloaded, do not enqueue the message. After verified idle, losing the original thread or service must also prevent queueing against the same stale working report. A matching idle report also rules out the old working registration while the previous turn is being checked. If the history read fails or is incomplete, send nothing and keep the old report ineligible for queueing. Only new work supersedes that observation. A daemon restart must retain the minimum evidence needed to reject the same disproved working state. Other working clients may continue to receive ordinary interjections after restart. An ordinary working CLI that has never exposed a shared service keeps its existing interjection path.
- **Reason**: The user accepts execution in the original loaded conversation during the interval after a terminal closes. Requiring separate proof of an open window would exclude that case.

### DEC-002 — Allow concurrent local input

- **Status**: confirmed
- **Decision**: If a local message starts a turn between the idle check and submission, allow the Feishu input to join the same conversation as an interjection. Do not resubmit it to force a separate turn.
- **Reason**: The user wants the same behavior as entering two successive messages locally, even when the messages concern different tasks.

### DEC-003 — Identify repeated delivery by message ID

- **Status**: confirmed
- **Decision**: In the authorized Feishu context, admit a given original Feishu message ID only once across the idle and working paths. This includes repeat delivery while submission is in flight or after the first delivery changed the session state. Process distinct Feishu message IDs independently even when the bodies are identical.
- **Interrupted handoff**: If a numbered working interjection was being handed off when the service stopped and its delivery is uncertain after restart, include that entry once at the next ordinary delivery opportunity. Append a warning to that entry alone. Ask the agent to check the conversation, execution records and actual results, avoid repeating completed work, follow ongoing work and ask the user first if the result is unclear and repetition could have side effects. A second interruption must not renew this allowance. This exception does not include a duplicate incoming event or an uncertain idle submission.
- **Reason**: Only the user can decide to send identical instructions twice. Text matching or a short time window would suppress intentional input.

## Out of Scope

### OUT-001 — Other platforms and channels

- **Status**: confirmed
- **Statement**: The first release targets local Codex CLI conversations on macOS through Feishu. It adds no wake-up requirement for other operating systems, Codex Desktop, other agents, other IM channels, the desktop console or mobile clients.

### OUT-002 — Other ways of sending a message

- **Status**: confirmed
- **Statement**: Do not add idle CLI wake-up to automatic target selection, unnumbered commands, picker or composer cards, group chats or attachments. Preserve existing behavior for these paths.

### OUT-003 — Conversation creation, recovery and numbering

- **Status**: confirmed
- **Statement**: Never automatically load an unloaded conversation from history, create a replacement, fork, copy or switch conversations to fulfill the command. Discovery of unregistered windows and stable numbering across AskHuman daemon restarts are outside the requirement. Preserve cleanup rules for other sessions.

## Open Questions

None. No product decision blocks specification generation. Cross-client terminal updates and attribution of an observed turn to the submitted message remain implementation verification obligations. The acceptance criteria above describe required outcomes and do not claim that these checks have passed.

## Superseded Entries

None.

## Evidence for the baseline

These references describe the behavior inspected during discovery. They do not prescribe an implementation.

- AskHuman 0.22.0 resolves [numbered commands](https://github.com/Naituw/AskHuman/blob/8f000417d0134c383e50cd699ebf524480480525/src-tauri/src/daemon/runtime/inbound.rs#L337-L433) and distinguishes [asynchronous delivery from working-session receipts](https://github.com/Naituw/AskHuman/blob/8f000417d0134c383e50cd699ebf524480480525/src-tauri/src/daemon/runtime/inbound.rs#L500-L659). The [CLI observer](https://github.com/Naituw/AskHuman/blob/8f000417d0134c383e50cd699ebf524480480525/src-tauri/src/agents/codex_cli.rs#L78-L81) permits only read operations after initialization.
- The [shared process rule](https://github.com/Naituw/AskHuman/blob/8f000417d0134c383e50cd699ebf524480480525/src-tauri/src/agents/detect.rs#L403-L421) and [one-hour fallback](https://github.com/Naituw/AskHuman/blob/8f000417d0134c383e50cd699ebf524480480525/src-tauri/src/agents/registry.rs#L1331-L1355) explain why a still-available thread can leave the list.
- The [Codex App Server protocol](https://learn.chatgpt.com/docs/app-server) distinguishes loaded threads from turn execution. [Feishu message identifiers](https://open.feishu.cn/document/server-docs/im-v1/message/intro) distinguish separate sends.

## Confirmation Log

### 2026-12-21 00:12 UTC+08:00

- **Summary presented**: Individually numbered scope, behavior and acceptance criteria using generic command placeholders and a separate receipt contract for working CLI conversations.
- **User confirmation**: The user explicitly approved the complete revised requirements and acceptance criteria for inclusion in this file.
- **Entries confirmed**: NEED-001, NEED-002, NEED-003, NEED-004, NEED-005, NEED-006, NEED-007, CON-001, CON-002, CON-003, DEC-001, DEC-002, DEC-003, OUT-001, OUT-002, OUT-003.

### 2026-12-21 to 2026-12-22 (UTC+08:00)

The operator confirmed default and explicitly enabled System profiles, rejection on unclear ownership, isolated Dev bindings, numbered multi-card status with page-specific text fallback and live correction of stale working state in both numbered input and status. These clarify NEED-004 and DEC-001. No new launcher or configuration switch is required.

### 2026-12-22 (UTC+08:00)

The operator confirmed preserving the current status response even beyond the 20-card soft limit, rejecting delivery after a verified idle thread disappears until there is new work, retaining ordinary independent working clients and preventing automatic idle exit during active status and numbered message requests through their final replies. These refine NEED-004, NEED-005 and DEC-001.

The operator confirmed that once the original service reports idle, an incomplete history check must prevent the current send and any later queueing under that same stale working report until there is new work. This refines DEC-001 and the pre-submission refusal in CON-002.

### 2026-12-24 (UTC+08:00)

The operator confirmed that the automatic exit decision must immediately close admission to new requests. Existing requests keep the protection in NEED-005. Explicit stop and upgrade behavior stay unchanged.

The operator confirmed preserving the existing interjection mechanism. Messages must reach the original conversation in input order without loss or duplication. Internal checks for obsolete connections require no extra user action. This clarifies NEED-005 and CON-003.

The operator confirmed handing unread working text and the next idle command to the original conversation together in input order, using the existing merged-read format. This clarifies NEED-005 and CON-003.

The operator authorized a single warned recovery of an interrupted working handoff whose outcome remains unknown after restart. This narrows the earlier no-duplication rule for NEED-005 and DEC-003. The warning can guide the agent but cannot establish whether a side effect happened. The operator confirmed checking before acting and asking before risking a duplicate effect. No automatic turn or resubmission of an idle command is allowed.

### 2026-12-26 (UTC+08:00)

The operator confirmed that after a daemon restart, only a previously disproved working state stays blocked. A fresh work signal restores eligibility. Independent working sessions keep their ordinary delivery path. This clarifies DEC-001. The operator requested independent review and repair until no defects remain before any further assisted live acceptance. This changes verification order and preserves NEED-006.

### 2026-12-27 (UTC+08:00)

- **Status**: superseded
- **Former timing requirement**: Wait more than one real hour before testing status and delivery.
- **Replacement**: [NEED-006](#need-006--verify-the-workflow-on-a-real-mac) accepts either natural expiry or an aged test registration. Record which method was used. The one-hour production cutoff is unchanged.
