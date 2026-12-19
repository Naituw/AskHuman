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

  it("preserves an explicit clear queued while a pre-presence save is still in flight", async () => {
    const core = createCore(false);
    core.config.value = settings().config;
    let finish!: () => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    const write = core.persist();
    core.secretsPresent.value.telegramToken = true;
    core.secretsReady.value = true;
    core.clearSecret("telegram");
    finish();
    await write;
    expect(await core.flushSettings()).toBe(true);
    expect(saveSettings.mock.calls[0][1].telegramToken).toEqual({ kind: "unchanged" });
    expect(saveSettings.mock.calls[1][1].telegramToken).toEqual({ kind: "clear" });
    expect(core.secretsPresent.value.telegramToken).toBe(false);
  });

  it("never sends or clears a partial password typed after two pre-presence saves", async () => {
    const core = createCore(false);
    core.config.value = settings().config;
    let finish!: () => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    core.config.value.general.theme = "dark";
    const first = core.persist();
    core.config.value.general.language = "zh";
    const second = core.persist();
    core.secretsReady.value = true;
    core.config.value.channels.ios.password = "partial";
    finish();
    await Promise.all([first, second]);
    expect(saveSettings).toHaveBeenCalledTimes(2);
    for (const [config, actions] of saveSettings.mock.calls) {
      expect(actions.iosBrokerPassword).toEqual({ kind: "unchanged" });
      expect(config.channels.ios.password).toBe("");
    }
    expect(core.config.value.channels.ios.password).toBe("partial");
    core.config.value.channels.ios.password = "complete";
    await core.persist();
    expect(saveSettings.mock.calls[2][1].iosBrokerPassword).toEqual({ kind: "set", value: "complete" });
    expect(core.config.value.channels.ios.password).toBe("");
  });

  it("finalizes only the saved field revisions, even when a draft returns to the same text", async () => {
    const core = createCore();
    core.config.value = settings().config;
    const { telegram, slack } = core.config.value.channels;
    let finish!: () => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    telegram.botToken = "original";
    slack.botToken = "saved";
    const first = core.persist();
    telegram.botToken = "next";
    const second = core.persist();
    telegram.botToken = "newer";
    telegram.botToken = "next";
    finish();
    await Promise.all([first, second]);
    expect(saveSettings.mock.calls[0][1].telegramToken).toEqual({ kind: "set", value: "original" });
    expect(saveSettings.mock.calls[1][1].telegramToken).toEqual({ kind: "set", value: "next" });
    expect(saveSettings.mock.calls[1][1].slackBotToken).toEqual({ kind: "unchanged" });
    expect(telegram.botToken).toBe("next");
    expect(slack.botToken).toBe("");
    expect(core.secretsPresent.value.telegramToken).toBe(true);
  });

  it("preserves a replacement typed while a clear is being saved", async () => {
    const core = createCore();
    core.config.value = settings().config;
    core.secretsPresent.value.telegramToken = true;
    let finish!: () => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    core.clearSecret("telegram");
    core.config.value.channels.telegram.botToken = "replacement";
    finish();
    expect(await core.flushSettings()).toBe(true);
    expect(core.secretsPresent.value.telegramToken).toBe(false);
    expect(core.config.value.channels.telegram.botToken).toBe("replacement");
    await core.persist();
    expect(saveSettings.mock.calls[1][1].telegramToken).toEqual({ kind: "set", value: "replacement" });
  });

  it("keeps a failed revision available for a queued retry and consumes it only once", async () => {
    const core = createCore();
    core.config.value = settings().config;
    core.config.value.channels.slack.appToken = "retry";
    saveSettings.mockRejectedValueOnce(new Error("save failed"));
    const failed = core.persist();
    const retry = core.persist();
    const after = core.persist();
    await expect(failed).rejects.toThrow("save failed");
    await Promise.all([retry, after]);
    expect(saveSettings.mock.calls.map(([, actions]) => actions.slackAppToken)).toEqual([
      { kind: "set", value: "retry" }, { kind: "set", value: "retry" }, { kind: "unchanged" },
    ]);
    expect(core.config.value.channels.slack.appToken).toBe("");
    expect(core.secretsPresent.value.slackAppToken).toBe(true);
  });

  it("counts a save that only cleared a secret", async () => {
    const core = createCore();
    core.config.value = settings().config;
    core.clearSecret("feishu");
    await vi.waitFor(() => expect(core.savedTick.value).toBe(1));
  });
});
