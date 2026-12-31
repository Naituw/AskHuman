import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { ref } from "vue";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import CursorDesktopSettings from "./CursorDesktopSettings.vue";
import { i18n } from "../../i18n";
import type { CursorDesktopWindow } from "../../lib/ipc";

const api = vi.hoisted(() => ({ status: vi.fn(), launch: vi.fn(), persist: vi.fn(), context: vi.fn(), mac: true }));
vi.mock("../../lib/ipc", () => ({ cursorDesktopStatus: api.status, cursorLaunchStatus: api.launch }));
vi.mock("./context", () => ({ useSettingsContext: api.context }));
vi.mock("../../lib/platform", () => ({ get isMac() { return api.mac; } }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

let wrapper: VueWrapper | undefined;

/** What a card says: its text plus what its rows keep behind their "i". */
const shown = (card: VueWrapper) =>
  [card.text(), ...card.findAll("[data-tip]").map((el) => el.attributes("data-tip"))].join("\n");
const config = ref({ cursorDesktop: { suppressBackgroundCompletionFollowUp: false, launchPreference: "terminal", endEscalationsWhileAway: undefined as boolean | undefined } });
const launch = (preference = "terminal", target: string | null = preference) => ({
  preference, target, desktopAvailable: target === "desktop", terminalAvailable: true, integrated: true,
  desktopReason: preference === "desktop" && target !== "desktop" ? "appNotRunning" : null, terminalReason: null,
});
const state = (enabled = false, phase = enabled ? "active" : "disabled") => ({
  supported: true, preferenceEnabled: enabled, enabled, active: phase === "active", phase,
  processes: 0, windows: [],
});
beforeEach(() => {
  api.mac = true;
  api.status.mockReset().mockResolvedValue(state());
  api.launch.mockReset().mockResolvedValue(launch());
  api.persist.mockReset().mockResolvedValue(undefined);
  config.value.cursorDesktop.suppressBackgroundCompletionFollowUp = false;
  config.value.cursorDesktop.launchPreference = "terminal";
  config.value.cursorDesktop.endEscalationsWhileAway = undefined;
  api.context.mockReturnValue({
    config,
    acceptExternalValue: (path: string, value: unknown) => Object.assign(config.value.cursorDesktop, { [path.split(".")[1]]: value }),
    persist: api.persist,
    modes: ref({ cursor: { mode: "mcp" } }),
    modeBusy: ref({ cursor: false }),
  });
  i18n.global.locale.value = "en";
});
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.useRealTimers(); });
async function mountRow() {
  wrapper = mount(CursorDesktopSettings, { global: { plugins: [i18n] } });
  await flushPromises();
  return wrapper;
}

it("defaults off with nothing under the switch, and keeps the global Desktop scope behind the \"i\"", async () => {
  const row = await mountRow();
  expect((row.get("input").element as HTMLInputElement).checked).toBe(false);
  expect(row.find('#cursor-desktop [role="status"]').exists()).toBe(false);
  expect(shown(row)).toContain("all local Cursor Desktop chats");
  expect(shown(row)).toContain("stops /goal from continuing automatically");
  expect(shown(row)).toContain("tasks and follow-ups sent through AskHuman");
  expect(shown(row)).toContain("remove queued shell completion notifications");
  expect(shown(row)).toContain("silently stops remaining native background shell commands, including builds");
  expect(shown(row)).toContain("no follow-up or subagent is pending");
  expect(shown(row)).toContain("Terminal CLI is not covered");
  expect(shown(row)).toContain("experimental");
  expect(shown(row)).toContain("after checks pass");
  expect(api.persist).not.toHaveBeenCalled();
});

it("says behind the \"i\" that taking over long commands may add permission approvals, in both languages", async () => {
  const row = await mountRow();
  expect(shown(row)).toContain("timeout over 10 seconds");
  expect(shown(row)).toContain("AskHuman takes over the wait");
  expect(shown(row)).toContain("outside Run Everything mode it may add permission approvals");
  i18n.global.locale.value = "zh";
  await flushPromises();
  expect(shown(row)).toContain("通过 AskHuman 新建任务或追发消息");
  expect(shown(row)).toContain("/goal 也不会自动继续");
  expect(shown(row)).toContain("撤销还在排队的 Shell 完成通知");
  expect(shown(row)).toContain("静默停止仍在运行的原生后台 Shell 命令，包括未完成的构建");
  expect(shown(row)).toContain("没有待发消息或子 Agent");
  expect(shown(row)).toContain("等待时间超过 10 秒");
  expect(shown(row)).toContain("AskHuman 会接管等待");
  expect(shown(row)).toContain("「Run Everything」以外的权限模式下可能增加权限审批");
});

it("distinguishes saved preference from incomplete runtime coverage", async () => {
  api.status.mockResolvedValue({ ...state(true, "error"), error: "IDE adapter is unavailable" });
  const row = await mountRow();
  expect((row.get("input").element as HTMLInputElement).checked).toBe(true);
  expect(row.get('#cursor-desktop [role="status"]').text()).toBe("Unable to activate in all Cursor Desktop windows");
  expect(row.get('#cursor-desktop [role="alert"]').text()).toContain("IDE adapter is unavailable");
});

it("rolls back an unsuccessful preference save", async () => {
  const row = await mountRow();
  api.persist.mockRejectedValueOnce(new Error("save failed"));
  await row.get("input").setValue(true);
  await flushPromises();
  expect(config.value.cursorDesktop.suppressBackgroundCompletionFollowUp).toBe(false);
  expect(row.get('[role="alert"]').text()).toContain("save failed");
});

it("ignores an older poll after saving and immediately refreshes the new state", async () => {
  const row = await mountRow();
  let finish!: (value: ReturnType<typeof state>) => void;
  api.status.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  window.dispatchEvent(new Event("focus"));
  api.status.mockResolvedValue(state(true));
  await row.get("input").setValue(true);
  await flushPromises();
  finish(state());
  await flushPromises();
  expect(config.value.cursorDesktop.suppressBackgroundCompletionFollowUp).toBe(true);
  expect(row.get('#cursor-desktop [role="status"]').text()).toBe("Active in Cursor Desktop");
});

it("does not offer activation on unsupported platforms", async () => {
  api.mac = false;
  const row = await mountRow();
  expect(row.get("input").attributes("disabled")).toBeDefined();
  expect(row.get('#cursor-desktop [role="status"]').text()).toContain("macOS only");
});

it("clears a restoration error when an automatic retry succeeds after disabling", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  api.status.mockResolvedValue({ ...state(false, "error"), error: "Restoration is pending" });
  const row = await mountRow();
  expect(row.find('[role="alert"]').exists()).toBe(true);
  api.status.mockResolvedValue(state());
  vi.advanceTimersByTime(3000);
  await flushPromises();
  expect(row.find('#cursor-desktop [role="status"]').exists()).toBe(false);
  expect(row.find('#cursor-desktop [role="alert"]').exists()).toBe(false);
});

// --- two guards under one switch (docs/specs/cursor-desktop-background-followup.md §7) ---

const retention = (state: string, error?: string) => ({
  state, error, checks: state === "active" ? 10 : 0, skipped: 0, skippedBubbles: 0, passed: 0,
  lastSkippedAt: 0, recent: [], atRisk: null, atRiskAt: 0,
});
const guarded = (completion: "active" | "error", guard: ReturnType<typeof retention>, id = 1) => ({
  pid: 7, id, phase: completion, surface: "agents", suppressed: 0,
  verified: completion === "active", checks: completion === "active" ? 6 : 0,
  error: completion === "error" ? "Unsupported background completion contract" : undefined, retention: guard,
});
const partial = (...windows: CursorDesktopWindow[]) => ({ ...state(true, "partial"), processes: 1, windows });
const unloadError = "Unsupported conversation unload contract: method is missing";

it("names the running-chat protection when only that guard is missing, and still shows why", async () => {
  api.status.mockResolvedValue(partial(guarded("active", retention("unavailable", unloadError))));
  const row = await mountRow();
  expect(row.get('#cursor-desktop [role="status"]').text()).toBe("Partly active: running-chat protection is not active");
  expect(row.get('#cursor-desktop [role="alert"]').text()).toContain(unloadError);
});

it("names the background-completion guard when only that guard is missing", async () => {
  api.status.mockResolvedValue(partial(guarded("error", retention("active"))));
  const row = await mountRow();
  expect(row.get('#cursor-desktop [role="status"]').text()).toBe("Partly active: background-completion guard is not active");
  expect(row.get('#cursor-desktop [role="alert"]').text()).toContain("Unsupported background completion contract");
});

it("names both guards when different windows each lack one", async () => {
  api.status.mockResolvedValue(partial(
    guarded("active", retention("unavailable", unloadError), 1), guarded("error", retention("active"), 2)));
  const row = await mountRow();
  expect(row.get('#cursor-desktop [role="status"]').text())
    .toBe("Partly active: background-completion guard and running-chat protection are not active");
});

it("words the partly active state in Chinese", async () => {
  i18n.global.locale.value = "zh";
  api.status.mockResolvedValue(partial(guarded("active", retention("unavailable", unloadError))));
  const row = await mountRow();
  expect(row.get('#cursor-desktop [role="status"]').text()).toBe("部分生效：运行中会话保护未生效");
  api.status.mockResolvedValue(partial(
    guarded("active", retention("unavailable", unloadError), 1), guarded("error", retention("active"), 2)));
  window.dispatchEvent(new Event("focus"));
  await flushPromises();
  expect(row.get('#cursor-desktop [role="status"]').text()).toBe("部分生效：后台完成续跑拦截、运行中会话保护未生效");
});

it("does not claim a missing guard it cannot name", async () => {
  api.status.mockResolvedValue(partial(guarded("active", retention("active"))));
  const row = await mountRow();
  expect(row.get('#cursor-desktop [role="status"]').text()).toBe("Checking and connecting to Cursor Desktop…");
  expect(row.find('#cursor-desktop [role="alert"]').exists()).toBe(false);
});

it("accepts a verified native retry window longer than ten minutes", async () => {
  api.status.mockResolvedValue(partial({ ...guarded("error", retention("active")),
    stall: {state:"active",timeoutMs:300000,retryWindowMs:900000},
  }));
  const row = await mountRow();
  expect(row.get('#cursor-desktop [role="status"]').text()).toBe("Partly active: background-completion guard is not active");
});

it("stays fully active, and without a warning, when both guards work or one does not apply", async () => {
  api.status.mockResolvedValue({ ...state(true, "active"), processes: 1, windows: [
    guarded("active", retention("active"), 1),
    { ...guarded("active", retention("notApplicable"), 2), surface: "ide" },
  ] });
  const row = await mountRow();
  expect(row.get('#cursor-desktop [role="status"]').text()).toBe("Active in Cursor Desktop");
  expect(row.find('#cursor-desktop [role="alert"]').exists()).toBe(false);
});

it("describes all four protections under one switch", async () => {
  const row = await mountRow();
  expect(row.findAll('input[type="checkbox"]')).toHaveLength(2);
  expect(row.text()).toContain("Cursor session protection (experimental)");
  expect(shown(row)).toContain("running chat keeps its messages in memory");
  expect(shown(row)).toContain("5 minutes for inbound messages");
  expect(shown(row)).toContain("10-minute window");
  expect(shown(row)).toContain("HTTP/2 streams on separate connections");
  i18n.global.locale.value = "zh";
  await flushPromises();
  expect(row.text()).toContain("Cursor 会话防护（实验）");
  expect(shown(row)).toContain("保留运行中会话的消息");
  expect(shown(row)).toContain("连续停滞重试的窗口延长到 10 分钟");
  expect(shown(row)).toContain("HTTP/2 长流使用独立连接");
});

// --- where new Cursor tasks run (docs/specs/cursor-desktop-task-creation.md §3) ---

it("defaults away reporting off and saves it independently on every platform", async () => {
  api.mac = false;
  const row = await mountRow();
  const toggle = row.get('input[aria-label="End after reporting while away"]');
  expect((toggle.element as HTMLInputElement).checked).toBe(false);
  expect(toggle.attributes("disabled")).toBeUndefined();
  await toggle.setValue(true);
  await flushPromises();
  expect(config.value.cursorDesktop.endEscalationsWhileAway).toBe(true);
  expect(config.value.cursorDesktop.suppressBackgroundCompletionFollowUp).toBe(false);
  expect(api.persist).toHaveBeenCalledTimes(1);
  expect(shown(row)).toContain("Both completion and blocker reports are retained");
  expect(shown(row)).not.toContain("Automatic todos");
});

it("restores the previous away-report preference if saving fails", async () => {
  const row = await mountRow();
  api.persist.mockRejectedValueOnce(new Error("report save failed"));
  await row.get('input[aria-label="End after reporting while away"]').setValue(true);
  await flushPromises();
  expect(config.value.cursorDesktop.endEscalationsWhileAway).toBe(false);
  expect(row.get('[role="alert"]').text()).toContain("report save failed");
});

const launchButtons = (row: VueWrapper) => row.findAll(".segmented button");
const launchStatusText = (row: VueWrapper) => row.get('#cursor-launch [role="status"]').text();

it("shows the terminal as the default route, and says no more while it is what new tasks will use", async () => {
  const row = await mountRow();
  expect(launchButtons(row)).toHaveLength(2);
  expect(launchButtons(row)[0].attributes("aria-pressed")).toBe("true");
  expect(launchButtons(row)[1].attributes("aria-pressed")).toBe("false");
  expect(row.find('#cursor-launch [role="status"]').exists()).toBe(false);
  expect(api.persist).not.toHaveBeenCalled();
});

it("saves the Agents window as the preference and re-reads what that resolves to", async () => {
  const row = await mountRow();
  api.launch.mockResolvedValue(launch("desktop", "terminal"));
  await launchButtons(row)[1].trigger("click");
  await flushPromises();
  expect(api.persist).toHaveBeenCalledTimes(1);
  expect(config.value.cursorDesktop.launchPreference).toBe("desktop");
  expect(launchStatusText(row)).toBe("New tasks will use the CLI (Cursor is not running)");
});

it("says nothing under the choice once the Agents window is what new tasks will use", async () => {
  const row = await mountRow();
  api.launch.mockResolvedValue(launch("desktop"));
  await launchButtons(row)[1].trigger("click");
  await flushPromises();
  expect(launchButtons(row)[1].attributes("aria-pressed")).toBe("true");
  expect(row.find('#cursor-launch [role="status"]').exists()).toBe(false);
});

it("explains why a preferred Agents window is not what will be used", async () => {
  config.value.cursorDesktop.launchPreference = "desktop";
  api.launch.mockResolvedValue(launch("desktop", "terminal"));
  const row = await mountRow();
  // The preference is kept while the fallback and its cause are shown.
  expect(launchButtons(row)[1].attributes("aria-pressed")).toBe("true");
  expect(launchStatusText(row)).toBe("New tasks will use the CLI (Cursor is not running)");
  expect(row.find("button.refresh-runtime").exists()).toBe(true);
});

it("rolls back a preference that could not be saved", async () => {
  const row = await mountRow();
  api.persist.mockRejectedValueOnce(new Error("save failed"));
  await launchButtons(row)[1].trigger("click");
  await flushPromises();
  expect(config.value.cursorDesktop.launchPreference).toBe("terminal");
  const alerts = row.findAll('[role="alert"]');
  expect(alerts[alerts.length - 1].text()).toContain("save failed");
});

it("does not offer the Agents window where it cannot exist", async () => {
  api.mac = false;
  const row = await mountRow();
  expect(launchButtons(row)[1].attributes("disabled")).toBeDefined();
  expect(launchButtons(row)[0].attributes("disabled")).toBeUndefined();
});

it("reconciles a preference changed elsewhere when the window regains focus", async () => {
  const row = await mountRow();
  api.launch.mockResolvedValue(launch("desktop"));
  window.dispatchEvent(new Event("focus"));
  await flushPromises();
  expect(config.value.cursorDesktop.launchPreference).toBe("desktop");
  expect(launchButtons(row)[1].attributes("aria-pressed")).toBe("true");
});
