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
- **Count Semantics**: Counts **all background-active sessions across all online devices** (local Mac + paired online remote Macs), **excluding `waitingHuman`** sessions (which already appear in the inbox list above). Includes child and adopted sessions, matching the popover header's `运行中` / `Running` count and the Agents Console's active filter. Hidden completely when count is `0`.
- **Direct Click**: Clicking the `Agent` button itself keeps existing behavior (opens/focuses Agents Console targeting the currently open request's session if available, or opens the Console window as left).

### 2.2 Hover Popover (`AgentStatusPopover.vue`)
- **Trigger & Dismissal**:
  - Hovering the `Agent` button opens the popover after a `150ms` intent delay; moving the pointer smoothly across the gap into the popover keeps it open; leaving both button and popover closes after `200ms`.
  - Keyboard accessible: `ArrowUp` / `ArrowDown` on the focused `Agent` button opens and moves through rows and footer buttons; `ArrowLeft` / `ArrowRight` moves between the split footer actions; `Enter` activates the focused control; `Escape` closes and returns focus to the `Agent` button.
  - Dismisses immediately on clicking an item, clicking outside, window blur, document hidden, or drawer/workspace close.
  - Rendered via `Teleport to="body"`, anchored upward above the `Agent` button, clamped inside viewport bounds even when the sidebar is resized down to `192px`.
  - **Adaptive dimensions**: width is `min(400px, calc(100vw - 16px))`; height hugs its content (`height: auto`) up to `max-height: min(640px, max(160px, top - 16px))`, scrolling only the middle list body (`.asp-body`) when active sessions exceed the cap while keeping header and footer fixed.
- **Layout**: **Device -> Project grouped, compact single-line rows (`32px`)** aligned with the Agents Console sidebar (`src/views/console/Sidebar.vue`):
  - Header: title (`活跃 Agent` / `Active Agents`) + right summary counts (`运行中 N · 等待回答 M`).
  - Two-level grouping:
    - When only the local Mac has active Agents, render flat project headers directly without a device header.
    - When multiple online Macs have active Agents—or when only a remote Mac has active Agents—group by device first (`本机` / `This Mac` first, then remote Macs alphabetically, showing `DeviceIcon`, host name, and active count) and by project underneath so remote projects are never mistaken for local ones.
    - Project groups follow `compareProjectGroups` (local first, remote Macs alphabetically, unknown project last, alphabetical by project label).
    - Within each project group, all active sessions (`working`, `waitingChildren`, `waitingSupervisor`, `waitingHuman`) share one unified `buildSessionTree` ordered by `compareSessions` (`startedAt` ascending + deterministic `recordSelectionKey` tie-breaker), keeping parent/child trees intact across state transitions without bouncing rows.
  - Each single-line row (`32px`):
    - Left: optional tree guide rails (solid hairline for spawned/silent children, dashed indigo for adopted sessions, capped at 3 visual levels) + `BrandBadge` (`compact`, carrying `SessionMark` chip via `useSessionMarks()`) + top-right status dot (`working` = `--ind-working`, `waitingChildren` = `--accent`, `waitingSupervisor` = `--accent-indigo`, `waitingHuman` = `--accent-orange`).
    - Middle: session title + optional `MarkLabelPill` + optional D13 micro-tags (indigo inbox count on supervising parent, bell-off silent tag with `spawnLabel`, dashed `托管`/`Managed` on adopted or cross-project supervised sessions, `来自父树`/`Detached` on promoted detached children).
    - Right: elapsed/waiting duration positioned to the **left** of a fixed `17px` far-right status indicator slot (`StatusInd` 3-dot sweep for `working`/`waitingChildren`, calm indigo message bubble SVG for `waitingSupervisor`, orange bell SVG strictly for `waitingHuman`), so status indicators align vertically along the right edge.
    - Hovering a row surfaces full title, localized state + duration, and current tool/action or waiting preview in the native `title` tooltip.
  - Footer: split dual-action bar when `newTaskSupported` is true (`+ 新建任务` / `+ New task` on the left invoking `openNewTask()`, which routes directly into the Agents Console's embedded New Task composer and opens its floating Project Palette, and `Agent 状态窗口 →` / `Agents Window →` on the right); falls back to a single full-width `打开 Agent 状态窗口 →` / `Open Agents Window →` button when `newTaskSupported` is false.
  - Empty state (`0` running & `0` waiting): hovering still opens a lightweight empty card (`当前没有活跃 Agent` / `No active Agents`) with the same footer bar so users can launch a new task or open the Agents Window immediately.
- **Right-Click Context Menu (D128 Parity)**:
  - Right-clicking any Agent row opens `InboxRowMenu` (`z-index: 100` above the popover's `90` and below `SessionMarkEditor`'s `260`) containing `SessionToolMenuItems` (`console`, `history`, local-only `todos` / `folder` / `terminal`, `copyId`) separated from `SessionMarkMenuItems` (color swatches, common marks, edit mark & title, clear mark; remote Macs respect `markBlockOf` capability checks).
  - **Lifecycle coordination**:
    - While the context menu is open, the popover stays pinned open (pointer-leave auto-close on both the `Agent` button and popover is suppressed, and pointer presses inside the menu never trigger outside dismissal).
    - Two-step `Escape`: the first `Escape` closes only the context menu and returns focus to the row; a second `Escape` closes the popover and returns focus to the `Agent` button.
    - Changing/clearing a mark or copying the session ID closes only the menu and keeps the popover open so updates are visible immediately.
    - Window-opening actions (`console`, `history`, `todos`, `folder`, `terminal`) close both menu and popover and invoke the target IPC command via `PopupInboxView.vue`.
    - Choosing `编辑标记与标题…` / `Edit mark & title…` closes the menu and popover and opens `SessionMarkEditor` hosted in `InboxSidebar.vue` so the editor outlives the popover.
    - If the targeted session leaves the active list while its menu is open, the menu closes automatically.
- **Zero Emoji**: Strictly monochrome inline vector SVGs throughout.

### 2.3 D13 Sub-Agent Extensibility Alignment
Aligned 1:1 with D13 of `docs/specs/agent-collaboration-api.md` and `src/views/console/tree.ts` (`buildSessionTree`):
- `AgentRecord` carries sub-agent collaboration fields (`parentSessionId`, `parentKind`, `spawnLabel`, `silent`, `spawnDepth`, `supervisorSessionId`, `supervisorKind`, `quiescence`, `detached`, `adopted`, `pendingRequest`, `pendingInboxCount`).
- `treeParentOf` placement (reused directly from `src/views/console/tree.ts`):
  - Normal supervised or silent child (`supervisorSessionId === parentSessionId`, or `silent && parentSessionId`): solid hairline tree guide rail, `14px` per level in the compact popover, capped at 3 visual levels.
  - Adopted session (`supervisorSessionId` without matching `parentSessionId`) or cross-project supervised session: dashed indigo guide rail when nested + dashed `托管` / `Managed` micro-tag.
  - Detached child (`parentSessionId` without `supervisorSessionId` and not `silent`, or explicit `detached && !supervisorSessionId`): promoted to the top level of its project with `来自父树` / `Detached` micro-tag; human waits render with the orange bell.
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
