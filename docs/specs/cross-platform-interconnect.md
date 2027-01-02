# Design Spec: Cross-Platform Interconnect (Windows & Linux First-Class Support)

> Status: **Aligned & Active (2026-12-27 · branch `feat/cross-platform-interconnect`)**
> Todo: `fcf46d5b-7ddb-4988-8602-61c1115846a7` (支持 Windows 和 Linux 的互联互通)
> Related invariants: [`docs/architecture-invariants.md`](../architecture-invariants.md)

---

## 0. Scope & Anti-Bloat Discipline

This specification brings **Windows** and **Linux** (both graphical desktop and headless SSH/WSL) up to first-class parity with macOS in AskHuman's multi-device interconnect, without breaking protocol compatibility or adding speculative complexity.

### Hard Compatibility Constraints
- **Frozen IPC & Wire Protocol**: Keep `PROTOCOL_VERSION = 7`, MQTT topic namespaces (`ah/<user>/...`), wire field names (`mac_id`, `mac_name`, `macIcon`, `deviceKind = "mac"`), invitation/pairing/connection-string prefixes (`ahmac1.`, `ahpair1.`, `ahconn1.`), config keys (`channels.ios`), and existing CLI commands (`AskHuman channel ios mac ...`) 100% backward compatible.
- **No Wire Extension Required**: Existing `device_icon` / `macIcon` fields already carry the 12 canonical icon IDs (`pc`, `server`, `cloud`, etc.); no new wire fields or fixtures are required.
- **Dev Instance Isolation**: Guard every system service/login-item read and mutation with `is_dev_instance_context()`. Dev/isolated instances must never touch user-global systemd units, autostart files, registry keys, real OS keychains, or the user's default `tmux` server.
- **Public Repo Hygiene**: Never introduce personal paths, usernames, LAN IPs, real credentials, or internal names anywhere in code, tests, fixtures, or docs.

### Anti-Defensive-Bloat Rules (Strictly Enforced)
- Fix **root causes** at existing module boundaries; do **not** add speculative fallback chains, unnecessary wrapper traits, background watcher daemons, or hypothetical edge-case branches.
- Never swallow errors silently (`let _ = ...` on storage writes or sync failures that affect correctness).
- Keep diffs tight, readable, and proportional to concrete requirements. Once milestones and verification suites are green, do not invent extra micro-nitpicks.

---

## 1. Aligned Architecture Decisions (D1–D8)

### D1. Linux Remote Agent Task Launch (Desktop Terminals + Headless `tmux`)
- **Unify Linux terminal resolution** in `src-tauri/src/integrations/agent_launch.rs`:
  - Extract a single Linux launcher resolver shared by `terminal_available_for`, `open_terminal_named`, `open_development_terminal`, and `test_terminal`.
  - When a usable graphical display exists (`DISPLAY` / `WAYLAND_DISPLAY` non-empty and reachable), prefer installed desktop terminals (`x-terminal-emulator`, `gnome-terminal`, `konsole`, `xfce4-terminal`, `xterm`), preserving each emulator's argument conventions.
  - On headless Linux (SSH server, WSL without GUI) or when no supported graphical terminal is installed, launch in a detached **`tmux`** session:
    - **Formal System instance**: use the user's default tmux server so normal `tmux ls` / `tmux attach -t ah-<short-id>` works out of the box:
      `tmux new-session -d -s ah-<short-id> -c <cwd> -e ... -- <AskHuman> __agent-launch <uuid>`
      Clear inherited `TMUX`, scrub external command env via `development::routing::scrub_external_command_env`, and pass required helper env vars explicitly via `-e` so daemon env never leaks into the user's default tmux server.
    - **Dev / Isolated instances**: use an instance-scoped socket `tmux -L askhuman-<instance-id> ...` so tests and Dev Instances never touch the user's tmux server.
  - Exclude raw `nohup` / `setsid` background execution (interactive Agent CLIs require a real PTY).
  - Never inject `tmux send-keys`; keep `agents/messenger/router.rs` authoritative for `can_send` and `send`.
- **Fix Linux shell/PATH assumptions** in `agent_launch.rs`:
  - Replace hardcoded `/bin/zsh` fallbacks on Linux with the account shell falling back to `/bin/sh`, and carry the resolved login `PATH` into launched helpers so `#!/usr/bin/env node` works under `systemd --user`.
- **Single readiness authority**:
  - Consolidate launchability in `src-tauri/src/integrations/agent_start.rs` so `daemon/runtime/task_launch.rs` (`task_gate_now`) does not reject non-Codex native/host routes (e.g. connected DeepSeek Harness) when no terminal is present.
  - Keep wire `TaskOptions.blocked` values unchanged (`disabled`, `notReady`, `noTerminal`, `noAgent`, `noWorkspace`) and set `markPreset = true` for terminal/tmux launches only.
  - Enable Linux in `src/lib/platform.ts` (`supportsAgentTasks = true` or capability-driven), restrict Rex terminal UI controls strictly to macOS (`TasksPage.vue`), and ensure remote new-task entry (`commands.rs`, `app/gui_host.rs`, `popup_inbox.rs`) checks the selected target host's capability rather than gating on the local machine's terminal.
  - On Linux, allow daemon-initiated title sync / collaboration placement to inspect `/proc/<pid>/environ` for `TMUX` / `ZELLIJ` cleanly where needed.
  - **Linux Rex client note**: `rex-rune` is not an official Rex client. Current Linux Rex focus matches local `kind == "app"` clients generically and falls back to `rex-rune` only when launching a window; official Rex Linux client detection will be added or replace `rex-rune` once available.

### D2. Linux KeepAlive / Persistence (`systemd --user` + `.desktop` Fallback)
- In `src-tauri/src/integrations/login_item.rs`:
  - **Guard all reads and writes** (`daemon_is_installed`, `daemon_needs_update`, `sync_daemon`, etc.) with `is_dev_instance_context()` before touching host state.
  - When a `systemd --user` manager is reachable: manage `~/.config/systemd/user/askhuman-daemon.service`:
    ```ini
    [Unit]
    Description=AskHuman Daemon

    [Service]
    Type=simple
    ExecStart="<stable AskHuman executable>" daemon run
    Restart=on-failure
    KillMode=process

    [Install]
    WantedBy=default.target
    ```
    - Use `KillMode=process` (not `systemd-run --user --scope`) so stopping or restarting the daemon unit leaves user-launched terminals and tmux sessions untouched.
    - Keep GUI Host autostart (`~/.config/autostart/askhuman-guihost.desktop`) completely independent.
    - Enable writes unit + `systemctl --user enable askhuman-daemon.service` (without `--now`, matching macOS's non-disruptive plist install so an active daemon is never killed mid-request); template updates run `systemctl --user daemon-reload`; disable runs `systemctl --user disable`, removes the owned unit, and reloads.
    - In `daemon/spawn.rs`: on a **fresh** daemon start when the systemd user unit is installed and enabled, start via `systemctl --user start askhuman-daemon.service` under the existing startup lock (falling back to detached spawn with diagnostic logging if `systemctl` fails).
  - When `systemd --user` is unavailable on a graphical Linux desktop: fall back to the existing `~/.config/autostart/askhuman-daemon.desktop`.
  - Query `loginctl show-user <uid> -p Linger --value` independently to report reboot/logout persistence status and show copyable `loginctl enable-linger` guidance (never auto-mutate account linger; do not make linger a hard prerequisite for task launch).
  - Surface synchronization errors in `runtime/mod.rs` instead of silently discarding them, and report installed/enabled/supervised cleanly in Settings & `doctor`.

### D3. Windows Multi-NIC, Dual-Stack TCP, and Cross-Platform mDNS (`Direct` Mode)
- **Shared dual-stack TCP listener** in `src-tauri/src/ios/gateway/local_transfer.rs`:
  - Replace the Unix-only hand-rolled `unsafe libc` dual-stack socket with shared `socket2` (`only_v6(false)` before bind, converting to Tokio `TcpListener`, keeping IPv4 fallback and preferred-port scanning + ephemeral fallback).
- **Windows multi-NIC IP enumeration** in `local_transfer.rs`:
  - Replace the single-UDP-route probe on Windows with `GetAdaptersAddresses(AF_UNSPEC)` via `windows-sys` (`Win32_NetworkManagement_IpHelper`, `Win32_NetworkManagement_Ndis`, `Win32_Networking_WinSock`).
  - Enumerate operational non-loopback adapters (including VPN / Tailscale `100.64.0.0/10` / WireGuard / RFC1918 / IPv4 link-local / IPv6 ULA when dual-stack), filter via existing `advertise()`, sort and deduplicate.
- **Native conflict-free `_askhuman._tcp` mDNS registration** in `src-tauri/src/ios/bonjour.rs`:
  - **macOS**: keep existing `DNSServiceRegister` (`dns_sd`).
  - **Windows**: use native Win32 `DnsServiceRegister` / `DnsServiceDeRegister` (`windows-sys` `Win32_NetworkManagement_Dns`, `unicastEnabled = FALSE`, instance `<mac_id>._askhuman._tcp.local`, TXT `id=<mac_id>` + `v=1`). Return a guard immediately on `DNS_REQUEST_PENDING` holding an `Arc<AtomicBool>` flipped by the completion callback (no arbitrary sleep!), and expose live `is_registered()` on `BonjourGuard` / `Server`. Free callback/request structures properly on deregister/drop.
  - **Linux**: use Avahi D-Bus `EntryGroup` (`EntryGroupNew` → `AddService` → `Commit`, `Free` on drop) via existing `gio` dependency on the system bus (ensure callback/completion does not stall or require a GTK window; if Avahi is absent, return `None` cleanly and keep Direct TCP usable via IP/QR).
- **Boundaries kept unchanged**: desktop-to-desktop multiplex stays on Broker; Android brokerless Direct transport remains a separate future milestone.

### D4. Windows & Linux Input Idle Detection (`src-tauri/src/idle.rs`)
- Keep public API `idle::secs_since_last_input() -> Option<u64>` unchanged.
- **Windows**: `GetLastInputInfo` + `GetTickCount().wrapping_sub(dwTime) / 1000` via `windows-sys` (`Win32_UI_Input_KeyboardAndMouse`, `Win32_System_SystemInformation`).
- **Linux**:
  - GNOME (Wayland + X11): `org.gnome.Mutter.IdleMonitor.GetIdletime` over `gio` session D-Bus with bounded timeout.
  - Native X11 fallback: dynamically load `libXss.so.1` via `libc::dlopen` (`XScreenSaverQueryInfo`, no new crate) when running under X11 without Mutter.
  - Headless / other desktops: return `None` (triggers immediate mobile notification, never false suppression).
  - **Non-blocking actor-safe cache inside `idle.rs`**: because `ios/gateway/peer_client.rs` queries idle on the single-threaded 250ms gateway tick and `agents.rs` detects recent input by comparing elapsed idle seconds, cache `(sampled_idle_secs, sampled_at_instant)` with a ~2s refresh window and at most one background refresh thread in flight. Return `sampled_idle_secs + sampled_at.elapsed().as_secs()` immediately while refreshing so the gateway actor never blocks and cached idle never appears artificially frozen.
- Update the test in `idle.rs` that previously asserted `None` on all non-macOS targets.

### D5. Concrete Cross-Platform Root-Cause Bug Fixes
1. **`ios/gateway/asset_links.rs`**: Recognize native Windows absolute drive-letter paths (e.g. `C:\...`, `C:/...`) instead of rejecting them as URI schemes (`contains(':')`), while still enforcing canonical containment inside `root`. Share filename sanitization rules (including Windows reserved device names like `CON.foo.txt`, trailing dots/spaces, byte limits) cleanly with `popup_remote.rs`.
2. **`daemon/runtime/mod.rs` (`pending_launch_matches`)**: Normalize/simplify Windows canonical `\\?\C:\...` vs `C:\...` paths (including UNC) via `path_identity` before comparing `cwd`, instead of raw string equality.
3. **`ios/store.rs`, `ios/gateway/pairing.rs`, `cli/ios_cmd.rs`, `daemon/runtime/ios.rs`**:
   - Cache each phone's `KeyBackend` in `Store` on load/store/delete so `gateway.state()` never synchronously hits the OS keychain;
   - Make read-only `AskHuman channel ios status` / `devices` use `ios_op_if_running` and serve `IosOp::State` from the existing gateway slot without triggering `ensure_ios_gateway`;
   - Propagate `put_keys` persistence errors and persist new pairing keys **before** sending `PairAccept` (keeping replacement commit-at-`pair.done` semantics);
   - Check fallback `keys.json` before keychain for phone keys too (matching existing mesh-key precedence so a key saved while keyring was locked is not shadowed later), and report locked/unavailable keyring cleanly in diagnostics.
4. **`daemon/runtime/mod.rs` (headless gateway startup race)**: When a request has no local GUI or IM surface and an iOS/mesh gateway construction is already in progress, await its construction completion with a short bound before settling exit 3 (never waiting on broker network connect, never blocking Status/tray/shutdown).
5. **`daemon/runtime/mod.rs` (`has_display`)**: Reject empty `DISPLAY` / `WAYLAND_DISPLAY` values, check the advertised display socket exists on Linux, and on Windows check `ProcessIdToSessionId != 0` (reject Session 0 Services, accept console and interactive RDP). When a lingering Linux daemon launches a GUI child, read imported `DISPLAY`/`WAYLAND_DISPLAY` from `systemctl --user show-environment` on demand if absent from its own env.
6. **`daemon/runtime/ios_tasks.rs` (`parent_label`, `workspace_id`)**: Use path-component-aware home-prefix stripping in `parent_label` and normalize workspace path spelling cleanly on Windows.

### D6. CLI Aliases & Platform-Aware `--agent-guide`
- **CLI aliases (`src-tauri/src/cli/ios_cmd.rs`, `channel_cmd.rs`)**:
  - Add `peer` as a full alias for `mac` under both `channel ios` and `channel mobile` (`AskHuman channel mobile peer invite|join|approve|deny|cancel|list|status|pause|resume|rename|revoke`).
  - Add `--computer-name` as an alias for `--mac-name`.
  - Keep `devices --json` / `status --json` property names and `"phone"` / `"mac"` discriminators unchanged for automation compatibility; use neutral labels (`Computer` / `电脑`) in human-readable tables/text.
- **Platform-aware `--agent-guide` (`src-tauri/src/cli/ios_guide.rs`)**:
  - Inject a small rendering context: `(os, has_display, clipboard_tool, transport_mode)`.
  - Adapt clipboard/transfer commands by OS:
    - macOS: `pbcopy` / `pbpaste` (+ Universal Clipboard note)
    - Windows: PowerShell `Set-Clipboard` / `Get-Clipboard -Raw` (with `clip.exe` fallback)
    - Linux Wayland: `wl-copy` / `wl-paste --no-newline`
    - Linux X11: `xclip -selection clipboard` / `xclip -selection clipboard -o`
    - Headless Linux / SSH: direct SSH pipes (`AskHuman channel mobile peer invite | ssh HOST 'AskHuman channel mobile peer join -'`), interactive terminal QR for phone pairing, no GUI or clipboard assumptions, no hardcoded `~/.local/bin/AskHuman` on Windows targets.
  - Fix `GuideState` to represent Direct mode accurately (do not falsely report Broker password set when in Direct mode), clarify iOS-only Direct mode vs Broker requirement for Android & computer linking, and ensure `import` switches transport mode to Broker when importing Broker credentials.

### D7. Full-Stack Terminology Neutralization ("De-Mac-ification")
Use one consistent bilingual vocabulary everywhere a host computer can be macOS, Windows, or Linux:

| Context | 中文 | English |
|---|---|---|
| Feature title | 多设备互联 | Multi-Device Interconnect |
| Short nav title | 多设备互联 | Multi-Device |
| Computer class | 电脑 | Computer |
| Local host (label / prose) | 本机 / 这台电脑 | This computer |
| Current phone (mobile) | 本设备 | This device |
| Peer computers section | 关联电脑 | Linked computers |
| Link action | 关联另一台电脑 | Link another computer |
| Mobile tab / pairing action | 电脑 / 添加电脑 | Computers / Add a computer |
| Paired computers / phones | 已配对的电脑 / 已配对的手机 | Paired computers / Paired phones |
| Mixed collection | 设备 | Devices |
| All / online scope | 全部电脑 / 全部在线电脑 | All computers / All online computers |
| Request origin / target | 来源电脑 / 目标电脑 | Origin computer / Target computer |
| Popup answer source | 桌面弹窗 | Desktop popup |
| Keep-alive | 保持此电脑随时可连接 | Keep this computer reachable |
| Idle status | 本机已空闲 {time} | This computer has been idle for {time} |

**Preserve macOS wording strictly for truly macOS-only features**: Apple iCloud/CloudKit Todo Sync, macOS QuickLook, Liquid Glass, macOS system notifications/speech, Terminal.app, Rex, and Apple signing/Xcode build instructions.

**All 5 surfaces in scope**:
1. **Desktop Vue (`src/`)**: `src/i18n/{en,zh}.{secondary,popup}.ts`, `IosPage.vue`, `Ios*.vue` (including `IosTrafficInfo.vue:46` hardcoded `'Mac'` and `my-mac` hostname examples), `settings/searchIndex.ts` (keep `Mac` / `Multi-Mac` as invisible search synonyms), `console/`, `PopupInboxView.vue`, `HistoryView.vue`, `TodosView.vue` (generic vs CloudKit split), `PreferenceSyncPage.vue` + `preferences_sync/store.rs` default alias (stop generating `Mac xxxx` for new profiles).
2. **Rust UI / Daemon / CLI / Onboarding (`src-tauri/src/`)**: `i18n.rs`, `app/gui_host.rs`, `daemon/request.rs`, `daemon/runtime/ios_multiplex.rs`, `ios_marks.rs`, `ios/gateway/*.rs`, `app/popup_remote.rs`, `cli/{ios_cmd,ios_guide,channel_cmd,away_cmd,help}.rs`, `onboarding/text.rs`.
3. **iOS App (`ios/`)**: Swift source strings, `ios/Tools/make-catalog.py`, regenerated `Localizable.xcstrings` & `InfoPlist.xcstrings`, `ios/AskHuman/Resources/WebMarkdown/render.js` (`Not on this Mac` → neutral), and UI tests. Preserve accessibility/internal identifiers (`.macs`, `pair-a-mac`, etc.).
4. **Android App (`android/`)**: `values*/strings.xml`, `values*/secondary_ui.xml`, `RomKeepaliveGuide.kt`, `PhoneEngine*.kt`, synced `WebMarkdown/render.js`, rename Android's `direct` delivery label to `后台 MQTT / Background MQTT` (keep APK flavor unchanged), and update E2E string selectors.
5. **Docs (`docs/`, `README*.md`)**: `docs/wiki/ios-*.md`, `docs/wiki/android-setup*.md`, `docs/wiki/settings*.md`, `docs/public/ios/*.md`, `docs/message-elements.{json,md}`, `README.md`, `README.zh-CN.md`.

### D8. Device Icon Default Fallbacks
- Centralize unknown-computer fallback to **`pc`** across all 4 stacks (preserving real reported Apple hardware icons and user overrides):
  - Rust `src-tauri/src/ios/device_icon.rs`: generic non-Apple Linux laptops map to `pc` instead of `macbook`; keep Apple models, `server`, `cloud`, and WSL2 detection.
  - Desktop `src/lib/deviceIcons.ts` + `DeviceIcon.vue` + `DeviceIconPicker.vue` + remove redundant `fallback="imac"` overrides across Vue views.
  - iOS `AHProtocol/DeviceIcon.swift` (`.pc` default).
  - Android `DeviceIconVector.kt` (`PC` / `Icons.Rounded.Computer` default).

---

## 2. Staged Implementation Milestones & Verification Gates

Each milestone should land as one or more clean Conventional Commits on `feat/cross-platform-interconnect` after its checks pass:

1. **M1 — Core Rust Cross-Platform Bug Fixes & Launch Routing**:
   - D5 P0/P1 fixes (`asset_links.rs`, `pending_launch_matches`, `store.rs`/`pairing.rs`/`ios_cmd.rs`, headless gateway startup wait, `has_display`, `ios_tasks.rs`), plus `agent_start.rs` / `task_launch.rs` single readiness authority.
   - Verify: `cargo test --manifest-path src-tauri/Cargo.toml` + `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings`.
2. **M2 — Linux Terminal / `tmux` Launch + `systemd --user` KeepAlive**:
   - D1 & D2 implementation + unit tests with fake `tmux`/`systemctl`/`loginctl` binaries and Dev Instance isolation tests.
   - Verify: targeted + full Rust test suite & clippy.
3. **M3 — Windows Multi-NIC, Dual-Stack TCP, Cross-Platform mDNS (`bonjour.rs`), and Win/Linux `idle.rs`**:
   - D3 & D4 implementation (`socket2`, `GetAdaptersAddresses`, Win32 `DnsServiceRegister`, Linux Avahi `gio` D-Bus, Windows `GetLastInputInfo`, Linux Mutter/libXss cached non-blocking idle).
   - Verify: full Rust tests & clippy (ensuring cfg-gated modules compile cleanly and pure parsing/logic tests run on macOS).
4. **M4 — CLI Aliases, Platform-Aware `--agent-guide`, Device Icon Defaults, and Desktop/Rust De-Mac-ification**:
   - D6, D7 (Desktop + Rust + CLI + Onboarding), D8 (Rust + Desktop).
   - Verify: `pnpm run typecheck && pnpm test` + `cargo test` + `cargo clippy`.
5. **M5 — iOS, Android, WebMarkdown Sync, and Documentation De-Mac-ification**:
   - D7 & D8 across `ios/`, `android/`, `docs/`, `README*.md`; run `ios/Tools/make-catalog.py`, `scripts/ios-catalog.node-test.mjs`, `scripts/message-elements.node-test.mjs`, `scripts/lint-repo-invariants.mjs`, `cd ios/Packages/AskHumanKit && swift test`, and Android JVM unit tests (`./gradlew test` if Gradle/JDK available).
6. **M6 — Full-Suite Final Verification & Clean Handoff**:
   - Run `node scripts/machine-health.mjs` before cargo/xcode commands; run full `pnpm run typecheck && pnpm test`, `cargo test`, `cargo clippy --all-targets -- -D warnings`, `swift test`, and `scripts/lint-public-hygiene.mjs`.
   - Do not invent hypothetical extra work after M1–M6 pass cleanly — summarize commits, verification evidence, and native Win/Linux test checklist for Supervisor review.

## 3. Native Windows and Linux verification checklist

Use disposable accounts for System startup tests. Use a harmless fixture CLI for launch tests. Record OS, session type, and observed results. Keep pairing secrets and personal paths out of reports.

### Both platforms

- [ ] Run `node scripts/machine-health.mjs` before each native Rust test and Clippy run. In Dev and isolated instances, inspect startup status and save settings. Verify that these instances do not read or change host startup entries, the real keychain, or the default tmux server.
- [ ] With the daemon stopped, use both `channel ios` and `channel mobile` to check `status --json`, `devices`, and `--agent-guide`. Confirm no daemon start or credential prompt. Import a test Broker connection in Direct mode and confirm Broker is selected.
- [ ] In a disposable profile with the keyring unavailable, pair a phone and reconnect after restarting and unlocking the keyring. Confirm the stored fallback key still works. With both stores unwritable, verify pairing fails before acceptance.
- [ ] Pair iOS over Direct. Browse `_askhuman._tcp` from a second device, verify the instance ID, TXT `id` and `v=1`, then stop Direct and confirm removal. Check IPv4 and IPv6 where available. With discovery unavailable, pair by IP and QR.
- [ ] Pair Android and link another computer over Broker. Check the legacy `mac` and current `peer` commands, status JSON, desktop popup replies, and remote task selection. With no usable local terminal, a connected host must remain selectable. Check unknown devices show a PC and explicit Apple icons remain intact.

### Windows

- [ ] Follow the [Windows VM guide](../windows-vm-testing.md) and run `node scripts/windows-smoke.mjs` in an unlocked session. Verify console and interactive RDP show a GUI and Session 0 does not. Check the PowerShell guide and the System Run entry.
- [ ] With Ethernet or Wi-Fi and a VPN active, check the advertised addresses for duplicates, loopback, and inactive adapters. Verify that registration reflects the DNS-SD callback, including when the listener closes during registration.
- [ ] Use a workspace with spaces and mixed slash styles. Verify launch matching, labels, and image attachments with both drive path spellings. Check that paths outside the workspace stay blocked and reserved download names are sanitized.
- [ ] Verify idle time increases without input and resets on a key or mouse action. Confirm the phone notification respects the configured idle threshold.

### Linux

- [ ] Test GNOME Wayland, X11 without Mutter, and headless SSH. Verify the matching clipboard or SSH guidance, idle time and input reset. With no idle source, verify immediate mobile notification. Check Direct with and without Avahi.
- [ ] Start a task on a desktop and again without a reachable display or supported terminal. Verify the workspace, login PATH, and interactive PTY. On System, attach with `tmux attach -t ah-<short-id>`. On Dev and isolated instances, verify the separate `-L` socket.
- [ ] With a user systemd manager, enable keepalive during an active request. Check `systemctl --user is-enabled askhuman-daemon.service`, a fresh supervised start, and session survival across a daemon restart. Compare Settings and `doctor` with linger off and on. Verify no linger change by AskHuman.
- [ ] Start the daemon before graphical login and verify a later GUI launch picks up the imported display. Disable keepalive and verify removal of the daemon unit without disturbing GUI autostart.
- [ ] Without a user manager, check graphical desktop autostart separately. On a headless machine with neither backend, verify Settings and `doctor` report that automatic startup is unavailable and a manually started KeepAlive daemon can still launch tasks.
