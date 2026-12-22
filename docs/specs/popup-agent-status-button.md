# Popup Sidebar Agent Button Status & Quick-Locate Popover

> Status: **Shipped & refined** (2026-12-22, aligned with D13 in `docs/specs/agent-collaboration-api.md`)
> Branch: `main`

## 1. Goal

Upgrade the bottom-left **Agent** tool button in the persistent popup window's sidebar footer (`InboxSidebar.vue` `.workspace-tools`) so the user can:

1. Glance at how many Agents are actively running in the background across all online Macs without leaving the popup.
2. Hover over the `Agent` button to inspect live active Agents (running + waiting for answer) in a lightweight popover.
3. Click any Agent row in the popover to open the **Agents Console** window targeting that session—or, when the window is already open, smoothly bring it forward and locate that exact session (switching back from New Task, relaxing filters, expanding collapsed sections/branches, scrolling to center, and flashing a subtle locate highlight).

## 2. Locked Product & Visual Decisions

### 2.1 Bottom-Left `Agent` Button Badge
- **Style**: Refined opaque monochrome graphite micro-badge (`12.5px` height, `9px` semibold `tabular-nums`, tucked on the upper-right shoulder of the robot icon without rising above the antenna; Light: opaque `color-mix(in srgb, #1d1d1f 68%, var(--ws-soft))` fill with `#fff` text; Dark: opaque `color-mix(in srgb, #ebebf5 24%, var(--ws-soft))` fill with `#f5f5f7` text and subtle inner highlight + sidebar cutout ring so the underlying icon stroke never bleeds through). Zero loud accent colors.
- **Count Semantics**: Counts **all background-active sessions across all online devices** (local Mac + paired online remote Macs), **excluding `waitingHuman`** sessions (which already appear in the inbox list above). Includes child and adopted sessions once sub-agent collaboration lands, matching the popover's "Running" section count and the Agents Console's active filter. Hidden completely when count is `0`.
- **Direct Click**: Clicking the `Agent` button itself keeps existing behavior (opens/focuses Agents Console targeting the currently open request's session if available, or opens the Console window as left).

### 2.2 Hover Popover (`AgentStatusPopover.vue`)
- **Trigger & Dismissal**:
  - Hovering the `Agent` button opens the popover after a `150ms` intent delay; moving the pointer smoothly across the gap into the popover keeps it open; leaving both button and popover closes after `200ms`.
  - Keyboard accessible: `ArrowUp` / `ArrowDown` on the focused `Agent` button opens and moves through rows and footer buttons; `ArrowLeft` / `ArrowRight` moves between the split footer actions; `Enter` activates the focused control; `Escape` closes and returns focus to the `Agent` button.
  - Dismisses immediately on clicking an item, clicking outside, window blur, document hidden, or drawer/workspace close.
  - Rendered via `Teleport to="body"`, anchored upward above the `Agent` button, clamped inside viewport bounds even when the sidebar is resized down to `192px`.
- **Layout**: **Status-partitioned, 2-line compact cards**:
  - Header: title (`活跃 Agent` / `Active Agents`) + right summary counts (`运行中 N · 等待回答 M`).
  - Section 1 (`运行中` / `Running`): background-active sessions (`working`, plus future `waitingChildren` / `waitingSupervisor`), ordered stably by immutable `startedAt` ascending (with deterministic `recordSelectionKey` tie-breaker) so live tool calls never reorder rows under the cursor.
  - Section 2 (`等待回答` / `Waiting for reply`): sessions currently waiting for human input (`waitingHuman`), ordered by the same stable `startedAt` ascending rule.
  - Each row:
    - Left: `BrandBadge` (`list` for roots, `nav` for nested children, carrying `SessionMark` chip via `useSessionMarks()`) + top-right status dot (`working` = `--ind-working`, `waitingChildren` = `--accent`, `waitingSupervisor` = `--accent-indigo`, `waitingHuman` = `--accent-orange`).
    - Line 1: Session title + optional `MarkLabelPill` + optional D13 micro-tags (indigo inbox count on supervising parent, dashed `托管`/`Managed` on adopted sessions, `来自父树`/`Detached` on promoted detached children) + right-aligned state indicator (`StatusInd` 3-dot sweep for `working`/`waitingChildren`, calm indigo message bubble SVG for `waitingSupervisor`, orange bell SVG strictly for `waitingHuman`) + elapsed/waiting duration.
    - Line 2: Project name (or `spawnLabel` chip when a child shares its parent's project) + current tool/action or waiting preview + remote `DeviceIcon` and host name chip when `hostId !== "local"`.
  - Footer: split dual-action bar when `newTaskSupported` is true (`+ 新建任务` / `+ New task` on the left invoking `openNewTask()`, which routes directly into the Agents Console's embedded New Task composer and opens its floating Project Palette, and `Agent 状态窗口 →` / `Agents Window →` on the right); falls back to a single full-width `打开 Agent 状态窗口 →` / `Open Agents Window →` button when `newTaskSupported` is false.
  - Empty state (`0` running & `0` waiting): hovering still opens a lightweight empty card (`当前没有活跃 Agent` / `No active Agents`) with the same footer bar so users can launch a new task or open the Agents Window immediately.
- **Zero Emoji**: Strictly monochrome inline vector SVGs throughout.

### 2.3 D13 Sub-Agent Extensibility Alignment
Aligned 1:1 with D13 of `docs/specs/agent-collaboration-api.md` so the popover works out-of-the-box when sub-agent collaboration merges:
- `AgentRecord` carries optional future fields (`parentSessionId`, `parentKind`, `spawnLabel`, `spawnDepth`, `supervisorSessionId`, `supervisorKind`, `quiescence`, `detached`, `adopted`, `pendingRequest`).
- `treeParentOf` placement:
  - Normal spawned child (`parentSessionId && !detached`): solid hairline tree guide rail, `14px` per level in the compact popover (matching Console's `15px`), capped at 3 visual levels.
  - Adopted independent session (`!parentSessionId && supervisorSessionId`): dashed indigo guide rail + dashed `托管` / `Managed` micro-tag.
  - Detached child (`parentSessionId && detached && !supervisorSessionId`): promoted to top level with `来自父树` / `Detached` micro-tag; its human questions appear in `等待回答` with the orange bell.
- Orange bell is strictly reserved for waiting on the human; `waitingSupervisor` uses the calm indigo dot and indigo message bubble icon.

### 2.4 Click-to-Open & Locate in Agents Console
- Clicking any row in the popover (including `等待回答`, local or remote) calls `openConsoleTarget(hostId, sessionId)` (passing `"local"` for local sessions or remote `hostId` for remote sessions).
- In `AgentsView.vue` + `Sidebar.vue`, targeting a specific session via `agents-goto` or initial URL query:
  1. Switches `paneMode` from `"newtask"` back to `"detail"` (host-only jumps still preserve an active New Task draft).
  2. Relaxes `hostFilter` if the current host filter excludes the target host (preserving `"all"` when already `"all"` and targeting `"local"`).
  3. Relaxes state `filter` to `"all"` if the current state filter hides the target session.
  4. Expands any collapsed Mac host section (`host:<id>`) and collapsed project group (`group.key`) in `Sidebar.vue` (with hook ready for collapsed ancestor branches).
  5. Smoothly scrolls the target row to vertical center (`scrollIntoView({ block: "center" })`) and triggers a brief subtle locate highlight (disabled under `prefers-reduced-motion`).
- **Stable Console Sidebar Ordering**:
  - Within each project group, `working` and `waitingHuman` share the same active tier (`stateWeight = 0`) and sort by immutable `startedAt` ascending + deterministic `recordSelectionKey` tie-breaker, so neither tool calls nor Q&A transitions cause rows to jump. `idle` and `ended` sessions follow in reverse recency (`lastActivity` / `endedAt`) with the same deterministic tie-breaker.
  - Project groups within each Mac sort as active projects first, idle/ended-only projects second, alphabetically by project label (`key` tie-breaker) within each tier, with unknown projects always last.

## 3. Data Flow & Zero Extra Broker Traffic

- `PopupInboxView.vue` connects one local IPC `desktop_v7` stream (`connectDesktopV7` + `consoleSubscribeV7`) **only while `persistent && mainOpen && !minimized`**, closing it immediately when the persistent window closes, minimizes, or unmounts.
- `ConsoleSubscribeV7` reads daemon-cached state (`hosts[0]` for local `AgentRecord[]`, `hosts[1..]` for already-synced remote Mac `RemoteAgentView[]` filtered to `host.online`), sends **no `consoleFocus` / `remote_watch`**, and generates **zero additional MQTT Broker traffic**.
- Reconnects with bounded exponential backoff on `{ event: "operationError", hostId: "__daemon__", opId: "__disconnected__" }` while active.
