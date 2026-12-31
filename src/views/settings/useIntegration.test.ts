import { defineComponent } from "vue";
import { flushPromises, mount } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import * as ipc from "../../lib/ipc";
import type { CollaborationStyleSaved } from "../../lib/types";
import { settings } from "../setup/setup.testkit";
import { createCore } from "./context";
import { modeStatus } from "./integration.testkit";
import { useIntegration } from "./useIntegration";

vi.mock("../../lib/ipc");
vi.mock("tauri-plugin-liquid-glass-api", () => ({ isGlassSupported: vi.fn() }));

describe("per-Agent collaboration settings", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(ipc.agentModeStatus).mockResolvedValue(modeStatus());
    vi.mocked(ipc.collaborationStyleDefaults).mockResolvedValue({ aligned: "a", autonomous: "b" });
    vi.mocked(ipc.mcpCommandPath).mockResolvedValue("/bin/example");
    vi.mocked(ipc.getPrompt).mockResolvedValue("saved prompt");
  });

  function harness() {
    const core = createCore();
    core.config.value = settings().config;
    let integration!: ReturnType<typeof useIntegration>;
    const wrapper = mount(defineComponent({
      setup() {
        integration = useIntegration(core, {
          invalidateAgentReadiness: vi.fn(), ensurePiReadiness: vi.fn(),
          ensureCodexReadiness: vi.fn(),
        });
        return () => null;
      },
    }), { global: { plugins: [i18n] } });
    return { core, integration, wrapper };
  }

  it("omits untouched custom text when switching the default collaboration style", async () => {
    const { core, integration, wrapper } = harness();
    const general = settings({ style: "autonomous" }).config.general;
    vi.mocked(ipc.saveCollaborationStyle).mockResolvedValue({ general, results: [] });
    await integration.saveAgentCollaborationStyle(null, "autonomous", null);
    expect(ipc.saveCollaborationStyle).toHaveBeenCalledWith(null, "autonomous", undefined);
    expect(core.config.value?.general.collaborationStyle).toBe("autonomous");
    wrapper.unmount();
  });

  it("merges out-of-order saves by scope without dropping a sibling preference", async () => {
    const { core, integration, wrapper } = harness();
    let resolveCodex!: (value: CollaborationStyleSaved) => void;
    let resolveCursor!: (value: CollaborationStyleSaved) => void;
    vi.mocked(ipc.saveCollaborationStyle).mockImplementation((agent) => new Promise((resolve) => {
      if (agent === "codex") resolveCodex = resolve;
      else resolveCursor = resolve;
    }));
    const codex = integration.saveAgentCollaborationStyle("codex", "custom", "codex body");
    const cursor = integration.saveAgentCollaborationStyle("cursor", "autonomous", null);
    resolveCursor({ general: { ...settings().config.general, agentCollaborationStyles: { cursor: { style: "autonomous" } } }, results: [] });
    await cursor;
    resolveCodex({ general: { ...settings().config.general, agentCollaborationStyles: { codex: { style: "custom", customText: "codex body" } } }, results: [] });
    await codex;
    expect(core.config.value?.general.agentCollaborationStyles).toEqual({
      codex: { style: "custom", customText: "codex body" }, cursor: { style: "autonomous" },
    });
    expect(ipc.saveSettings).not.toHaveBeenCalled();
    wrapper.unmount();
  });

  it("removes an inherited agent style and accepts later external changes", async () => {
    const { core, integration, wrapper } = harness();
    core.acceptPreferences({ "general.agentCollaborationStyles": { codex: { style: "custom" } } });
    vi.mocked(ipc.saveCollaborationStyle).mockResolvedValue({ general: settings().config.general, results: [] });
    await integration.saveAgentCollaborationStyle("codex", null, null);
    expect(core.config.value?.general.agentCollaborationStyles).toEqual({});
    core.acceptPreferences({ "general.agentCollaborationStyles": { codex: { style: "aligned" } } });
    expect(core.config.value?.general.agentCollaborationStyles?.codex?.style).toBe("aligned");
    wrapper.unmount();
  });

  it("keeps saved configuration after an application failure and retries that Agent", async () => {
    const { core, integration, wrapper } = harness();
    const general = { ...settings().config.general, agentCollaborationStyles: { codex: { style: "custom" as const, customText: "own text" } } };
    vi.mocked(ipc.saveCollaborationStyle)
      .mockResolvedValueOnce({ general, results: [{ agent: "codex", applied: false, error: "write failed" }] })
      .mockResolvedValueOnce({ general, results: [{ agent: "codex", applied: true, error: null }] });
    await integration.saveAgentCollaborationStyle("codex", "custom", "own text");
    expect(core.config.value?.general.agentCollaborationStyles?.codex?.customText).toBe("own text");
    expect(integration.collabResults.value.codex[0].error).toBe("write failed");
    await integration.retryCollaborationStyle("codex");
    expect(ipc.saveCollaborationStyle).toHaveBeenLastCalledWith("codex", "custom", "own text", true);
    expect(integration.collabResults.value.codex[0].error).toBeNull();
    wrapper.unmount();
  });

  it("uses supported transports and the selected Agent in the manual preview", async () => {
    const { integration, wrapper } = harness();
    integration.setPromptAgent("grok");
    await flushPromises();
    expect(integration.promptVariant.value).toBe("mcp");
    expect(ipc.getPrompt).toHaveBeenLastCalledWith("mcp", "grok");
    integration.setPromptAgent("pi");
    await flushPromises();
    expect(integration.promptVariant.value).toBe("cli");
    expect(ipc.getPrompt).toHaveBeenLastCalledWith("cli", "pi");
    wrapper.unmount();
  });
});
