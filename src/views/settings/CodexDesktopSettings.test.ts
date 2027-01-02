import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { ref } from "vue";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import CodexDesktopSettings from "./CodexDesktopSettings.vue";
import { i18n } from "../../i18n";
const api = vi.hoisted(() => ({ status: vi.fn(), persist: vi.fn(), context: vi.fn(), listeners: new Map<string, () => void>() }));
vi.mock("../../lib/ipc", () => ({ codexLaunchStatus: api.status }));
vi.mock("./context", () => ({ useSettingsContext: api.context }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async (name, callback) => { api.listeners.set(name, callback); return () => api.listeners.delete(name); }) }));
let wrapper: VueWrapper;
const config = ref({codexDesktop: {appPath:"",codexHome:"",launchPreference:"desktop"}});
const status = (preference = "desktop", target: string | null = "desktop") => ({ preference, target, desktopAvailable: target === "desktop", terminalAvailable: true, integrated: true, desktopReason: target === "terminal" && preference === "desktop" ? "appNotDetected" : null, terminalReason: null });
beforeEach(() => {
  api.status.mockReset().mockResolvedValue(status());
  api.persist.mockReset().mockResolvedValue(undefined);
  config.value.codexDesktop.launchPreference = "desktop";
  api.context.mockReturnValue({
    config,
    acceptExternalValue: (path: string, value: unknown) => Object.assign(config.value.codexDesktop, { [path.split(".")[1]]: value }),
    persist: api.persist,
    modes: ref({ codex: { mode: "mcp" } }),
    modeBusy: ref({ codex: false }),
  });
  i18n.global.locale.value = "en";
});
afterEach(() => wrapper?.unmount());
async function mountRow() { wrapper = mount(CodexDesktopSettings, {global:{plugins:[i18n]}}); await flushPromises(); }
it("shows one preference row without connection controls, and no line while the route in use is the one chosen", async () => {
  await mountRow();
  expect(wrapper.findAll("button")).toHaveLength(2);
  expect(wrapper.findAll("input,select,details")).toHaveLength(0);
  expect(wrapper.find('[role="status"]').exists()).toBe(false);
  expect(wrapper.findAll("button")[0].attributes("aria-pressed")).toBe("true");
});
it("reconciles external preference changes on focus and settings events", async () => {
  await mountRow();
  api.status.mockResolvedValue(status("terminal", "terminal"));
  window.dispatchEvent(new Event("focus")); await flushPromises();
  expect(config.value.codexDesktop.launchPreference).toBe("terminal");
  expect(wrapper.findAll("button")[1].attributes("aria-pressed")).toBe("true");
  api.status.mockResolvedValue(status()); api.listeners.get("settings-updated")!(); await flushPromises();
  expect(config.value.codexDesktop.launchPreference).toBe("desktop");
});
it("ignores a stale detection response while saving a new preference", async () => {
  await mountRow();
  let finish!: (value: ReturnType<typeof status>) => void;
  api.status.mockImplementationOnce(() => new Promise(resolve => {finish = resolve;}));
  window.dispatchEvent(new Event("focus"));
  api.status.mockResolvedValue(status("terminal", "terminal"));
  await wrapper.findAll("button")[1].trigger("click"); await flushPromises();
  finish(status()); await flushPromises();
  expect(api.persist).toHaveBeenCalledTimes(1);
  expect(config.value.codexDesktop.launchPreference).toBe("terminal");
  expect(wrapper.findAll("button")[1].attributes("aria-pressed")).toBe("true");
});
it("preserves preference while showing fallback and rolls back a failed save", async () => {
  api.status.mockResolvedValue(status("desktop", "terminal")); await mountRow();
  expect(wrapper.findAll("button")[0].attributes("aria-pressed")).toBe("true");
  expect(wrapper.get('[role="status"]').text()).toContain("CLI");
  api.persist.mockRejectedValueOnce(new Error("save failed"));
  await wrapper.findAll("button")[1].trigger("click"); await flushPromises();
  expect(config.value.codexDesktop.launchPreference).toBe("desktop");
  expect(wrapper.get('[role="alert"]').text()).toContain("save failed");
});

it("shows a fallback cause and refreshes without changing the preference", async () => {
  api.status.mockResolvedValue(status("desktop", "terminal")); await mountRow();
  expect(wrapper.get('[role="status"]').text()).toBe("New tasks will use CLI (Desktop App was not detected)");
  const refresh = () => wrapper.findAll("button").find(b => b.classes().includes("refresh-runtime"))!;
  let finish!: (value: ReturnType<typeof status>) => void;
  api.status.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  await refresh().trigger("click");
  expect(refresh().attributes("disabled")).toBeDefined();
  expect(refresh().text()).toBe("Checking…");
  expect(api.status).toHaveBeenLastCalledWith(true);
  finish(status("desktop", "terminal")); await flushPromises();
  expect(refresh().attributes("disabled")).toBeUndefined();
  expect(wrapper.get('[role="status"]').text()).toContain("Desktop App was not detected");
  api.status.mockResolvedValue(status()); await refresh().trigger("click"); await flushPromises();
  expect(wrapper.find(".refresh-runtime").exists()).toBe(false);
  expect(wrapper.find('[role="status"]').exists()).toBe(false);
  expect(config.value.codexDesktop.launchPreference).toBe("desktop");
  expect(api.persist).not.toHaveBeenCalled();
});

it("shows detection feedback on both preference transitions instead of the previous result", async () => {
  api.status.mockResolvedValue(status("desktop", "terminal")); await mountRow();
  for (const preference of ["terminal", "desktop"] as const) {
    let finish!: (value: ReturnType<typeof status>) => void;
    api.status.mockImplementationOnce(() => new Promise(resolve => {finish = resolve;}));
    await wrapper.findAll("button")[preference === "terminal" ? 1 : 0].trigger("click");
    await flushPromises();
    // While the check runs the previous result is gone, replaced by the pending state.
    expect(wrapper.get('[role="status"]').text()).toBe("Checking…");
    expect(wrapper.find(".refresh-runtime").exists()).toBe(false);
    finish(status(preference, "terminal")); await flushPromises();
    if (preference === "terminal") expect(wrapper.find('[role="status"]').exists()).toBe(false);
    else expect(wrapper.get('[role="status"]').text()).toBe("New tasks will use CLI (Desktop App was not detected)");
  }
});
it("ends detection feedback on failure instead of leaving stale results or an infinite spinner", async () => {
  await mountRow();
  api.status.mockRejectedValueOnce(new Error("unavailable"));
  await wrapper.findAll("button")[1].trigger("click"); await flushPromises();
  // The failure is the error row's to say; the pending state must not be left behind.
  expect(wrapper.find('[role="status"]').exists()).toBe(false);
  expect(wrapper.get('[role="alert"]').text()).toContain("unavailable");
});

it("explains when the installed Desktop App version does not expose local IPC control", async () => {
  api.status.mockResolvedValue({
    preference: "desktop",
    target: "terminal",
    desktopAvailable: false,
    terminalAvailable: true,
    integrated: true,
    desktopReason: "appIpcUnavailable",
    terminalReason: null,
  });
  await mountRow();
  expect(wrapper.get('[role="status"]').text()).toBe(
    "New tasks will use CLI (this Desktop App version does not expose local IPC control)",
  );
  i18n.global.locale.value = "zh";
  await flushPromises();
  expect(wrapper.get('[role="status"]').text()).toBe(
    "新任务将使用 CLI（当前 Desktop App 版本未开放本地 IPC 控制）",
  );
});
