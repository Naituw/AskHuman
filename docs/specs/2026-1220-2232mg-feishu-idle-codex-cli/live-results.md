# Real Mac verification

> **Historical exercises.** These observations end at 25d29afa. The [final Mac exercise on 6baebf71](implementation.md#event-99) covers both terminals before upstream integration. The [verification issues](issues.md) explain earlier failures and their resolutions.

The first exercise used macOS 14.6.1 arm64, Codex CLI 0.179.0 and the dedicated Dev build of 4c8e3b61. The test profile had only the AskHuman integration. The Dev daemon used one approved Feishu bot and a test-only idle timeout of 10,800 seconds. No relay to the daily instance was enabled. The command sender was bound through direct-chat detection. All times use UTC+08:00. The first three exercises ran on 2026-12-21 and the [fourth](#fourth-full-exercise-on-9a915df3), [fifth](#fifth-full-exercise-on-e8328876), [sixth](#sixth-full-exercise-on-d045c6af) and [seventh](#seventh-full-exercise-on-4ce94e51) exercises ran on 2026-12-22. The [eighth](#eighth-full-exercise-on-8e8f6f0f) ran on 2026-12-23. The [ninth](#ninth-full-exercise-on-0cc1b000) and [tenth](#tenth-full-exercise-on-a4a0ef79) exercises ran on 2026-12-24. The [eleventh](#eleventh-full-exercise-on-bc736147), [twelfth](#twelfth-exercise-on-ed97becb), [thirteenth](#thirteenth-exercise-on-ed97becb) and [fourteenth](#fourteenth-exercise-on-3745c9bc) ran on 2026-12-25.

## Method

Use a regular interactive terminal without tmux for a new conversation and a separate tmux server for a manually resumed conversation. Seed different random words in prior turns, then wait for completion. Leave the original clients attached. Check each original thread ID against the Dev registration, number and loaded thread set. Compare user item and turn identities before and after each direct message. Use read-only server queries without subscribing, restoring or submitting anything. Observe the terminal's existing output before sending a subsequent local message. Omit prompts, private IDs and words from the report.

## S7.1 — New conversation in a regular terminal

The first turn completed at 01:55:27. Registration 1 had no dedicated PID. The operator confirmed both numbers in the Feishu list. The two read-only snapshots around the query were 68 seconds apart and identical on both threads, including the last activity. Registration 1 remained at one turn and one input.

The operator sent a single numbered message asking for the prior word without including it. At 01:59:13 the original thread started a second turn. It had exactly one additional user item and a fresh client ID. The input matched the command body. The original terminal emitted the working indicator, prompt and correct previous word automatically. The operator confirmed the Feishu start receipt. Registration 2 did not change. The remote turn finished at 02:03:15. At 02:03:36 the same terminal accepted a local prompt. Registration 1 and the original thread advanced to three turns and three user inputs without reopening, resuming or refreshing. The terminal displayed the requested local reply, the operator handled the final card and the thread returned to idle.

## S7.2 and S7.3 — Resumed conversation in tmux

The resumed conversation completed its seed turn at 01:53:58 with six turns and six user inputs in total. Registration 2 had no dedicated PID. The same Dev daemon and client remained attached. At 02:56:45 the ordinary registry had moved registration 2 to ended. The Codex service still showed that thread idle, loaded and eligible. Independent observations were 3,731 seconds apart, with unchanged history and last activity. The operator confirmed the Feishu list showed 2 as available. The query added zero user inputs and zero turns.

The Dev reserved the first message at 03:00:13. The original thread started its seventh turn at 03:00:14, 3,976 seconds after the previous completion. Its one new input matched the body without the word. The terminal showed the prompt and working indicator automatically, then displayed the correct word. The first Feishu receipt was missing. The operator sent a separate message, reserved at 03:01:05. The operator saw the pending count and then the read receipt. The second event appeared as an interjection without an additional turn. At 03:07:30 the original tmux client accepted local input and began turn eight.

**Result for this build** — The first missing receipt and manual second send prevent an uncontended acceptance pass. The transport error itself was not preserved. Repeat the complete procedure on the revised build.

## Second full exercise on 1c3cd3a3

A fresh regular terminal (3) and the resumed tmux client (2) completed their seed turns at 10:04:03. After 3,730 seconds of inactivity the ordinary registry had retired both registrations. The same daemon and CLI clients were running. The local service still had both original threads loaded, idle and available. Observations 3,699 seconds apart confirmed no changes. The operator reported two gray entries, numbered 2 and 3, with no unavailable or ended label. Snapshots 338 seconds apart across the real Feishu status request showed no change to activity, IDs, inputs or turns.

A single distinct direct message for each number arrived at 11:13:08 and 11:14:55 respectively. Both started exactly one turn on their original thread at those times. The two equal bodies contained neither word. Each terminal showed progress automatically, each response reproduced the correct word, and each new turn had exactly one matching user item with a distinct client ID. Counts moved from 9 to 10 and 1 to 2. The daemon recorded accepted Feishu notifications at 11:13:13 and 11:15:00. The operator confirmed receipt of both, each describing uncertainty. Both remote turns completed, then the original terminals accepted new local input at 12:18:53 and 12:19:08. Counts moved to 11 and 3 respectively. Neither client was refreshed or reopened.

**Result** — Transport and continuity verified. Both receipts were inconclusive despite subsequent proof of delivery. S7.1 and S7.2 remain open for a confirmed start.

## Third full exercise on 9d8b2d8b

The tested source was 9d8b2d8b. The macOS 26 arm64 installation job of run 50768592082 produced the Dev executable. The dedicated Mac Dev service received commands through its own Feishu app. The operator handled the synthetic local-only closeout cards. No configuration or messages were sent to the daily installation.

| Observation | Resumed conversation in tmux (3) | Fresh conversation in a regular terminal (4) |
| --- | --- | --- |
| Seed completed, terminal left open | 19:32:34, 12 turns and 12 inputs | 19:32:34, one turn and one input |
| Real elapsed inactivity before the list check at 20:35:04 | 3,750 seconds | 3,750 seconds |
| Operator inspection of Feishu status | 3 listed and available | 4 listed and available |
| Original numbered message and start time | 20:40:39 after 4,085 idle seconds | 20:42:42 after 4,208 idle seconds |
| Feishu accepted provisional then confirmed-start receipts | 20:40:44 and 20:40:47 | 20:42:45 and 20:42:54 |
| Same thread after the remote input | 13 turns and 13 inputs | Two turns and two inputs |
| Original terminal accepted the next local input | 20:47:57, 14 turns and 14 inputs | 20:47:55, three turns and three inputs |
| Local reply completed and returned to idle | 21:00:41 | 21:00:39 |

The same daemon ran throughout. Both registrations lacked a dedicated PID and aged into the ordinary ended list. The Codex service still showed both threads loaded, idle and accepting input. Two snapshots 3,707 seconds apart on the monotonic clock matched exactly. The real Feishu status query was bracketed by another two observations 206 seconds apart. Numbers, activity, thread IDs, inputs and turns did not change.

The operator sent one numbered message per target, with identical text containing neither of the separate random words. Each original thread gained one fresh user item with a distinct client ID, the expected content digest and exactly one new turn. Terminal output captured before any subsequent local input included the remote prompt and active work indicator on each terminal. Both replies recalled only the correct previous word. Both remote turns completed at 20:45:53. The operator confirmed the two receipts arrived in the correct order for each command. The two later local prompts were each the sole new input in one further turn and both returned the expected reply in the original window. Prior history and thread identity remained unchanged. No window refresh, new attachment or resume was used after seeding.

**Result** — S7.1, S7.2 and S7.3 passed for this revision. With no active verification requests left, the test clients, dedicated shared server and Dev daemon were stopped.

## Fourth full exercise on 9a915df3

On 2026-12-22 (UTC+08:00), the operator used real Feishu direct messages with the [verified arm64 installation](implementation.md#event-15) and Codex CLI 0.179.0 on macOS. The new Dev run assigned fresh numbers. The resumed thread was opened manually before seeding. Both original terminals remained open throughout the exercise.

| Observation | Resumed tmux (4) | Fresh regular terminal (5) |
| --- | --- | --- |
| Prior turn ended | 02:39:04 | 02:39:00 |
| Idle at 03:40:34 before status | 3,690 seconds | 3,694 seconds |
| Feishu status card | Listed, original number | Listed, original number |
| Remote input and prior inactivity | 03:42:56 after 3,832 seconds | 03:43:11 after 3,851 seconds |
| Provisional and confirmed-start notifications | 03:42:56 and 03:42:58 | 03:43:11 and 03:43:13 |
| Remote turn completed | 03:45:59 | 03:46:00 |
| Local input and completion | 03:46:23 to 03:47:16 | 03:46:22 to 03:47:14 |
| Turn and user input counts at seed, after status, remote, local | 15, 15, 16, 17 | 1, 1, 2, 3 |

The same daemon and original thread IDs were observed throughout. Both PID-less registrations had aged into the ended list while the original services reported loaded, idle, input-capable threads. Initial snapshots 3,674 seconds apart on the monotonic clock matched. The two snapshots bracketing the real status query were 98 seconds apart with the same history, activity, numbers and input counts. The operator confirmed the card and both notification sequences. A private screenshot corroborated these observations. Existing session titles can contain prior prompt text, so the screenshot and test words are excluded from these records.

Each remote command used the same message body without either prior random word. Both inputs matched the expected digest and had distinct client IDs. Both original terminals displayed progress before any local input. Each completed reply recalled only its own prior word. Local typing produced the expected reply on each original terminal without a refresh or reconnection. Both prior history prefixes matched, and each original service returned to idle. The two terminal clients, dedicated service and test daemon were then stopped with zero open requests.

**Result** — S7.1, S7.2 and S7.3 passed on the repaired revision.

## Fifth full exercise on e8328876

On 2026-12-22 (UTC+08:00), the operator repeated the exercise on macOS 14.6.1 arm64 with [the Dev installation](implementation.md#event-19) and Codex CLI 0.179.0. The isolated daemon used the same test timeout of 10,800 seconds. Only the dedicated Feishu channel was enabled. Both original terminals stayed open.

| Observation | Resumed tmux (5) | Fresh regular terminal (6) |
| --- | --- | --- |
| Prior turn ended | 12:23:56 | 12:23:54 |
| Idle at 13:26:24 before status | 3,748 seconds | 3,750 seconds |
| Feishu status card | Available, same number | Available, same number |
| Remote input and prior inactivity | 13:27:59 after 3,843 seconds | 13:28:21 after 3,867 seconds |
| Provisional and confirmed-start notifications | Both at 13:28:00 | Both at 13:28:22 |
| Remote turn completed | 14:33:11 | 14:33:14 |
| Local input and completion | 14:33:38 to 14:40:33 | 14:33:37 to 14:40:30 |
| Turn and user input counts at seed, after status, remote, local | 18, 18, 19, 20 | 1, 1, 2, 3 |

The inactivity snapshots were 3,740.96 seconds apart on a monotonic clock. Neither registration had a dedicated PID. Both aged into the ordinary ended list while their original services still reported loaded, idle threads accepting input. Snapshots bracketing the real status query were 57.01 seconds apart and matched on daemon, thread, session number, activity, history, input and turn counts. The operator confirmed both listings and the order of each pair of notifications.

The two commands had identical bodies containing neither prior word. Each produced exactly one matching input and one turn on its original thread, with distinct client IDs. Both terminals showed progress before local interaction. Each reply recalled only its own word. After the operator closed the Dev prompts, direct typing in each original terminal produced the expected local reply without refreshing or reconnecting. Both history prefixes matched. Both threads returned to idle. With zero requests outstanding, the test clients, their shared service and the dedicated Dev daemon were stopped.

**Result** — S7.1, S7.2 and S7.3 passed on e8328876.

## Sixth full exercise on d045c6af

On 2026-12-22 (UTC+08:00), the operator tested [the Dev build](implementation.md#event-23) with Codex CLI 0.179.0 on macOS 14.6.1 arm64. The isolated daemon had a 10,800-second idle timeout. Only the test Feishu channel was enabled. Both original terminals stayed open.

| Observation | Resumed tmux (6) | Fresh regular terminal (7) |
| --- | --- | --- |
| Prior turn ended | 18:22:21 | 18:22:23 |
| Idle at 19:24:56 before status | 3,755 seconds | 3,753 seconds |
| Feishu status card | Available, same number | Available, same number |
| Remote input and prior inactivity | 19:28:00 after 3,939 seconds | 19:28:23 after 3,960 seconds |
| Provisional and confirmed-start notifications | 19:28:01 and 19:28:02 | 19:28:24 and 19:28:25 |
| Remote turn completed | 19:28:48 | 19:28:50 |
| Local input and completion | 19:31:00 to 19:31:31 | 19:30:58 to 19:31:32 |
| Turn and user input counts at seed, after status, remote, local | 21, 21, 22, 23 | 1, 1, 2, 3 |

The inactivity snapshots were 3,742.17 seconds apart on a monotonic clock. Both registrations lacked a dedicated PID and aged into the ordinary ended list. The original Codex service still reported both threads loaded, idle and accepting input. The snapshots around the real status query were 91.39 seconds apart. The daemon, thread, number, last activity, history and counts matched. The operator confirmed that both numbers were available.

Each command carried the same text, with neither code word. The resulting user items matched that text, had distinct client IDs and each started one turn on the intended thread. The operator confirmed both pairs of receipts in order. The original terminals showed progress automatically and each returned only its own code word. Direct typing in those terminals then produced one new turn and the expected local reply on each thread. Neither terminal needed a refresh or reconnect. Both retained their full history prefixes and returned to idle. The test clients, their shared service and the Dev daemon were stopped with zero outstanding requests.

**Result** — S7.1, S7.2 and S7.3 passed on d045c6af.

## Seventh full exercise on 4ce94e51

On 2026-12-22 (UTC+08:00) the operator tested [the Dev build](implementation.md#event-27) with Codex CLI 0.179.0 on macOS 14.6.1 arm64. Only the test Feishu channel was enabled. The dedicated daemon had a 10,800-second idle timeout. The two original terminals stayed open throughout.

| Observation | Resumed tmux (7) | Fresh regular terminal (8) |
| --- | --- | --- |
| Prior turn ended | 21:50:54 | 21:50:55 |
| Idle at 22:54:47 before status | 3,833 seconds | 3,832 seconds |
| Feishu status card | Available, same number | Available, same number |
| Remote input and prior inactivity | 22:56:36 after 3,942 seconds | 22:56:42 after 3,947 seconds |
| Provisional and confirmed-start notifications | 22:56:37 and 22:56:38 | 22:56:43 and 22:56:44 |
| Remote turn completed | 22:57:30 | 22:57:33 |
| Local input and completion | 22:57:46 to 22:58:26 | 22:57:44 to 22:58:25 |
| Turn and user input counts at seed, after status, remote, local | 24, 24, 25, 26 | 1, 1, 2, 3 |

The two snapshots bracketing inactivity were 3,817.96 seconds apart on a monotonic clock. Both ordinary registry entries lacked a dedicated PID and had aged into the ended list. The original service reported both threads loaded, idle and accepting input. The operator saw both numbers available. Across 47.42 seconds bracketing the Feishu status query the daemon, thread identities, numbers, last activity, history and counts stayed unchanged.

Both messages used identical bodies with neither code word. Each created exactly one matching user item on its intended thread. The two client IDs were distinct. The operator confirmed both pairs of receipts in order. Both terminals automatically showed progress and each returned only its own code word. During the remote turns one local daemon status probe timed out after five seconds. Subsequent reads confirmed the same daemon and completed turns. Neither terminal needed a refresh or reconnect.

Direct typing in each original terminal started one more turn and produced the expected local reply. Both threads preserved their full history prefixes and returned to idle. There were zero outstanding requests when the test clients, shared service and Dev daemon were shut down.

**Result** — S7.1, S7.2 and S7.3 passed on 4ce94e51.

## Eighth full exercise on 8e8f6f0f

The isolated Dev installation used the verified macOS 15 arm64 artifact. The shared Codex CLI 0.179.0 service hosted a resumed conversation with three prior turns and a fresh one in a regular terminal. Both completed a new seed turn with separate random words.

| Observation | Resumed tmux (8) | Fresh regular terminal (9) |
| --- | --- | --- |
| Prior turn ended | 02:32:06 | 02:32:06 |
| Idle at 03:35:06 before status | 3,780 seconds | 3,780 seconds |
| Feishu status card | Available, same number | Available, same number |
| First refusal receipt, no input | 09:38:36 | 09:39:01 |
| New remote input and prior inactivity | 09:50:44 after 26,318 seconds | 09:51:05 after 26,339 seconds |
| Provisional and confirmed-start notifications | 09:50:45 and 09:50:46 | 09:51:07 and 09:51:08 |
| Remote turn completed | 10:24:35 | 10:24:36 |
| Local input and completion | 10:25:01 to 10:29:14 | 10:25:00 to 10:29:14 |
| Turns and user inputs at seed, after status, refusals, remote and local | 4, 4, 4, 5, 6 | 1, 1, 1, 2, 3 |

The first idle interval spanned 3,774.71 seconds on a monotonic clock. Both PID-less registrations had aged into the ended list. The original threads were loaded, idle and accepting input. The operator saw both available under their original numbers. Snapshots bracketing the status check were 21,596.26 seconds apart. Neither thread's history, last activity, input count or turn count changed.

Both initial commands received an unavailable-service response before submission. A subsequent health check recorded a load of 263 on eight cores. The exact cause of the failed queries was undetermined. After the load fell, three read-only checks succeeded. Both histories were still unchanged at 09:49:20. The operator kept both windows open and issued two new messages. There was no automatic resend.

The new commands contained the same body without either word. Each added exactly one matching user item and one turn to the intended thread with distinct client IDs. Both pairs of receipts arrived in order. Each terminal showed progress automatically and recalled only its own word. Model connections recovered without manual intervention. The original AskHuman daemon, registration numbers and Codex threads were unchanged through remote completion.

Local typing then started one further turn in each original terminal. A local daemon status probe timed out during testing. At 10:25:53, after both local turns had begun, a new Dev AskHuman daemon started and the registrations were renumbered to 1 and 2. Number stability is scoped to one daemon run. The Codex service and both thread IDs remained the same. Both terminals returned the expected local answer without a refresh, reopen or resume. All history prefixes matched and both threads returned to idle. The test clients and isolated services were stopped with zero pending requests.

**Result** — S7.1, S7.2 and S7.3 passed on 8e8f6f0f. The two original refusals and the two successful new commands are separate observations.

## Ninth full exercise on 0cc1b000

On 2026-12-24 the [verified Dev installation](implementation.md#event-35) used Codex CLI 0.180.0. A manually resumed tmux conversation had three prior turns. A new conversation ran in a regular terminal. Each received a distinct word in a completed seed turn.

| Observation | Resumed tmux (9) | Fresh regular terminal (10) |
| --- | --- | --- |
| Prior turn ended | 00:50:54 | 00:50:52 |
| Idle at 01:54:22 before status | 3,808 seconds | 3,810 seconds |
| Feishu status card | Available, same number | Available, same number |
| Remote input and prior inactivity | 01:55:48 after 3,894 seconds | 01:55:56 after 3,904 seconds |
| Provisional and confirmed-start notifications | 01:55:49 and 01:55:52 | 01:55:56 and 01:55:58 |
| Remote turn completed | 01:58:32 | 01:58:38 |
| Local input and completion | 01:59:00 to 02:01:06 | 01:59:00 to 02:01:06 |
| Turns and user inputs at seed, after status, remote and local | 4, 4, 5, 6 | 1, 1, 2, 3 |

The interval between the initial idle snapshot and the pre-status snapshot measured 3,755.98 seconds on a monotonic clock. Both ordinary registrations had expired without a dedicated PID. The original threads were still loaded and accepting input. The operator saw both available in Feishu. The snapshots bracketing the query were 53.68 seconds apart. Neither history, last activity, input count nor turn count changed.

The operator sent the same body without either word to each number. The two commands had distinct client input IDs. Each added one initiating user item and one turn in the expected original thread. The operator confirmed both notification sequences. Both terminals automatically displayed the new input and progress, then returned only their own word. Direct typing in those same terminals produced the expected local answer. Every previous history prefix matched. The original thread identities, registration numbers and Dev daemon remained the same throughout.

The model connection recovered after timeouts during the seed exercise. Two local daemon status probes timed out, one during remote completion and one after exiting the terminals. Subsequent checks reached the same daemon. Neither incident required a repeated message or a restart. The final snapshot showed two idle threads and no pending requests. Both clients and the isolated services were stopped.

**Result** — S7.1, S7.2 and S7.3 passed on 0cc1b000.

## Tenth full exercise on a4a0ef79

On 2026-12-24 (UTC+08:00), the [verified Dev installation](implementation.md#event-39) ran Codex CLI 0.180.0. A regular terminal opened a new conversation. A tmux terminal resumed the conversation with three prior turns from the previous exercise. The operator used a dedicated Feishu bot. Each conversation received a different random word in its seed turn.

| Observation | Fresh regular terminal (1) | Resumed tmux (2) |
| --- | --- | --- |
| Prior turn ended | 17:11:55 | 17:11:47 |
| Idle at 18:15:23 before status | 3,808 seconds | 3,816 seconds |
| Feishu status card | Available, same number | Available, same number |
| Remote input and prior inactivity | 19:42:15 after 9,020 seconds | 19:42:29 after 9,042 seconds |
| Provisional and confirmed-start notifications | 19:42:17 and 19:42:18 | 19:42:31 and 19:42:34 |
| Remote turn completed | 19:47:23 | 19:47:40 |
| Local input and completion | 19:48:54 to 20:18:37 | 19:48:54 to 20:18:38 |
| Turns and user inputs at seed, after status, remote and local | 1, 1, 2, 3 | 4, 4, 5, 6 |

During preparation the first Dev daemon received SIGTERM while requests were active. Another process using the same binary took over. The initial launch requested a three-hour idle timeout. This override was not visible in the replacement process. The measurements start after the seed turns completed on the replacement. Its identity, both thread identities and their numbers stayed fixed throughout the measured interval. This result requires a running daemon and makes no claim about preserving numbers across a restart.

The idle snapshots were 3,794.71 seconds apart on a monotonic clock. Both ordinary registrations without a dedicated PID had aged into the ended list. The Codex service still reported both threads loaded, idle and able to accept input. Feishu listed both as available. Snapshots 1,209.72 seconds apart around the status request matched in activity, history, number and input count.

The operator sent the same text without either word to each number and confirmed both receipt sequences. The service recorded distinct client input IDs. Each original thread gained exactly one matching initiating input and one turn. Each original terminal displayed the remote input and progress automatically and returned only its own word. Local typing in both windows produced the expected local answer. Every preceding history prefix matched.

The model connection recovered from timeouts during setup and remote execution. Some local daemon status queries also timed out. Later queries reached the same process. No command was repeated. Both threads finished idle and there were no pending requests. The clients, dedicated Codex server and Dev daemon were stopped.

**Result** — S7.1, S7.2 and S7.3 passed on a4a0ef79.

## Eleventh full exercise on bc736147

On 2026-12-25 (UTC+08:00), the [verified Dev build](implementation.md#event-43) ran on macOS 14.6.1 arm64 with Codex CLI 0.180.0. A tmux terminal resumed the conversation with three completed turns from the previous exercise. A regular terminal started a new conversation. Each prior turn supplied a different random word. The same Dev daemon, service and two original clients stayed open throughout the measurement.

| Observation | Resumed tmux (10) | Fresh regular terminal (11) |
| --- | --- | --- |
| Prior turn ended | 00:58:18 | 00:58:23 |
| Idle at 02:01:09 before status | 3,771 seconds | 3,766 seconds |
| Feishu status card | Available, same number | Available, same number |
| Remote input and prior inactivity | 02:05:13 after 4,015 seconds | 02:05:19 after 4,016 seconds |
| Provisional and confirmed-start notifications | 02:05:14 and 02:05:15 | 02:05:19 and 02:05:20 |
| Remote turn completed | 02:07:55 | 02:07:58 |
| Local input and completion | 02:08:16 to 02:08:55 | 02:08:16 to 02:09:00 |
| Turns and user inputs at seed, after status, remote and local | 4, 4, 5, 6 | 1, 1, 2, 3 |

The uninterrupted idle snapshots were 3,762.84 seconds apart on a monotonic clock. Both ordinary registrations lacked a dedicated PID and had expired. The Codex service still had both threads loaded and idle. The operator confirmed both numbers were available. The snapshots around the status query were 180.51 seconds apart. The two thread identities, numbers, last activity values and all prior inputs and turns stayed unchanged.

The operator sent the same message body once to each number without supplying either word. Each original conversation gained one matching initiating input and one turn. The two client input IDs differed. The operator confirmed both receipt sequences. Each original client showed activity and returned only its own word before local typing. The operator closed the two remote completion cards. A subsequent local message in each original terminal produced the requested reply and added one input and one turn. All preceding history prefixes matched. Both threads finished idle with no pending requests. The clients, dedicated Codex service and Dev daemon were stopped.

The initial model connection recovered during preparation. No Feishu command was repeated. The live binary remained at bc736147. The subsequent [test-only change and final build](implementation.md#event-44) were verified separately.

**Result** — S7.1, S7.2 and S7.3 passed on bc736147.

## Twelfth exercise on ed97becb

On 2026-12-25 (UTC+08:00), the [verified Dev binary](implementation.md#event-47) ran on macOS 14.6.1 arm64 with Codex CLI 0.180.0. Both terminals finished their seed turns before 03:07:14. At 04:09:10, after 3,715.86 seconds of continuous observation, their ordinary registrations had expired and the shared server still showed both loaded and idle. The operator observed an empty status response. At 09:37:23 both original clients and threads were still present. All prior turns, inputs and last activity values were unchanged. The [Dev workspace had lost its owner file](issues.md#empty-status-after-the-dev-workspace-lost-its-owner-file). The test stopped before remote submission.

**Result** — The registration could no longer be verified in Dev. This attempt did not establish S7.1, S7.2 or S7.3.

## Thirteenth exercise on ed97becb

On 2026-12-25 (UTC+08:00), the [verified installation](implementation.md#event-47) ran on macOS 14.6.1 arm64 with Codex CLI 0.180.0. The fresh Dev workspace and both native bindings were verified before measurement. The tmux terminal resumed a thread with four existing turns. A regular terminal started a new conversation. Each received a distinct random word. Both clients, the service and the Dev daemon stayed open from the seed through the final local response.

| Observation | Resumed tmux (10) | Fresh regular terminal (11) |
| --- | --- | --- |
| Prior turn ended | 09:47:48 | 09:47:47 |
| Idle at 10:50:12 before status | 3,744 seconds | 3,745 seconds |
| Operator's Feishu list | Available, same number | Available, same number |
| Remote input and prior inactivity | 12:21:33 after 9,225 seconds | 12:21:42 after 9,235 seconds |
| Submission and confirmed-start notifications | 12:21:34 and 12:21:37 | 12:21:43 and 12:21:46 |
| Remote turn completed | 12:23:19 | 12:23:37 |
| Local input and completion | 12:24:08 to 12:25:33 | 12:24:08 to 12:25:30 |
| Turns and user inputs at seed, after status, remote and local | 5, 5, 6, 7 | 1, 1, 2, 3 |

The first two idle snapshots were 3,734.59 seconds apart by monotonic time. Both PID-less registrations had expired while the original Codex threads remained loaded, idle and able to accept input. The owner check still passed. The snapshots around the status command were 5,354.06 seconds apart. Querying the list left thread IDs, numbers, last activity, inputs and history unchanged.

The operator sent one numbered message per thread, using identical bodies containing neither word, and confirmed submission followed by start for each. Both terminals displayed progress without local input, a refresh or a new attachment. Each gained exactly one initiating input and one turn. The message digests matched the intended text and the client IDs differed. Each terminal recalled only its own word. A subsequent local prompt on each terminal produced the expected response with one further input and one turn. All history prefixes matched. Both threads finished idle with no pending requests. The test clients, dedicated Codex service and Dev daemon were stopped.

The model connection recovered during preparation. A separate local daemon status request timed out during local typing. The next read returned the original daemon PID and the two outstanding test requests. Neither Feishu command was repeated.

**Result** — S7.1, S7.2 and S7.3 passed on ed97becb.

## Fourteenth exercise on 3745c9bc

On 2026-12-25 (UTC+08:00), the [verified installation](implementation.md#event-51) ran on macOS 14.6.1 arm64 with Codex CLI 0.180.0. The tmux terminal resumed a thread with three prior turns. The regular terminal started a new conversation. Each received a different random word. Both clients, the shared Codex service and the Dev daemon remained open until the last local response.

| Observation | Resumed tmux (9) | Fresh regular terminal (11) |
| --- | --- | --- |
| Prior turn ended | 16:13:16 | 16:13:30 |
| Idle at 17:14:35 before status | 3,679 seconds | 3,665 seconds |
| Operator's Feishu list | Available, same number | Available, same number |
| Remote input and prior inactivity | 17:24:14 after 4,258 seconds | 17:24:24 after 4,254 seconds |
| Submission and confirmed-start notifications | 17:24:15 and 17:24:18 | 17:24:25 and 17:24:30 |
| Remote turn completed | 17:26:52 | 17:26:41 |
| Local input and completion | 17:27:22 to 17:28:04 | 17:27:22 to 17:28:03 |
| Turns and user inputs at seed, after status, remote and local | 4, 4, 5, 6 | 1, 1, 2, 3 |

The first two idle snapshots were 3,660.08 seconds apart by monotonic time. Both ordinary PID-less registrations expired while the original threads remained loaded and able to accept input. The Dev owner file and Git root still matched the prepared profile. A further snapshot at 17:19:41 and the post-query snapshot at 17:23:03 established unchanged thread identities, numbers, prior inputs, history and activity times.

The operator sent identical bodies without either word and confirmed a submission notice followed by a start notice for each. Each target gained exactly one initiating input and one turn with the expected text. The client IDs differed. Both original terminals showed progress and the correct distinct words before any local interaction. The model connection retried after timeouts during preparation and remote execution. Neither Feishu command was resent. Local typing then added exactly one input and one turn per thread with the expected response. All history prefixes matched. The threads finished idle. Both clients and the dedicated services stopped with no open requests.

**Result** — S7.1, S7.2 and S7.3 passed on 3745c9bc.

## Fifteenth exercise on e9d670ee

The [verified installation](implementation.md#event-55) ran on macOS 14.6.1 arm64 with Codex CLI 0.180.0. Preparation began on December 25. The table uses December 26, 2026 in UTC+08:00. The tmux client resumed a thread with three prior turns. A second client started a fresh thread in a regular terminal. Each received its own random word. Time awaiting preparation cards counted as active work. Both terminals remained open until the last local reply.

| Observation | Resumed tmux (9) | Fresh regular terminal (11) |
| --- | --- | --- |
| Prior turn ended | 03:03:01 | 03:02:57 |
| Idle at 04:06:29 before status | 3,808 seconds | 3,812 seconds |
| Operator's Feishu list | Available, same number | Available, same number |
| Remote input and prior inactivity | 04:09:26 after 3,985 seconds | 04:09:41 after 4,004 seconds |
| Submission and confirmed-start notifications | 04:09:29 and 04:09:33 | 04:09:45 and 04:09:49 |
| Remote turn completed | 04:12:17 | 04:12:17 |
| Local input and completion | 04:13:36 to 04:15:17 | 04:13:36 to 04:15:18 |
| Turns and user inputs at seed, after status, remote and local | 4, 4, 5, 6 | 1, 1, 2, 3 |

The initial and pre-query snapshots were 3,737.27 seconds apart on the monotonic clock. Both PID-less registrations had expired. Both original threads remained loaded and able to accept input. The Dev workspace owner and Git root were verified before querying. A snapshot at 04:08:52 after the operator's list check established unchanged numbers, thread identities, prior inputs, history and activity times.

The operator sent the same message body once to each number, omitting both words, and confirmed the ordered notifications. The daemon recorded accepted submission and start notices for both commands. The new initiating inputs had different client IDs. Both terminals showed progress automatically. There were model transport timeouts during preparation and remote continuation. The clients reconnected without any repeated Feishu command. Each terminal displayed its own correct word. Local typing then added exactly one new input and completed turn to each thread. All earlier history prefixes matched. Both clients ended idle. The dedicated clients and services stopped with zero open requests.

**Result** — S7.1, S7.2 and S7.3 passed on e9d670ee.

## Final candidate exercise on 25d29afa

The [verified Dev installation](implementation.md#event-62) ran on macOS 14.6.1 arm64 with Codex CLI 0.180.0 on December 26, 2026. Times use UTC+08:00. One tmux client resumed an existing thread with one earlier turn. A fresh regular terminal started another thread. Each received a different random word. Both clients stayed open. The idle intervals started after the respective preparation turns finished. No timestamps or clocks were adjusted.

| Observation | Resumed tmux (9) | Fresh regular terminal (11) |
| --- | --- | --- |
| Preparation completed | 11:06:05 | 11:06:14 |
| Inactive at 12:09:04 before the query | 3,779 seconds | 3,770 seconds |
| Operator's Feishu list | Available, same number | Available, same number |
| Remote input and prior inactivity | 12:14:13 after 4,088 seconds | 12:14:19 after 4,085 seconds |
| Submission and confirmed-start notifications | 12:14:14 and 12:14:15 | Both at 12:14:20 in that order |
| Remote turn completed | 12:17:26 | 12:17:27 |
| Local input and completion | 12:17:49 to 12:19:32 | 12:17:49 to 12:19:32 |
| Turns and user inputs at preparation, after status, remote and local | 2, 2, 3, 4 | 1, 1, 2, 3 |

The first two idle observations were 3,765.29 seconds apart on the monotonic clock. Both registrations without a dedicated PID expired. Codex still had each original thread loaded, idle and eligible for input. The Dev workspace and owner were checked before querying. The observation at 12:13:36 after the operator's Feishu status check confirmed that neither number, thread identity, activity time nor input history had changed.

The operator sent the same message body once to each number, omitting the words. Each original terminal showed progress automatically. The operator saw submission followed by confirmation of a new turn for both commands. The daemon recorded the same sequence. Each thread gained one user input matching the command body. Their client IDs were distinct. Each new response contained its own prior word and omitted the other. Local typing in each still-open terminal then added one user input and one completed turn with the expected reply. The earlier histories matched exactly at each step. Both clients returned to idle. The dedicated clients and services stopped with no pending requests.

**Result** — S7.1, S7.2 and S7.3 passed on 25d29afa.
