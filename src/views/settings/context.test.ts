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
  it("marks only local edits to the window design and ignores echoes during an edit", async () => {
    const core = createCore();
    core.config.value = settings().config;
    expect(core.acceptWindowDesign(false)).toBe(true);
    await core.persist();
    expect(saveSettings.mock.calls[0][2]).not.toContain("general.newWindowDesign");

    core.config.value.general.newWindowDesign = true;
    expect(core.acceptWindowDesign(false)).toBe(false);
    expect(core.config.value.general.newWindowDesign).toBe(true);
    await core.persist();
    expect(saveSettings.mock.calls[1][2]).toContain("general.newWindowDesign");
    await core.persist();
    expect(saveSettings.mock.calls[2][2]).not.toContain("general.newWindowDesign");
  });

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

  it("waits through the final edit and only allows exit when the failed write has been retried", async () => {
    const core = createCore();
    core.config.value = settings().config;
    let finish!: () => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    saveSettings.mockRejectedValueOnce(new Error("disk full"));
    const first = core.persist();
    const last = core.persist();
    const exit = core.flushSettings();
    expect(saveSettings).toHaveBeenCalledTimes(1);
    finish();
    await first;
    await expect(last).rejects.toThrow("disk full");
    expect(await exit).toBe(false);
    expect(core.saveError.value).toContain("disk full");
    await core.persist();
    expect(await core.flushSettings()).toBe(true);
    expect(core.saveError.value).toBe("");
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
