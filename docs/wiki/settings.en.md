# General Settings

[简体中文](./settings.md) | English

Run `AskHuman --settings` (or click **Settings** at the bottom of the main window's sidebar, or the gear in the top-right of the classic popup; on macOS also choose AskHuman → Settings… in the application menu at the top-left of the screen, or press ⌘,) to open the settings UI. The list on the left has **Overview**; **General**, **Question window** and **Away mode** for this device; **Agents** (with Behavior and a page per Agent) and **Remote control** (with Multi-Device, each IM channel and Agent tasks) for connections; and **About & updates**. The search at the top (⌘F / Ctrl+F) jumps to a setting by name or description, and `AskHuman --settings <page>` opens one page directly, for example `agents/cursor`, `remote/ios` or `remote/telegram`. This page covers the preferences on these pages. Agent integration is in Settings → Agents (or run `AskHuman setup` again), and each channel has its own guide, linked from the [README](../../README.md#documentation).

## Preference sync

Open **Settings → General → Preference sync** and choose a private folder. Preview and create a profile on the first device. On other devices, select the same folder, check the profile ID and device aliases, and review the differences before joining. iCloud Drive and other providers with local folders work independently of todo sync. A Git repository still needs commits and pulls. If a profile you already created is missing, wait for its files to download.

Sync includes 36 standard settings and 13 optional settings. Collaboration styles travel with their custom text. Credentials, connections, integration permissions, window dimensions, history and todos stay local. Shared files are readable by anyone with access to the folder, including any quick replies and custom instructions you opt into. Development instances use a separate folder.

- **Use shared** applies the chosen value here. **Share mine** publishes it for other devices. If conflicting versions were both published, resolving the conflict publishes a common decision.
- **This device only** stops sending and receiving that preference. Compare it again in **Manage sync** to rejoin. **Decide later** keeps differences pending while other preferences sync.
- Confirm locally before relaxing Cursor protection, reducing limits that would trim history, or adding login items. A zero limit stops new entries. A missing application leaves your current choice in place. Choose **Check now** after installing or connecting it.
- The folder provider transfers files. A write time confirms local storage only. Pause to make independent edits and resume to compare. Undo publishes a new change and cannot recover deleted history. Disconnect to keep your current preferences or preview your original ones. Published files remain in the folder.

## Agent collaboration styles

Choose the default collaboration style at the top of Settings → Agents → Behavior. On an Agent's own page (for example Agents → Codex), choose Follow default, Aligned, Autonomous or Custom under Collaboration style, then click Save and apply. Each Agent keeps its own complete custom paragraph and retains its draft when you switch styles. In the Agents list, an integrated Agent with readable status shows its style on its row only when it overrides the default. To use a paragraph only with Codex, save it as Codex’s custom style and choose the default for the other Agents. Codex loads it on a subsequent session protocol injection. Open a new session for Agents using rule files.

## Session titles

An Agent can name a conversation for each new task with `AskHuman agents title -v -- "<title>"` or the MCP tool `set_session_title`. The name appears in AskHuman popups, History, the Agents console, the Agent’s terminal and supported conversation lists. No wrapper script is needed. Outside a session or with naming disabled, the command exits normally.

Settings → Agents → Behavior → **Session titles**:

- **Let Agents update the session title** is on by default. New installations and older configurations without a saved choice use the current version’s default. AskHuman keeps any choice you’ve saved across upgrades. Run `AskHuman config unset sessionTitle.enabled` to restore the version default. When enabled, the rule asks each integrated Agent to name the conversation when a new task begins and keep that name through follow-ups. Turning it off removes the rule from every Agent's instructions and makes the command do nothing. An Agent's own page has a "Session title rule" row to keep the rule out of that one Agent. AskHuman never rewrites your Agents' files by itself after an upgrade, so after updating AskHuman press **Update** on each Agent (or run `AskHuman agents update`) once to bring the rule to instructions installed earlier.
- **Show the title in the terminal** renames the Rex window, the tmux window or the Zellij tab the Agent runs in (the first of them that applies), and in any other terminal sets the title of the tab. Inside a multiplexer nothing but the multiplexer is renamed, so a title never ends up in the wrong place.
- **Show the title in the Agent's own interface** updates supported conversation lists. Cursor, Antigravity and DeepSeek Harness show the title immediately. DeepSeek Harness requires a connected host. In Antigravity, AskHuman can replace the opening automatic title before its first confirmed write; once AskHuman has synced a title, any later out-of-band rename is preserved on both sides and stops automatic naming. AskHuman skips duplicate writes and keeps the previous title if a read or rename fails. Claude Code shows it on the next message or session start. If you used `/rename` in Claude, both Claude and AskHuman keep your name. AskHuman tells the Agent to stop naming that conversation. Only requesting or applying a queued rename triggers a search for older custom names. Each search has a one-second budget. If it times out, AskHuman skips that rename. Unified Grok CLI on macOS and Linux updates an open session immediately. It keeps names you set with `/rename`. Use `/rename --auto` to resume automatic naming. Pi updates the open session through the AskHuman extension when tracking or Stop confirmation is on. It keeps names you set with `/name`. Codex Desktop updates the current window through its built-in tool. When Desktop protects a name you chose, AskHuman keeps it and tells the Agent to stop naming the thread. The Codex CLI and sessions without the tool show changes when they reload the thread.
- **Keep the title history** works independently. In Codex, Claude Code and Grok, if the Agent names a conversation within two minutes of its initial automatic title, the history shows the Agent’s title and counts requests from the earlier time. **Clear the title history** removes the records without changing current titles (see [Reply history](#reply-history)).

On the command line, `AskHuman agents title --dry-run -v "<title>"` shows what a title would do in each place without changing anything, `AskHuman agents title --clear` drops the title set this way, and `AskHuman agents title --history` lists how the current session was named over time.

## Agent notes and Agent collaboration

Both live under **Settings → Agents → Behavior**:

- **Agent notes** (`experimental.agentNotes`): on by default, letting Agents send non-blocking notes with `--no-reply` (MCP `no_reply: true`). The nested switch **Alert me to notes like questions** (`experimental.noteAlert`) is off by default; turn it on to give notes the same attention as questions.
- **Agent Collaboration** (`agentCollaboration.enabled`): on by default (new installs and configs without an explicit value follow the release default; run `AskHuman config unset agentCollaboration.enabled` to restore it). Lets Agents inspect other sessions, send messages, and spawn or supervise child sessions via `AskHuman agents` or the MCP `agents` tool. The global default policy is **Ask** uniformly across all seven Agents (raising one semantic confirmation card that can remember pair-level allow/deny or target-wide allow; adoption checks pair rules only and never inherits target-wide rules). **Advanced options** holds the adopt policy, allowing YOLO child spawns (and default spawn permission inheritance), inheriting workspace trust for linked Git worktrees, the auto-close grace period for approved completed children (default 10 minutes / 600 s), and macOS Rex tab layout optimization. Turning the master switch off hides collaboration commands from CLI help and removes the `agents` tool from MCP.

## General and the question window

iCloud todo sync is under **Settings → General → Todo storage** (macOS only).
See [iCloud todo sync](todo-sync.en.md) for requirements, setup, and limitations.

**Settings → General**

- **Appearance** — theme (system / light / dark) and interface language.
- **Menu bar & background** — the status icon (Off / When running / Always), launch at login, and how the background service runs (On demand / Always running).
- **Reply-history retention** — defaults to 2000 (trimmed in batches past the limit); set it to `0` to stop recording and clear existing entries. When the existing count exceeds the limit, a "Clean up now" button appears to trim immediately. Todo history has its own limit.

**Settings → Question window**

- **Enable the question window on this device** controls local delivery. Turn it off to send questions only to enabled remote channels. With the new design, you can still open AskHuman manually.
- **Use new window design** is on by default. The window stays open after you answer, with messages, history, and todos within reach. Turn it off to return to the classic popup. If you have pending requests, the switch takes effect once you finish them.
  - **Reminder style** offers List, Card (the default), and Pill. Cards and pills rotate every five seconds. Hover to pause.
  - **Bring questions to the front** is off by default. Turn it on to bring the window forward for questions and approvals while you keep typing in the current app.
  - **macOS notifications in background** is on by default on macOS. Choose **Allow Notifications** or **Open System Settings** if prompted. AskHuman skips the notification when the compact reminder is already visible.
  - The design and these three reminder preferences apply only to this device. Switching to Classic hides the reminder options and keeps your choices.
- **Window behavior** also covers the submit shortcut, window pre-warming, and vertical layout for multiple questions. Only the classic popup offers **Always on top** in Settings and **Appear animation** on macOS.
- **Look and sound** controls the sound AskHuman plays. When it is off, background notifications still follow your macOS notification settings. On macOS 11–25, choose Solid or Blur for the window material. macOS 26 and later also offer Glass. Blur is the default. Solid is opaque. Earlier systems display Glass as Blur and keep your saved choice.
- **Default size** lets you remember the last size or choose a starting width and height. With the new design, width applies to the answer pane and excludes the sidebar. The minimum settings are 420 wide and 480 high. These controls remain available in the new design even when local delivery is off.
- **Voice input** (macOS only) — recognition language and trigger shortcut.
- **Quick replies** — see below.

## Answer windows

Questions from multiple Agents share one window, grouped by project. Switch between them in the sidebar. Each question keeps its own draft. In the new design, a compact reminder handles new arrivals when you close or minimize the window. Closing it keeps pending questions and drafts. Click a reminder to return to that question. The classic popup hides after the last answer.

The new window starts unpinned. On macOS, bring the main AskHuman window forward and choose **Window → Float on Top**. AskHuman remembers this choice separately from the classic popup’s pin setting.

Choose **Open AskHuman** on the final setup page or in standalone Question window settings, or run `AskHuman --inbox` to open the main window even when there are no questions. With local delivery enabled, **Open test window** and the setup wizard’s **Test on this device** show a question only on this device. The new window focuses that question even when automatic raising is off.

The legacy **Independent** window mode has been retired in favor of the merged window. Users who previously configured independent mode see a one-time notice at the top of **Question window** that can be dismissed with **Got it**.

## Reply history

Every reply (a "send" completed in the Desktop popup or another channel, plus a cancel you trigger yourself) is recorded locally so you can refer back to it while answering new questions. A cancellation caused by the caller going away (for example the Agent's side failed and closed AskHuman's MCP server) or by the background service stopping is recorded too, under the channel "Caller" or "System", with no answer.

- **Open** it with `AskHuman --history` for the current project or add `--all` for every project, or click **History** at the bottom of the main window's sidebar. Clicking the History icon at the top right of a request (under "⋯" in a narrow window) toggles that session's inline history thread, with a **History window ↗** link to open the History window; right-clicking a sidebar row and choosing **View in History** opens the History window directly. When opened for a session that already has history, it shows that session across projects; otherwise it falls back to the current project.
- **Project identification** — walk up from the command's working directory to the first `.git` repository root; if there's no `.git`, the working directory is used.
- **Filter** — use one two-level scope menu to pick a project, then "Everything in this project" / "All sessions" or one session from its submenu; space-separated keywords can be layered on top. Native Agent sessions show a best-effort title and short ID; MCP fallbacks are explicitly labeled as approximate sessions.
- **Session title history** — an Agent often switches tasks and renames its session, so AskHuman records every title change of every session (titles the Agent set, ones you renamed by hand in the Agent and automatic ones all count; the first-prompt placeholder does not). The search box matches these former titles too: a request found only through an older title carries a "Former name" mark, a note says how many more requests of that session fell under other titles, and "View the whole session" shows them all; sessions that once had a matching title but never asked anything are listed after the results. Once a session has two or more titles, clicking the session title in the main window's header opens the session card with the title list (on all platforms; the classic popup shows a numbered history button in the macOS title strip and on the Agent badge's hover card), and the Agents console's session header opens the same list. "View this period's requests in History" on a row narrows History to the requests sent while that title was in force, with a removable period tag. On the command line, `AskHuman agents find <words…>` runs the same search and `AskHuman agents title --history` lists the current session's titles.
- **Draft from a caller that went away** — when the caller goes away the popup still closes at once, but what you had typed and not submitted (options, text, pictures, files, annotations) is kept on that cancelled record: the list marks it "Draft", the detail shows it and can copy it, and search finds it. When the same Agent session asks the same question again, the new popup brings that content back on its own, with a line at the top you can dismiss ("Loaded what you had not submitted last time"). It is only a head start: you still send it yourself, what you have already typed in the new popup is not overwritten, and each draft is brought back once. Pictures of a draft sit in the system temporary directory and are cleared after about 24 hours; the line then says how many could not be brought back. Only a caller that went away or a background service stop keeps a draft: a cancel you make yourself, or an answer given first on the phone or in an IM, does not, and neither does a history limit of `0`.
- **Clean up** — the context action reads "Delete current search results", "Clear selected session history", or "Clear selected project history" and deletes only the entries frozen when confirmation opens. New matching entries that arrive afterward are retained. "Clear all history" remains separate and is the only item shown for the unfiltered global scope.

## Quick replies

The **Quick reply** button in the popup footer (⌘K / Ctrl+K) lists your preset replies: click one, or press the digits 1–9 (0 for the tenth), and it is **sent at once**. Questions you have already answered keep your answers; the ones without an answer all receive that sentence; once every question is answered the presets grey out. What's next and choose-only questions have no presets. The phone's answer screen has the same menu in its bottom bar — one tap sends; the presets come from the origin device. Edit them there.

Edit them under **Settings → Question window → Quick replies** (or "Manage quick replies…" at the bottom of the menu):

- Five come built in ("Continue", "Use your own judgement, don't wait for me", …) in the interface language; changing any one of them makes the list yours.
- One input per row, saved when it loses focus; clearing a row deletes it; drag the handle on the left (or press ↑ / ↓ on it) to reorder; up to 10 replies of at most 200 characters; "Restore defaults" returns to the built-in list.

## Away mode and "stop using AskHuman in this session"

The other two entries in the menu are **instructions**: they do not send anything yet, they wait above the answer area and take effect with this answer when you press "Send and …".

- **Away mode**: AskHuman automatically answers Agent questions and What's next, telling the Agent to keep working toward your original objective and make ordinary decisions while respecting explicit task limits. When that objective is complete or no remaining work can proceed independently, the Agent contacts you with `--escalate "reason"` (MCP: `escalate: "reason"`). Its reason appears before the report in the popup, phone, IM and history. Old booleans and empty reasons receive corrective guidance; after three requests without a valid reason, the fourth is delivered as a clearly labeled system fallback without an Agent reason. Escalating does not end away mode. When an Agent asks What's next and the project has todos it may claim, the automatic reply adds one line saying so, that you are away so taking one is preferred, and the `todo list` and `todo claim` commands; it carries no number and no todo's words. With Cursor's "End after reporting while away" on, the receipt Cursor gets for an escalation carries the same line: it works through the todos it can claim and ends the turn only when none is left. Choose "All Agents" or "This session only" and optionally add a note that stays attached to automatic replies. Every automatic reply is recorded in history.
  - **Visible reminders** include a moon on the tray icon, a console banner and a teal strip above the phone’s tab bar. On macOS, a desktop capsule appears at the top centre of the screen. Hover or click to expand it, drag to move it, or turn it off in Settings. If a linked device is still in away mode, these reminders stay visible even when this device has left away mode. The tray lists each affected device, for example “Studio is still in away mode · for 1 h”.
  - **Turn on**: "Away mode…" in the menu, the tray menu, the "AskHuman" menu in a console session header, the moon button on the phone's Agents page, `AskHuman away on [note] [--session]`, or `/away [note]` in IM.
  - **Turn off** away mode from an escalated popup, the tray, console, capsule or phone, or run `AskHuman away off` outside an Agent process. This ends away mode on **all online devices** that have it on. Offline devices stay marked “offline, still in away mode” until you end it after they reconnect. To choose one device, use **Linked devices** in the tray or the scope menu in the console. Both `AskHuman away off --here` and IM `/back` affect this device only. On macOS, returning after five idle minutes brings up a “Welcome back” summary even if only other devices are away. It leaves away mode unchanged.
  - **Settings → Away mode**: the desktop capsule, the welcome-back reminder, and "Wait before pushing to the phone" (default: this device idle for 1 minute; the shorter of this and the "Push timing" under Remote control → Multi-Device applies).
- **Pause AskHuman** lets you answer in the original chat at your desk. Choose **Away & pause → Pause AskHuman** in the tray or the console filter menu. With one device, the console applies the change locally. With several, you can choose which devices to pause. This covers existing and new sessions on this device and skips Stop confirmations. Pending questions stay open. Permission approvals, errors and native Codex questions can still appear. Pausing replaces away mode on this device. Ending away mode elsewhere leaves the pause in place.
  - **When you leave**, resume from the tray, console or the bottom strip on iOS or Android. Tap **Manage** to choose among multiple active devices. The moon on the Agents tab and each device’s details also open the mode controls. Offline devices show their last known mode.
  - **Only new questions** follow the restored settings. Sessions you turned off stay off. Resuming never resends old questions or wakes up a session. Sessions that received a pause message get one reminder at the next tool hook that supports interjections.
- **Stop using AskHuman in this session**: this answer tells the Agent "the user chose not to use AskHuman, don't use it again"; afterwards any call from that session (including `--whats-next`) gets the same reminder immediately, and the Stop confirmation stops interrupting. Permission approvals and error notifications still work. To undo it, switch "Stop using" off for that session in the tray's Agent submenu, the console session header's "AskHuman" menu, or the phone's session row: at its next tool call the Agent reads "you may use AskHuman again" (delivered through the interject queue, so nothing is sent to the original chat and no new billed turn starts).

Stop confirmations, permission approvals, error cards and Codex native questions have no such button and are not affected by away mode.

## Cursor Desktop session protection

On macOS, **Agents → Cursor → Cursor only → Cursor session protection (experimental)** is off by default and
available while CLI/MCP integration is active. It applies to every local Cursor Desktop chat,
including chats that have not called AskHuman. One switch controls these protections.

- **Background completions no longer continue on their own.** Background commands and subagents keep
  running and retain their results; completion notifications no longer start a model turn
  automatically, so send a message to continue. Active Await calls still receive results. Goals,
  subscriptions and scheduled automation are separate.
- **Running chats keep their messages in memory (Agents window only).** When a long first turn finally
  fails, Cursor judges from the messages it still has loaded whether the submission produced anything,
  and can wrongly archive the chat. While a chat is generating, the protection keeps its loaded
  messages, lowering that risk. It costs more memory for running chats, does not fix Cursor's own
  error handling, and cannot protect a turn that already had gaps before the protection was active.
- **Longer stall waiting and retry window.** Compatible windows wait 5 minutes for inbound messages
  and allow consecutive stall retries within a 10-minute window.
- **Separate HTTP/2 connections for parallel Agent streams.** If one connection drops, streams on
  other connections can continue.

Terminal Cursor CLI is not covered.

While enabled, AskHuman keeps its background service running and automatically attaches to existing and newly
opened Cursor windows. Settings distinguish waiting, connecting, active, partly active (and name
the unavailable protections), and failed states. Each protection checks the running Cursor interfaces
before activating. Cursor uses its native behavior when a check fails.
Startup and reload require a short attachment period. No special Cursor launch command is needed, and
compatibility with future upgrades is not guaranteed.
Disabling the switch or integration restores native behavior without replaying already settled
notifications or archiving/hiding chats. Stopping the background service manually can leave existing window guards
active; disable this switch or integration to restore native behavior. `AskHuman doctor --json`
includes `cursorDesktop` diagnostics (counts of ignored unloads only; no chat IDs or message content).

## Creating Cursor tasks

**Where tasks run.** "Default runtime" under New tasks on the "Agents → Cursor" page lets you choose where new tasks run: the CLI
(default) or the Agents window (experimental, macOS only). This only decides which route is tried first: when it is not usable and the
other one is, the other one is used automatically and the page's status line says why. So with only Cursor Desktop installed and no CLI, the phone,
IM and GUI can still create Cursor tasks (through the Agents window). On the Agents window route, Cursor tasks created from the GUI,
IM `/new` or the phone start a chat in your already-open Cursor Agents window and send the task automatically. Cursor must be
running with exactly one Agents window, and the project must already be added there. Once a task has started in the Agents window,
a failure never falls back to the CLI.

**Max mode.** On the old request-based plan, Max mode is billed at API rates and burns through credits quickly, so AskHuman
turns Max off by default when it creates a Cursor task ("Max mode" on the Agents → Cursor page):

- The "Allow Max" switch in the new-task window and on the phone is off by default, is chosen per task, and is never saved; turning it on runs with Cursor's default behavior. IM `/new` has no switch and follows the default policy.
- The Cursor model list marks which models need Max. A model that needs Max does not start while Max is not allowed, and you are told to pick another model or allow Max for this task. When AskHuman cannot tell, the task still starts with a notice and is re-checked after launch.
- The CLI route turns off the CLI's global Max switch, which is a sticky global setting: manual CLI runs afterwards stay off until you turn it back on with `/max-mode`. The Agents window route only affects the chat it creates.
- If Max is found switched on again after launch, an ordinary question card alerts you.
- The policy can be changed to "Follow Cursor's current setting", which means no intervention, no blocking and no notices. The new token-based plans have no Max mode; the plan type is detected automatically and can be set manually, and on a new plan all related UI is hidden and Cursor's settings are left untouched.

## Remote control and Agent tasks

**Settings → Remote control** gathers the ways to respond when you are away from the computer.

- **Channels** — Open **Multi-Device** to set up [iOS](ios-setup.en.md), [Android](android-setup.en.md) and **Linked devices**. Both iOS and Android support Direct mode (no broker) or an MQTT broker; linking devices requires an MQTT broker. You can also enable [Feishu](feishu-setup.en.md), [Telegram](telegram-setup.en.md), [DingTalk](dingtalk-setup.en.md) and [Slack](slack-setup.en.md) independently.
- **Agent tasks** — **Allow creating Agent tasks from phone or IM** applies to the mobile app and every IM channel. It sets the background service to **Always running** and enables automatic startup where supported. Configure the environment, permissions and workspaces here. On macOS, enabling Agent tasks in `AskHuman setup` (GUI or `--text`) also offers using **Rex** for terminal Agent tasks when Rex is detected (changeable anytime on this page). Cursor, Codex, Antigravity and DeepSeek Harness have additional options on their Agent pages.
- **IM delivery** (on the Remote control page) — "On-demand IM delivery" (`channels.autoActivation`, on by default; run `AskHuman config unset channels.autoActivation` to restore the release default) and "Auto-stop watches when the active channel switches" (on by default).

For command-line setup, run `AskHuman channel mobile --agent-guide`. List linked devices with `AskHuman channel mobile peer list` and set this device’s display name with `AskHuman channel set mobile --device-name "Studio"`. The original `channel ios mac`, `--computer-name` and `--mac-name` forms still work.

### Linux remote tasks and startup

For CLI tasks, AskHuman opens a supported desktop terminal when a graphical display is reachable. On a headless server, in WSL without a GUI or when no supported terminal is installed, install `tmux` on the target device. AskHuman starts a detached session there. In a standard installation, run `tmux ls` and use the listed name with `tmux attach -t ah-<short-id>`. A connected Agent host such as DeepSeek Harness can start tasks without a terminal.

Check **Agent tasks** or run `AskHuman doctor` to see how the background service starts. **Keep this device reachable** under **Multi-Device** also selects **Always running**.

- With `systemd --user`, AskHuman enables `askhuman-daemon.service`. To start it at boot and keep it running after logout, you can run `loginctl enable-linger` for your account. AskHuman leaves this choice to you. Tasks can start without lingering.
- Without a systemd user manager, a graphical desktop starts the service at login through `askhuman-daemon.desktop`.
- If neither is available, automatic startup is unavailable. Set **Always running** with `AskHuman config set general.daemonLifecycle keepalive` and run `AskHuman daemon start` yourself or use your own service manager.

## Codex MCP environment overrides

`AskHuman agents mode codex mcp --env DISPLAY=:1` explicitly adds an environment variable to Codex's AskHuman MCP server. Repeat `--env NAME=VALUE` to merge multiple keys; the last repeated key wins. Values may be empty or contain `=`. Names must be nonempty and contain neither `=` nor NUL; values must not contain NUL. Other agents and modes reject this option before changing integration files.

Unspecified variables survive installs and updates, including existing TOML table or inline-table `env` entries. Claude and Cursor updates also preserve an existing JSON `env` object, while rebuilding other managed entry fields. Malformed environment entries abort the configuration write. This is opt-in: AskHuman does not inject desktop environment variables automatically.
