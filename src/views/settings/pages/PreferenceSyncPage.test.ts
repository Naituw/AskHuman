import { mount, flushPromises } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import { openPath, preferenceSync } from "../../../lib/ipc";
import {
  labels,
  optionalPreferences,
  preferenceSnapshot,
  refreshPreferences,
  wordingChanges,
} from "../../../lib/preferenceSync";
import type { PreferenceRow } from "../../../lib/preferenceSync";
import type { AppConfig } from "../../../lib/types";
import PreferenceSyncPage from "./PreferenceSyncPage.vue";

vi.mock("../../../lib/ipc", () => ({ preferenceSync: vi.fn(), openPath: vi.fn() }));
vi.mock("../../../lib/platform", () => ({ isMac: true }));
const events = vi.hoisted(() => new Map<string, (event: { payload: string }) => void>());
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, callback: (event: { payload: string }) => void) => {
    events.set(name, callback);
    return () => events.delete(name);
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: async () => "/sample" }));

// jsdom does not implement the native modal API.
HTMLDialogElement.prototype.showModal = function () {
  this.open = true;
};
HTMLDialogElement.prototype.close = function () {
  this.open = false;
};

const key = "cursorDesktop.suppressBackgroundCompletionFollowUp";
const sync = vi.mocked(preferenceSync);

const changed: PreferenceRow = {
  key,
  action: "later",
  saved: true,
  pinned: false,
  pending: false,
  resolves: false,
  reason: "confirm",
  local: true,
  common: null,
  hasBase: false,
  token: "v1",
  defaultValue: false,
  resetImpact: { count: 0, confirm: "background" },
  candidates: [
    {
      effective: false,
      item: { author: "Desktop", at: 1, value: false },
      impact: { confirm: "background", count: 0 },
    },
  ],
};
const connected = { connected: true, profile: "test", alias: "Laptop", optional: [...optionalPreferences] };

async function joinPreview() {
  const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
  await flushPromises();
  await wrapper.get("[data-testid=choose-folder]").trigger("click");
  await flushPromises();
  expect(wrapper.find("dialog[open]").exists()).toBe(true);
  return wrapper;
}

async function openConnected(entry: RegExp) {
  sync
    .mockResolvedValueOnce({ ...connected, canUndo: true, pending: [key] })
    .mockResolvedValueOnce({ ...connected, rows: [{ ...changed, action: "take", pending: true }] });
  const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
  await flushPromises();
  await wrapper.get("[data-testid=advanced-toggle]").trigger("click");
  await wrapper.findAll(".sx-row.is-link").find((row) => entry.test(row.text()))!.trigger("click");
  await flushPromises();
  return { wrapper, sheet: wrapper.get("dialog[open]") };
}

describe("preference sync", () => {
  beforeEach(() => {
    sync.mockReset().mockImplementation(async (req) =>
      req.op === "preview"
        ? {
            connected: false,
            alias: "Laptop",
            folder: "/sample",
            profile: "test",
            optional: [],
            rows: [changed],
          }
        : { connected: req.op === "apply" },
    );
  });
  it("cancels without submitting, with no optional data selected", async () => {
    const wrapper = await joinPreview();
    expect(
      wrapper.findAll(".sx-row.is-link[data-testid=choose-folder], .sx-row.is-link[data-testid=use-icloud]"),
    ).toHaveLength(2);
    expect(wrapper.get("dialog").text()).not.toMatch(/预览差异|Preview|下一步|Next/);
    await wrapper.get("dialog footer button").trigger("click");
    expect(wrapper.find("dialog").exists()).toBe(false);
    expect(sync.mock.calls.map(([r]) => r.op)).toEqual(["status", "preview"]);
    expect(sync.mock.calls[1][0].optional).toEqual([]);
    wrapper.unmount();
  });
  it("previews the iCloud shortcut and rechecks a missing profile without creating one", async () => {
    const view = { connected: false, icloud: true, alias: "Laptop", folder: "/cloud/AskHuman" };
    sync
      .mockResolvedValueOnce({ connected: false })
      .mockResolvedValueOnce(view)
      .mockResolvedValueOnce({ ...view, profile: "existing", devices: ["Studio"] });
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get("[data-testid=use-icloud]").trigger("click");
    await flushPromises();
    expect(wrapper.get("[data-testid=enable-sync]").text()).toMatch(/创建并开启同步|Create & Sync/);
    await wrapper.get("dialog .sx-callout button").trigger("click");
    await flushPromises();
    expect(wrapper.get("dialog header").text()).toContain("Studio");
    expect(wrapper.get("[data-testid=enable-sync]").text()).toMatch(/加入并开启同步|Join & Sync/);
    await wrapper.get("dialog").trigger("cancel");
    expect(wrapper.find("dialog").exists()).toBe(false);
    expect(sync).toHaveBeenCalledTimes(3);
    for (const [request] of sync.mock.calls.slice(1)) {
      expect(request).toMatchObject({ op: "preview", icloud: true, folder: undefined });
    }
    wrapper.unmount();
  });
  it("keeps an incomplete iCloud profile out of the create flow", async () => {
    sync.mockResolvedValueOnce({ connected: false }).mockRejectedValueOnce("icloud-download-pending");
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get("[data-testid=use-icloud]").trigger("click");
    await flushPromises();
    expect(wrapper.get(".sx-callout").text()).toMatch(/iCloud/);
    expect(wrapper.text()).not.toContain("icloud-download-pending");
    expect(wrapper.find("dialog").exists()).toBe(false);
    expect(wrapper.get("[data-testid=choose-folder]").attributes("aria-disabled")).toBeUndefined();
    wrapper.unmount();
  });
  it("shows transfer progress while the device snapshot downloads and then continues to preview", async () => {
    let finish!: () => void;
    sync.mockResolvedValueOnce({ connected: false }).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = () => resolve({ connected: false, icloud: true, profile: "existing", alias: "Laptop" });
        }),
    );
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get("[data-testid=use-icloud]").trigger("click");
    events.get("preference-download")!({ payload: "device" });
    await flushPromises();
    expect(wrapper.get(".sx-callout").text()).toMatch(/设备偏好|device preferences/);
    expect(wrapper.get("[data-testid=use-icloud]").attributes("aria-disabled")).toBe("true");
    finish();
    await flushPromises();
    expect(wrapper.find(".sx-callout").exists()).toBe(false);
    expect(wrapper.get("[data-testid=enable-sync]").text()).toMatch(/加入并开启同步|Join & Sync/);
    wrapper.unmount();
  });
  it("offers Finder for an existing cloud folder without changing the binding", async () => {
    const folder = "/cloud/AskHuman";
    sync.mockResolvedValueOnce({ connected: true, icloud: true, folder });
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get("[data-testid=show-sync-folder]").trigger("click");
    await flushPromises();
    expect(openPath).toHaveBeenCalledWith(folder);
    expect(sync).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });
  it("refreshes scope in the sheet and keeps choices for unchanged rows", async () => {
    const wrapper = await joinPreview();
    await wrapper.get("[data-testid=preference-choice]").setValue("pin");
    await wrapper.get("[data-testid=setup-scope]").trigger("click");
    const toggle = wrapper.get(".sx-group-act button");
    const switches = wrapper.findAll<HTMLInputElement>(".switch input");
    expect(optionalPreferences).toContain("experimental.noteAlert");
    expect(switches).toHaveLength(14);
    await toggle.trigger("click");
    expect(switches.every((s) => s.element.checked)).toBe(true);
    await switches[0].setValue(false);
    await toggle.trigger("click");
    expect(switches.every((s) => s.element.checked)).toBe(true);
    await switches[1].setValue(false);
    await wrapper.get("dialog footer .btn-primary").trigger("click");
    await flushPromises();
    expect(sync.mock.calls.map(([r]) => r.op)).toEqual(["status", "preview", "preview"]);
    expect(wrapper.get<HTMLSelectElement>("[data-testid=preference-choice]").element.value).toBe("pin");
    expect(sync).toHaveBeenLastCalledWith(
      expect.objectContaining({ op: "preview", optional: optionalPreferences.filter((_, i) => i !== 1) }),
    );
    wrapper.unmount();
  });
  it("returns from connected scope edits with populated rows and applies only after review", async () => {
    const preview = {
      ...connected,
      rows: [{ ...changed, action: "same" as const, reason: "", candidates: [] }],
    };
    sync
      .mockResolvedValueOnce(connected)
      .mockResolvedValueOnce(preview)
      .mockResolvedValueOnce({ ...preview, optional: [] })
      .mockResolvedValueOnce({ ...connected, optional: [] });
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get(".sx-row.is-link").trigger("click");
    await flushPromises();
    const sheet = wrapper.get("dialog[open]");
    const primary = () => sheet.get("footer .btn-primary");
    expect(sheet.get("h2").text()).toMatch(/同步范围|Sync scope/);
    await sheet.get(".sx-group-act button").trigger("click");
    expect(sheet.findAll(".switch input:checked")).toHaveLength(0);
    expect(wrapper.get(".sx-row.is-link").text()).toMatch(/自定义|Custom/);
    await primary().trigger("click");
    expect(sheet.get<HTMLInputElement>("input.input").element.value).toBe("Laptop");
    expect(primary().text()).toMatch(/预览差异|Preview/);
    await sheet.get(".sx-row.is-link").trigger("click");
    await sheet.get(".sx-group-act button").trigger("click");
    await sheet.trigger("cancel");
    expect(sheet.get(".sx-row.is-link").text()).toMatch(/默认|Default/);
    await primary().trigger("click");
    await flushPromises();
    expect(primary().text()).toMatch(/下一步|Next/);
    expect(sheet.text()).not.toMatch(/没有需要处理的差异|No differences to review/);
    expect(sheet.text()).toMatch(/停止同步|Stop syncing/);
    expect(sheet.text()).toMatch(/像提问一样提醒留言|Alert me to notes like questions/);
    await sheet.get(".sx-row.is-link").trigger("click");
    expect(sheet.get("h2").text()).toMatch(/相同的偏好|Matching preferences/);
    expect(sheet.text()).not.toMatch(/停止同步|Stop syncing/);
    await sheet.trigger("cancel");
    await primary().trigger("click");
    expect(wrapper.get("dialog[open]").element).toBe(sheet.element);
    expect(sheet.get("h2").text()).toMatch(/确认所选改动|Confirm changes/);
    expect(sheet.text()).toMatch(/停止同步|Stop syncing/);
    expect(primary().text()).toMatch(/应用所选改动|Apply changes/);
    expect(sync.mock.calls.map(([r]) => r.op)).toEqual(["status", "preview", "preview"]);
    expect(sync.mock.calls[2][0].optional).toEqual([]);
    expect(connected.optional).toEqual(optionalPreferences);
    await primary().trigger("click");
    await flushPromises();
    expect(sync).toHaveBeenLastCalledWith(expect.objectContaining({ op: "apply", optional: [], create: false }));
    expect(wrapper.find("dialog").exists()).toBe(false);
    expect(wrapper.get(".sx-row.is-link").text()).toMatch(/默认|Default/);
    wrapper.unmount();
  });
  it("shows a newly included default value in both preview and review", async () => {
    const item = "experimental.noteAlert";
    const initial = { ...connected, optional: [] };
    sync.mockResolvedValueOnce(initial).mockResolvedValueOnce(initial).mockResolvedValueOnce({
      ...initial,
      optional: [item],
      rows: [{ ...changed, key: item, action: "same", reason: "same", saved: false, local: false, candidates: [] }],
    });
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get(".sx-row.is-link").trigger("click");
    await flushPromises();
    const sheet = wrapper.get("dialog[open]");
    await sheet.findAll(".switch input")[optionalPreferences.indexOf(item)].setValue(true);
    await sheet.get("footer .btn-primary").trigger("click");
    await sheet.get("footer .btn-primary").trigger("click");
    await flushPromises();
    expect(sheet.text()).not.toMatch(/没有需要处理的差异|No differences to review/);
    expect(sheet.text()).toMatch(/新增同步|Start syncing/);
    expect(sheet.text()).toMatch(/像提问一样提醒留言|Alert me to notes like questions/);
    await sheet.get("footer .btn-primary").trigger("click");
    expect(sheet.text()).toMatch(/新增同步|Start syncing/);
    expect(sheet.text()).toMatch(/像提问一样提醒留言|Alert me to notes like questions/);
    expect(sync.mock.calls.map(([r]) => r.op)).toEqual(["status", "preview", "preview"]);
    wrapper.unmount();
  });
  it("dismisses connected scope without jumping to an uninitialized comparison or changing the page", async () => {
    const { wrapper, sheet } = await openConnected(/同步范围|Sync scope/);
    await sheet.get(".sx-group-act button").trigger("click");
    await sheet.trigger("cancel");
    expect(wrapper.find("dialog").exists()).toBe(false);
    expect(wrapper.get(".sx-row.is-link").text()).toMatch(/自定义|Custom/);
    expect(wrapper.get("[data-testid=advanced-toggle]").attributes("aria-expanded")).toBe("true");
    expect(sync.mock.calls.map(([r]) => r.op)).toEqual(["status", "preview"]);
    wrapper.unmount();
  });
  it("keeps pending choices and approvals inside the same sheet through review and revalidation", async () => {
    const { wrapper, sheet } = await openConnected(/核对差异|Compare preferences/);
    const primary = () => sheet.get("footer .btn-primary");
    const warning = sheet.get("[data-tip]");
    await warning.trigger("focusin");
    await flushPromises();
    expect(sheet.get(".sx-tip.on").text()).toBe(warning.attributes("data-tip"));
    await primary().trigger("click");
    expect(sheet.find(".sx-tip.on").exists()).toBe(false);
    expect(primary().attributes("disabled")).toBeDefined();
    await sheet.get("footer button").trigger("click");
    expect(sheet.get<HTMLSelectElement>("select").element.value).toBe("take/0");
    await primary().trigger("click");
    await sheet.get(".approval input").setValue(true);
    expect(primary().attributes("disabled")).toBeUndefined();
    expect(sync.mock.calls.map(([r]) => r.op)).toEqual(["status", "preview"]);
    sync.mockResolvedValueOnce({ ...connected, stale: [key] }).mockResolvedValueOnce({ ...connected, rows: [changed] });
    await primary().trigger("click");
    await flushPromises();
    expect(wrapper.get("dialog[open]").element).toBe(sheet.element);
    expect(sheet.get(".sx-callout").text()).toMatch(/请重新核对|Review changed/);
    expect(sheet.get<HTMLSelectElement>("select").element.value).toBe("later");
    await sheet.get("footer button").trigger("click");
    expect(wrapper.find("dialog, .sx-callout").exists()).toBe(false);
    expect(sync.mock.calls.map(([r]) => r.op)).toEqual(["status", "preview", "apply", "preview"]);
    wrapper.unmount();
  });
  it.each(["undo", "restore"] as const)("reviews %s in one modal and waits for explicit approval", async (mode) => {
    const restore = mode === "restore";
    const { wrapper, sheet } = await openConnected(
      restore ? /断开这台电脑|Disconnect this computer/ : /撤销上次接收|Undo last import/,
    );
    if (restore) {
      expect(sheet.get(".btn-danger").text()).toMatch(/断开|Disconnect/);
      expect(sync).toHaveBeenCalledTimes(1);
      await sheet.get(".sx-row.is-link").trigger("click");
      await flushPromises();
    }
    expect(sync).toHaveBeenLastCalledWith(expect.objectContaining({ op: "preview", mode }));
    expect(sheet.find("select").exists()).toBe(false);
    await sheet.get("footer .btn-primary").trigger("click");
    expect(wrapper.get("dialog[open]").element).toBe(sheet.element);
    expect(sheet.text()).toMatch(restore ? /只恢复本机|Restore here/ : /撤销会作为新修改共享|Undo publishes/);
    const apply = sheet.get("footer .btn-primary");
    expect(apply.text()).toMatch(restore ? /恢复并断开|Restore and disconnect/ : /应用所选改动|Apply changes/);
    expect(apply.attributes("disabled")).toBeDefined();
    await sheet.get(".approval input").setValue(true);
    expect(sync).toHaveBeenCalledTimes(2);
    sync.mockResolvedValueOnce({ connected: !restore });
    await apply.trigger("click");
    await flushPromises();
    expect(sync).toHaveBeenLastCalledWith(expect.objectContaining({ op: "apply", mode }));
    expect(wrapper.find("dialog").exists()).toBe(false);
    wrapper.unmount();
  });
  it("keeps the disconnect options and errors in the sheet until cancelled", async () => {
    const { wrapper, sheet } = await openConnected(/断开这台电脑|Disconnect this computer/);
    sync.mockReset().mockRejectedValueOnce("disconnect failed");
    await sheet.get(".btn-danger").trigger("click");
    await flushPromises();
    expect(sync).toHaveBeenCalledWith({ op: "disconnect" });
    expect(sheet.get(".sx-callout").text()).toBe("disconnect failed");
    await sheet.get("footer button").trigger("click");
    expect(wrapper.find("dialog, .sx-callout").exists()).toBe(false);
    wrapper.unmount();
  });
  it("returns from scope with Escape without modifying or publishing the selection", async () => {
    const wrapper = await joinPreview();
    await wrapper.get("[data-testid=setup-scope]").trigger("click");
    await wrapper.get(".sx-group-act button").trigger("click");
    await wrapper.get("dialog").trigger("cancel");
    expect(wrapper.get("[data-testid=setup-scope]").text()).toContain("36");
    expect(sync).toHaveBeenCalledTimes(2);
    wrapper.unmount();
  });
  it("sends no settings until the single explicit create action", async () => {
    sync.mockResolvedValueOnce({ connected: false }).mockResolvedValueOnce({
      connected: false,
      alias: "Mac",
      profile: "",
      icloud: true,
      rows: [],
      folder: "/cloud/AskHuman",
    });
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get("[data-testid=use-icloud]").trigger("click");
    await flushPromises();
    await wrapper.get(".device-name").setValue(" ");
    expect(wrapper.get("[data-testid=enable-sync]").attributes("disabled")).toBeDefined();
    await wrapper.get(".device-name").setValue("Office");
    await wrapper.get("[data-testid=enable-sync]").trigger("click");
    await flushPromises();
    expect(sync.mock.calls.map(([r]) => r.op)).toEqual(["status", "preview", "apply"]);
    expect(sync.mock.calls[2][0]).toMatchObject({ create: true, icloud: true, alias: "Office" });
    expect(wrapper.find("dialog").exists()).toBe(false);
    wrapper.unmount();
  });
  it("requires inline confirmation and resets it on a changed decision", async () => {
    const wrapper = await joinPreview();
    await wrapper.get("[data-testid=preference-choice]").setValue("take/0");
    expect(wrapper.get("[data-testid=enable-sync]").attributes("disabled")).toBeDefined();
    await wrapper.get(".approval input").setValue(true);
    expect(wrapper.get("[data-testid=enable-sync]").attributes("disabled")).toBeUndefined();
    await wrapper.get("[data-testid=preference-choice]").setValue("reset");
    expect(wrapper.get("[data-testid=enable-sync]").attributes("disabled")).toBeDefined();
    await wrapper.get(".approval input").setValue(true);
    await wrapper.get(".btn-primary").trigger("click");
    await flushPromises();
    expect(sync).toHaveBeenLastCalledWith(
      expect.objectContaining({
        op: "apply",
        create: false,
        profile: "test",
        choices: { [key]: expect.objectContaining({ action: "reset", confirm: true, token: "v1" }) },
      }),
    );
    wrapper.unmount();
  });
  it("keeps unsaved typing, secrets and unrelated settings out of a remote refresh", () => {
    const config = {
      general: { theme: "dark", language: "en" },
      channels: { ios: { password: "draft" } },
    } as AppConfig;
    const previous = preferenceSnapshot(config);
    config.general.language = "zh";
    refreshPreferences(config, previous, {
      "general.theme": "light",
      "general.language": "auto",
      "channels.ios.password": "no",
    });
    expect(config.general).toEqual({ theme: "light", language: "zh" });
    expect(config.channels.ios.password).toBe("draft");
    expect(Object.keys(labels)).toHaveLength(51);
  });
  it("shows edits to custom instructions in order", () => {
    expect(
      wordingChanges({ style: "custom", customText: "a\nb\nc" }, { style: "custom", customText: "a\nd\nc" }),
    ).toEqual(["− b", "+ d"]);
  });
});
