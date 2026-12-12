// @vitest-environment node
// createCore: what the settings window and the setup window share. Here, that a save that went through
// is counted, so the window can tell the person it saved.
import { beforeEach, describe, expect, it, vi } from "vitest";
import { settings } from "../setup/setup.testkit";
import { createCore } from "./context";

const saveSettings = vi.hoisted(() => vi.fn());

vi.mock("tauri-plugin-liquid-glass-api", () => ({ isGlassSupported: vi.fn(async () => false) }));

vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  saveSettings,
}));

beforeEach(() => {
  saveSettings.mockReset();
  saveSettings.mockResolvedValue(undefined);
});

describe("createCore: saving", () => {
  it("counts each save that went through", async () => {
    const core = createCore();
    core.config.value = settings().config;
    expect(core.savedTick.value).toBe(0);

    await core.persist();
    expect(saveSettings).toHaveBeenCalledTimes(1);
    expect(core.savedTick.value).toBe(1);

    await core.persist();
    expect(core.savedTick.value).toBe(2);
  });

  it("does not count a save that failed", async () => {
    const core = createCore();
    core.config.value = settings().config;
    saveSettings.mockRejectedValueOnce(new Error("disk full"));

    await expect(core.persist()).rejects.toThrow("disk full");
    expect(core.savedTick.value).toBe(0);
  });

  it("does not count when there is no config to save", async () => {
    const core = createCore();
    await core.persist();
    expect(saveSettings).not.toHaveBeenCalled();
    expect(core.savedTick.value).toBe(0);
  });

  it("counts a save that only cleared a secret", async () => {
    const core = createCore();
    core.config.value = settings().config;
    core.clearSecret("feishu");
    await vi.waitFor(() => expect(core.savedTick.value).toBe(1));
  });
});
