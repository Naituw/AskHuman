// @vitest-environment node
// createCore: what the settings window and the setup window share. Here, that a save that went through
// is counted, so the window can tell the person it saved.
import { beforeEach, describe, expect, it, vi } from "vitest";
import { diffSettingsOps } from "../../lib/configPatch";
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
  it("sends only the changed field and skips clean saves without ticking", async () => {
    const core = createCore();
    core.config.value = settings().config;
    await core.persist();
    expect(saveSettings).not.toHaveBeenCalled();
    expect(core.savedTick.value).toBe(0);
    core.config.value.channels.telegram.chatId = "42";
    await core.persist();
    expect(saveSettings.mock.calls[0][0]).toEqual([{ op: "set", path: "channels.telegram.chatId", value: "42" }]);
    await core.persist();
    expect(saveSettings).toHaveBeenCalledOnce();
    expect(core.savedTick.value).toBe(1);
  });

  it("normalizes omitted defaults and excludes secrets and dedicated settings", () => {
    const before = settings().config;
    const after = settings().config;
    Object.assign(after.channels, { popup: { windowMode: "merged" } });
    Object.assign(after.channels.ios, {
      mode: "broker", directPort: 0, directHost: "", macIcon: "", insecureLocal: false, password: "draft",
    });
    after.agentTasks.launchCommands = {};
    after.channels.telegram.botToken = "draft";
    after.channels.slack.botToken = "draft";
    after.channels.slack.appToken = "draft";
    after.channels.feishu.appSecret = "draft";
    after.channels.dingding.clientSecret = "draft";
    after.general.collaborationStyle = "custom";
    after.general.collaborationStyleCustomText = "text";
    after.general.agentCollaborationStyles = { codex: { style: "aligned" } };
    Object.assign(after, { agentCollaboration: { enabled: false }, sessionTitle: { enabled: false } });
    expect(diffSettingsOps(before, after, new Set())).toEqual([]);
    expect(diffSettingsOps(after, before, new Set())).toEqual([]);
    after.channels.ios.mode = "direct";
    after.experimental.inboxRaiseOnAsk = true;
    after.permissions = { codexRelaxedShell: true };
    expect(diffSettingsOps(before, after, new Set())).toEqual([
      { op: "set", path: "channels.ios.mode", value: "direct" },
      { op: "set", path: "experimental.inboxRaiseOnAsk", value: true },
      { op: "set", path: "permissions.codexRelaxedShell", value: true },
    ]);
  });

  it("protects a second toggle back to the baseline from an in-flight echo", async () => {
    const core = createCore();
    core.config.value = settings().config;
    const general = core.config.value.general;
    let finish!: () => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    general.newWindowDesign = false;
    const first = core.persist();
    general.newWindowDesign = true;
    const second = core.persist();
    expect(core.acceptWindowDesign(false)).toBe(false);
    expect(general.newWindowDesign).toBe(true);
    core.acceptPreferences({ "general.theme": "dark" });
    finish();
    await Promise.all([first, second]);
    expect(saveSettings.mock.calls.map(([ops]) => ops)).toEqual([
      [{ op: "set", path: "general.newWindowDesign", value: false }],
      [{ op: "set", path: "general.newWindowDesign", value: true }],
    ]);
    expect(core.acceptWindowDesign(false)).toBe(true);
    await core.persist();
    expect(saveSettings).toHaveBeenCalledTimes(2);
  });

  it("rebases accepted preferences and launcher status without overwriting drafts or secrets", async () => {
    const core = createCore();
    core.config.value = settings().config;
    const draft = core.config.value;
    draft.general.language = "zh";
    core.acceptPreferences({
      "general.theme": "dark", "general.language": "auto", "channels.ios.password": "ignored",
    });
    core.acceptExternalValue("cursorDesktop.launchPreference", "desktop");
    expect(draft.general).toMatchObject({ theme: "dark", language: "zh" });
    expect(draft.channels.ios.password).toBe("");
    expect(draft.cursorDesktop?.launchPreference).toBe("desktop");
    await core.persist();
    expect(saveSettings.mock.calls[0][0]).toEqual([{ op: "set", path: "general.language", value: "zh" }]);
    core.config.value = settings().config;
    await core.persist();
    expect(saveSettings).toHaveBeenCalledOnce();
  });

  it("can remove an override even if its effective default is absent from both snapshots", async () => {
    const core = createCore();
    core.config.value = settings().config;
    await core.unsetPath("channels.popup.windowMode");
    await core.persist();
    expect(saveSettings).toHaveBeenCalledOnce();
    expect(saveSettings.mock.calls[0][0]).toEqual([{ op: "remove", path: "channels.popup.windowMode" }]);
  });

  it("retries an explicit removal and consumes it once after success", async () => {
    const core = createCore();
    const draft = settings().config;
    Object.assign(draft.channels, { popup: { windowMode: "independent" } });
    core.config.value = draft;
    core.config.value.channels.popup.windowMode = "merged";
    saveSettings.mockRejectedValueOnce(new Error("disk full"));
    await expect(core.unsetPath("channels.popup.windowMode")).rejects.toThrow("disk full");
    await core.persist();
    await core.persist();
    expect(saveSettings.mock.calls.map(([ops]) => ops)).toEqual([
      [{ op: "remove", path: "channels.popup.windowMode" }],
      [{ op: "remove", path: "channels.popup.windowMode" }],
    ]);
  });

  it("tracks launch commands per agent through add, change, deletion and an omitted map", async () => {
    const core = createCore();
    core.config.value = settings().config;
    const tasks = core.config.value.agentTasks;
    tasks.launchCommands = { codex: "one", claude: "two" };
    await core.persist();
    tasks.launchCommands.codex = "three";
    delete tasks.launchCommands.claude;
    await core.persist();
    tasks.launchCommands = undefined;
    await core.persist();
    tasks.launchCommands = {};
    await core.persist();
    expect(saveSettings.mock.calls.map(([ops]) => ops)).toEqual([
      [
        { op: "set", path: "agentTasks.launchCommands.codex", value: "one" },
        { op: "set", path: "agentTasks.launchCommands.claude", value: "two" },
      ],
      [
        { op: "set", path: "agentTasks.launchCommands.codex", value: "three" },
        { op: "remove", path: "agentTasks.launchCommands.claude" },
      ],
      [{ op: "remove", path: "agentTasks.launchCommands.codex" }],
    ]);
  });

  it("snapshots quick replies atomically and distinguishes empty from inherited", async () => {
    const core = createCore();
    core.config.value = settings().config;
    const general = core.config.value.general;
    core.acceptPreferences({ "general.quickReplies": ["a"] });
    general.quickReplies!.push("b");
    const saving = core.persist();
    general.quickReplies!.pop();
    await saving;
    await core.persist();
    general.quickReplies = ["a"];
    await core.persist();
    general.quickReplies = [];
    await core.persist();
    general.quickReplies = null;
    await core.persist();
    await core.persist();
    expect(saveSettings.mock.calls.map(([ops]) => ops)).toEqual([
      [{ op: "set", path: "general.quickReplies", value: ["a", "b"] }],
      [{ op: "set", path: "general.quickReplies", value: ["a"] }],
      [{ op: "set", path: "general.quickReplies", value: [] }],
      [{ op: "remove", path: "general.quickReplies" }],
    ]);
  });

  it("saves a strict password clear with the imported broker in one call", async () => {
    const core = createCore();
    core.config.value = settings().config;
    core.config.value.channels.ios.host = "broker.example.invalid";
    await core.clearSecret("iosBroker", { strict: true });
    expect(saveSettings).toHaveBeenCalledWith(
      [{ op: "set", path: "channels.ios.host", value: "broker.example.invalid" }],
      expect.objectContaining({ iosBrokerPassword: { kind: "clear", strict: true } }),
    );
  });

  it("drops a failed forced broker host when the user restores the baseline", async () => {
    const core = createCore();
    const original = "broker-a.example.invalid";
    core.config.value = settings({ iosHost: original }).config;
    core.config.value.channels.ios.host = "broker-b.example.invalid";
    saveSettings.mockRejectedValueOnce(new Error("keychain locked"));
    await expect(core.clearSecret("iosBroker", {
      strict: true, forcePaths: ["channels.ios.host"],
    })).rejects.toThrow("keychain locked");

    core.config.value.channels.ios.host = original;
    await core.persist();
    expect(saveSettings.mock.calls.map(([ops]) => ops)).toEqual([
      [{ op: "set", path: "channels.ios.host", value: "broker-b.example.invalid" }],
      [],
    ]);
  });

  it("keeps a failed forced broker host paired with its queued credential even after restoring baseline", async () => {
    const core = createCore();
    const original = "broker-a.example.invalid";
    core.config.value = settings({ iosHost: original }).config;
    let rejectFirst!: (error: Error) => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>((_, reject) => { rejectFirst = reject; }));

    core.config.value.channels.ios.host = "broker-b.example.invalid";
    core.config.value.channels.ios.password = "pw-b";
    const first = core.persistWith({ forcePaths: ["channels.ios.host"] });
    core.config.value.general.language = "zh";
    const second = core.persist();
    core.config.value.channels.ios.host = original;
    const third = core.persist();

    rejectFirst(new Error("transient"));
    await expect(first).rejects.toThrow("transient");
    await Promise.all([second, third]);
    expect(saveSettings.mock.calls.map(([ops, actions]) => [ops, actions.iosBrokerPassword])).toEqual([
      [
        [{ op: "set", path: "channels.ios.host", value: "broker-b.example.invalid" }],
        { kind: "set", value: "pw-b" },
      ],
      [
        [
          { op: "set", path: "channels.ios.host", value: "broker-b.example.invalid" },
          { op: "set", path: "general.language", value: "zh" },
        ],
        { kind: "set", value: "pw-b" },
      ],
      [
        [{ op: "set", path: "channels.ios.host", value: original }],
        { kind: "unchanged" },
      ],
    ]);
  });

  it.each(["set", "clear"])("forces the complete unchanged broker on password %s and retry", async kind => {
    const core = createCore();
    const draft = settings().config;
    const broker = {
      host: "broker.example.invalid", port: 8883, wsPort: 8084, username: "member", relayUrl: "",
    };
    Object.assign(draft.channels.ios, broker);
    core.config.value = draft;
    const ops = Object.entries({ mode: "broker", ...broker }).map(([key, value]) => ({
      op: "set", path: `channels.ios.${key}`, value,
    }));
    const forcePaths = ops.map(op => op.path);
    const action = kind === "set" ? { kind, value: "sample" } : { kind, strict: true };
    saveSettings.mockRejectedValueOnce(new Error("keychain locked"));
    core.config.value.channels.ios.password = kind === "set" ? "sample" : "";
    const save = kind === "set"
      ? core.persistWith({ forcePaths })
      : core.clearSecret("iosBroker", { strict: true, forcePaths });
    await expect(save).rejects.toThrow("keychain locked");
    await core.persist();
    await core.persist();
    expect(saveSettings.mock.calls.map(([ops, actions]) => [ops, actions.iosBrokerPassword])).toEqual([
      [ops, action], [ops, action],
    ]);
  });

  it("keeps a queued broker import together with its strict password clear, including on retry", async () => {
    const core = createCore();
    core.config.value = settings({ iosHost: "old.example.invalid", iosUsername: "old" }).config;
    core.secretsPresent.value.iosBrokerPassword = true;
    let finish!: () => void;
    saveSettings
      .mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }))
      .mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new Error("clear failed"));
    const { general, channels } = core.config.value;
    general.theme = "dark";
    const first = core.persist();
    general.language = "zh";
    const second = core.persist();
    Object.assign(channels.ios, { host: "new.example.invalid", username: "new" });
    const imported = core.clearSecret("iosBroker", { strict: true });
    finish();
    await Promise.all([first, second]);
    await expect(imported).rejects.toThrow("clear failed");
    expect(core.secretsPresent.value.iosBrokerPassword).toBe(true);
    await core.persist();
    const brokerOps = [
      { op: "set", path: "channels.ios.host", value: "new.example.invalid" },
      { op: "set", path: "channels.ios.username", value: "new" },
    ];
    expect(saveSettings.mock.calls.map(([ops, actions]) => [ops, actions.iosBrokerPassword])).toEqual([
      [[{ op: "set", path: "general.theme", value: "dark" }], { kind: "unchanged" }],
      [[{ op: "set", path: "general.language", value: "zh" }], { kind: "unchanged" }],
      [brokerOps, { kind: "clear", strict: true }],
      [brokerOps, { kind: "clear", strict: true }],
    ]);
    expect(core.secretsPresent.value.iosBrokerPassword).toBe(false);
  });

  it("protects queued toggles while rebasing clean external values across unrelated writes", async () => {
    const core = createCore();
    core.config.value = settings().config;
    const general = core.config.value.general;
    let finish!: () => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    general.theme = "dark";
    const first = core.persist();
    general.newWindowDesign = false;
    const second = core.persist();
    general.newWindowDesign = true;
    const third = core.persist();
    expect(core.acceptWindowDesign(false)).toBe(false);
    expect(core.acceptExternalValue("general.language", "zh")).toBe(true);
    finish();
    await Promise.all([first, second, third]);
    await core.persist();
    expect(general).toMatchObject({ language: "zh", newWindowDesign: true });
    expect(saveSettings.mock.calls.map(([ops]) => ops)).toEqual([
      [{ op: "set", path: "general.theme", value: "dark" }],
      [{ op: "set", path: "general.newWindowDesign", value: false }],
      [{ op: "set", path: "general.newWindowDesign", value: true }],
    ]);
    expect(core.acceptWindowDesign(false)).toBe(true);
  });

  it("skips a queued return to the saved value after the first write fails", async () => {
    const core = createCore();
    core.config.value = settings().config;
    saveSettings.mockRejectedValueOnce(new Error("disk full"));
    core.config.value.general.theme = "dark";
    const failed = core.persist();
    core.config.value.general.theme = "light";
    const reverted = core.persist();
    await expect(failed).rejects.toThrow("disk full");
    await reverted;
    expect(saveSettings).toHaveBeenCalledOnce();
    expect(core.savedTick.value).toBe(0);
    expect(core.acceptExternalValue("general.theme", "dark")).toBe(true);
  });

  it("waits through the final edit and only allows exit when the failed write has been retried", async () => {
    const core = createCore();
    core.config.value = settings().config;
    let finish!: () => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    saveSettings.mockRejectedValueOnce(new Error("disk full"));
    core.config.value.general.language = "zh";
    const first = core.persist();
    core.config.value.general.theme = "dark";
    const last = core.persist();
    const exit = core.flushSettings();
    expect(saveSettings).toHaveBeenCalledTimes(1);
    finish();
    await first;
    await expect(last).rejects.toThrow("disk full");
    expect(await exit).toBe(false);
    expect(core.saveError.value).toContain("disk full");
    await core.persist();
    expect(saveSettings.mock.calls[2][0]).toEqual([{ op: "set", path: "general.theme", value: "dark" }]);
    expect(await core.flushSettings()).toBe(true);
    expect(core.saveError.value).toBe("");
  });

  it("does not count a save that failed", async () => {
    const core = createCore();
    core.config.value = settings().config;
    saveSettings.mockRejectedValueOnce(new Error("disk full"));
    core.config.value.general.theme = "dark";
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
    core.config.value.general.theme = "dark";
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
    for (const [ops, actions] of saveSettings.mock.calls) {
      expect(actions.iosBrokerPassword).toEqual({ kind: "unchanged" });
      expect(ops).not.toContainEqual(expect.objectContaining({ path: "channels.ios.password" }));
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
      { kind: "set", value: "retry" }, { kind: "set", value: "retry" },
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

  it("carries failed broker fields forward alongside a queued strict clear", async () => {
    const core = createCore();
    core.config.value = settings().config;
    core.secretsPresent.value.iosBrokerPassword = true;
    let rejectFirst!: (error: Error) => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>((_, reject) => { rejectFirst = reject; }));
    core.config.value.channels.ios.host = "next.example.invalid";
    core.config.value.channels.ios.username = "next-user";
    const failedImport = core.clearSecret("iosBroker", { strict: true })!;
    core.config.value.general.language = "zh";
    const queuedLanguage = core.persist();
    rejectFirst(new Error("keychain locked"));
    await expect(failedImport).rejects.toThrow("keychain locked");
    await queuedLanguage;
    expect(saveSettings).toHaveBeenCalledTimes(2);
    expect(saveSettings.mock.calls[1][0]).toEqual([
      { op: "set", path: "channels.ios.host", value: "next.example.invalid" },
      { op: "set", path: "channels.ios.username", value: "next-user" },
      { op: "set", path: "general.language", value: "zh" },
    ]);
    expect(saveSettings.mock.calls[1][1].iosBrokerPassword).toEqual({ kind: "clear", strict: true });
    expect(await core.flushSettings()).toBe(true);
  });

  it("keeps strict-clear intent if a user types and erases a password after clear fails", async () => {
    const core = createCore();
    core.config.value = settings().config;
    core.secretsPresent.value.iosBrokerPassword = true;
    saveSettings.mockRejectedValueOnce(new Error("keychain locked"));
    core.config.value.channels.ios.host = "next.example.invalid";
    await expect(core.clearSecret("iosBroker", { strict: true })).rejects.toThrow("keychain locked");
    core.config.value.channels.ios.password = "temp";
    core.config.value.channels.ios.password = "";
    core.config.value.general.language = "zh";
    await core.persist();
    expect(saveSettings).toHaveBeenCalledTimes(2);
    expect(saveSettings.mock.calls[1][0]).toEqual([
      { op: "set", path: "general.language", value: "zh" },
      { op: "set", path: "channels.ios.host", value: "next.example.invalid" },
    ]);
    expect(saveSettings.mock.calls[1][1].iosBrokerPassword).toEqual({ kind: "clear", strict: true });
  });

  it("keeps a failed credential-bearing import bound to its host even with a third queued host correction", async () => {
    const core = createCore();
    core.config.value = settings().config;
    let rejectFirst!: (error: Error) => void;
    saveSettings.mockImplementationOnce(() => new Promise<void>((_, reject) => { rejectFirst = reject; }));
    core.config.value.channels.ios.host = "broker-b.example.invalid";
    core.config.value.channels.ios.password = "pw-b";
    const first = core.persist();
    core.config.value.channels.ios.macName = "Studio";
    const second = core.persist();
    core.config.value.channels.ios.host = "broker-c.example.invalid";
    const third = core.persist();
    rejectFirst(new Error("transient"));
    await expect(first).rejects.toThrow("transient");
    await Promise.all([second, third]);
    expect(saveSettings).toHaveBeenCalledTimes(3);
    expect(saveSettings.mock.calls[1][0]).toEqual([
      { op: "set", path: "channels.ios.host", value: "broker-b.example.invalid" },
      { op: "set", path: "channels.ios.macName", value: "Studio" },
    ]);
    expect(saveSettings.mock.calls[1][1].iosBrokerPassword).toEqual({ kind: "set", value: "pw-b" });
    expect(saveSettings.mock.calls[2][0]).toEqual([
      { op: "set", path: "channels.ios.host", value: "broker-c.example.invalid" },
    ]);
    expect(saveSettings.mock.calls[2][1].iosBrokerPassword).toEqual({ kind: "unchanged" });
  });

  it("does not replay a failed edit after a component rolls the draft back to baseline", async () => {
    const core = createCore();
    core.config.value = {
      ...settings().config,
      codexDesktop: { appPath: "", codexHome: "", launchPreference: "desktop" },
    };
    const codex = core.config.value.codexDesktop!;
    const prev = codex.launchPreference;
    saveSettings.mockRejectedValueOnce(new Error("rejected"));
    codex.launchPreference = "terminal";
    await expect(core.persist()).rejects.toThrow("rejected");
    codex.launchPreference = prev;
    core.config.value.general.language = "zh";
    await core.persist();
    expect(saveSettings).toHaveBeenCalledTimes(2);
    expect(saveSettings.mock.calls[1][0]).toEqual([
      { op: "set", path: "general.language", value: "zh" },
    ]);
    expect(await core.flushSettings()).toBe(true);
  });

  it("does not downgrade a failed strict secret clear when followed by a plain clear", async () => {
    const core = createCore();
    core.config.value = settings().config;
    core.secretsPresent.value.iosBrokerPassword = true;
    saveSettings.mockRejectedValueOnce(new Error("keychain locked"));
    await expect(core.clearSecret("iosBroker", { strict: true })).rejects.toThrow("keychain locked");
    await core.clearSecret("iosBroker");
    expect(saveSettings.mock.calls.map(([, actions]) => actions.iosBrokerPassword)).toEqual([
      { kind: "clear", strict: true },
      { kind: "clear", strict: true },
    ]);
    expect(core.secretsPresent.value.iosBrokerPassword).toBe(false);
    expect(await core.flushSettings()).toBe(true);
  });

  it("keeps saveError when an earlier secret-only write fails before a different-scope write succeeds", async () => {
    const core = createCore();
    core.config.value = settings().config;
    core.secretsPresent.value.telegramToken = true;
    let rejectFirst!: (error: Error) => void;
    saveSettings
      .mockImplementationOnce(() => new Promise<void>((_, reject) => { rejectFirst = reject; }))
      .mockResolvedValueOnce(undefined)
      .mockResolvedValueOnce(undefined);
    const failedSecret = core.clearSecret("telegram", { scope: ["channels.telegram."] })!;
    core.config.value.channels.slack.enabled = true;
    const otherScope = core.persistWith({ scope: ["channels.slack."] });
    rejectFirst(new Error("keychain locked"));
    await expect(failedSecret).rejects.toThrow("keychain locked");
    await otherScope;
    expect(core.saveError.value).toContain("keychain locked");
    expect(await core.flushSettings()).toBe(false);
    await core.persistWith({ scope: ["channels.telegram."] });
    expect(saveSettings.mock.calls[2][1].telegramToken).toEqual({ kind: "clear" });
    expect(core.saveError.value).toBe("");
    expect(await core.flushSettings()).toBe(true);
  });
});
