import { mount, flushPromises } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import { openPath, preferenceSync } from "../../../lib/ipc";
import { labels, optionalPreferences, preferenceSnapshot, refreshPreferences, wordingChanges } from "../../../lib/preferenceSync";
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

const key = "cursorDesktop.suppressBackgroundCompletionFollowUp";
const sync = vi.mocked(preferenceSync);

async function joinPreview() {
  const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
  await flushPromises();
  await wrapper.get("[data-testid=choose-folder]").trigger("click");
  await flushPromises();
  await wrapper.get(".btn-primary").trigger("click");
  await flushPromises();
  return wrapper;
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
            rows: [
              {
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
              },
            ],
          }
        : { connected: req.op === "apply" },
    );
  });
  it("cancels without submitting, with no optional data selected", async () => {
    const wrapper = await joinPreview();
    await wrapper.get(".sync-actions button").trigger("click");
    expect(sync.mock.calls.map(([r]) => r.op)).toEqual(["status", "preview", "preview"]);
    expect(sync.mock.calls[2][0].optional).toEqual([]);
    wrapper.unmount();
  });
  it("previews the iCloud shortcut and rechecks a missing profile without creating one", async () => {
    const view = { connected: false, icloud: true, alias: "Laptop", folder: "/cloud/AskHuman" };
    sync.mockResolvedValueOnce({ connected: false }).mockResolvedValueOnce(view)
      .mockResolvedValueOnce({ ...view, profile: "existing", devices: ["Studio"] });
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get("[data-testid=use-icloud]").trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain(view.folder);
    await wrapper.get(".sx-row button.btn").trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain("Studio");
    await wrapper.get(".btn-primary").trigger("click");
    await flushPromises();
    await wrapper.get(".sync-actions button").trigger("click");
    expect(sync).toHaveBeenCalledTimes(4);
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
    expect(wrapper.find(".sync-actions").exists()).toBe(false);
    expect(wrapper.get("[data-testid=choose-folder]").attributes("disabled")).toBeUndefined();
    wrapper.unmount();
  });
  it("shows transfer progress while the device snapshot downloads and then continues to preview", async () => {
    let finish!: () => void;
    sync.mockResolvedValueOnce({ connected: false }).mockImplementationOnce(() => new Promise((resolve) => {
      finish = () => resolve({ connected: false, icloud: true, profile: "existing", alias: "Laptop" });
    }));
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get("[data-testid=use-icloud]").trigger("click");
    events.get("preference-download")!({ payload: "device" });
    await flushPromises();
    expect(wrapper.get(".sx-callout").text()).toMatch(/设备偏好|device preferences/);
    expect(wrapper.get("[data-testid=use-icloud]").attributes("disabled")).toBeDefined();
    finish();
    await flushPromises();
    expect(wrapper.find(".sx-callout").exists()).toBe(false);
    expect(wrapper.get(".sync-actions").text()).toMatch(/预览差异|Preview/);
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
  it("selects all optional preferences and allows individual exceptions before choosing a folder", async () => {
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get(".sx-row.is-link").trigger("click");
    const toggle = wrapper.get(".sx-group-act button");
    const switches = wrapper.findAll<HTMLInputElement>(".switch input");
    expect(switches).toHaveLength(13);
    await toggle.trigger("click");
    expect(switches.every((s) => s.element.checked)).toBe(true);
    await switches[0].setValue(false);
    await toggle.trigger("click");
    expect(switches.every((s) => s.element.checked)).toBe(true);
    await switches[1].setValue(false);
    await wrapper.get(".btn-primary").trigger("click");
    expect(sync).toHaveBeenCalledTimes(1);
    await wrapper.get("[data-testid=choose-folder]").trigger("click");
    await flushPromises();
    expect(sync).toHaveBeenLastCalledWith(
      expect.objectContaining({ op: "preview", optional: optionalPreferences.filter((_, i) => i !== 1) }),
    );
    wrapper.unmount();
  });
  it("deselects all on a connected device without applying until review", async () => {
    const connected = { connected: true, alias: "Laptop", optional: [...optionalPreferences] };
    sync.mockResolvedValueOnce(connected).mockResolvedValueOnce(connected);
    const wrapper = mount(PreferenceSyncPage, { global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get(".sx-row.is-link").trigger("click");
    await flushPromises();
    await wrapper.get(".sx-group-act button").trigger("click");
    expect(wrapper.findAll(".switch input:checked")).toHaveLength(0);
    await wrapper.get(".btn-primary").trigger("click");
    await wrapper.get(".btn-primary").trigger("click");
    await flushPromises();
    expect(sync.mock.calls.map(([r]) => r.op)).toEqual(["status", "preview", "preview"]);
    expect(sync.mock.calls[2][0].optional).toEqual([]);
    expect(connected.optional).toEqual(optionalPreferences);
    wrapper.unmount();
  });
  it("requires a separate confirmation in review and resets it on a changed decision", async () => {
    const wrapper = await joinPreview();
    await wrapper.get("[data-testid=preference-choice]").setValue("take/0");
    await wrapper.get(".btn-primary").trigger("click");
    expect(wrapper.get(".btn-primary").attributes("disabled")).toBeDefined();
    await wrapper.get(".approval input").setValue(true);
    await wrapper.get(".sync-actions button").trigger("click");
    await wrapper.get("[data-testid=preference-choice]").setValue("reset");
    await wrapper.get(".btn-primary").trigger("click");
    expect(wrapper.get(".btn-primary").attributes("disabled")).toBeDefined();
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
    expect(Object.keys(labels)).toHaveLength(50);
  });
  it("shows edits to custom instructions in order", () => {
    expect(
      wordingChanges({ style: "custom", customText: "a\nb\nc" }, { style: "custom", customText: "a\nd\nc" }),
    ).toEqual(["− b", "+ d"]);
  });
});
