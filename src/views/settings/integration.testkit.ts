// Fixtures shared by the Agent pages' tests: a fully integrated Agent that needs nothing, to which a
// test adds only the one thing it is about.
import { ref } from "vue";
import { vi } from "vitest";
import type {
  AgentId,
  AgentMode,
  AgentModeStatus,
  CollaborationStyleApplyResult,
  SessionTitleConfig,
} from "../../lib/types";

/** What `useIntegration` knows about each Agent (its `AGENTS`), for the pages that list or show them. */
export interface AgentDefinition {
  id: AgentId;
  title: string;
  hasTimeoutHook: boolean;
  hasCli: boolean;
  hasMcp: boolean;
  instructionKind: "rule" | "skill" | "hook";
  recommended: AgentMode;
}

export const AGENT_DEFINITIONS: AgentDefinition[] = [
  { id: "cursor", title: "Cursor", hasTimeoutHook: true, hasCli: true, hasMcp: true, instructionKind: "rule", recommended: "cli" },
  { id: "claude", title: "Claude Code", hasTimeoutHook: true, hasCli: true, hasMcp: true, instructionKind: "rule", recommended: "cli" },
  { id: "codex", title: "Codex", hasTimeoutHook: false, hasCli: true, hasMcp: true, instructionKind: "hook", recommended: "mcp" },
  { id: "grok", title: "Grok", hasTimeoutHook: false, hasCli: false, hasMcp: true, instructionKind: "skill", recommended: "mcp" },
  { id: "antigravity", title: "Antigravity", hasTimeoutHook: false, hasCli: true, hasMcp: true, instructionKind: "rule", recommended: "mcp" },
  { id: "pi", title: "Pi", hasTimeoutHook: true, hasCli: true, hasMcp: false, instructionKind: "rule", recommended: "cli" },
];

export function modeStatus(overrides: Partial<AgentModeStatus> = {}): AgentModeStatus {
  return {
    mode: "cli",
    needsUpdate: false,
    ruleNeedsUpdate: false,
    hookNeedsUpdate: false,
    mcpNeedsUpdate: false,
    rulePath: "~/.cursor/rules/askhuman.mdc",
    ruleInstalled: true,
    timeoutHookSupported: true,
    timeoutHookInstalled: true,
    timeoutHookNeedsUpdate: false,
    recoveryHookInstalled: false,
    permission: {
      supported: false,
      unsupportedReason: "native_permission_request_unsupported",
      enabled: false,
      configured: false,
      outdated: false,
      needsUpdate: false,
      knownBlockedReason: null,
      otherHandlersDetected: false,
    },
    permissionNeedsUpdate: false,
    lifecycle: {
      enabled: true,
      preferenceConfigured: true,
      installed: true,
      outdated: false,
      supported: true,
      needsUpdate: false,
      cleanupRequired: false,
    },
    stop: {
      supported: true,
      enabled: true,
      installed: true,
      outdated: false,
      otherHandlersDetected: false,
    },
    delegated: { supported: false, enabled: false },
    askQuestion: {
      supported: false,
      enabled: false,
      installed: false,
      outdated: false,
    },
    mcpSupported: true,
    mcpConfigPath: "~/.cursor/mcp.json",
    mcpConfigInstalled: false,
    runtimeArtifactKind: "hook",
    agentVersion: null,
    minimumVersion: null,
    versionSupported: true,
    hostPluginDisabled: false,
    mcpGrant: null,
    profiles: [],
    discoveredProfiles: [],
    titleNative: "live",
    ...overrides,
  };
}

/** The session title settings with everything on, to which a test changes only what it is about. */
export function sessionTitleSettings(overrides: Partial<SessionTitleConfig> = {}): SessionTitleConfig {
  return {
    enabled: true,
    perAgent: { cursor: true, claude: true, codex: true, grok: true, pi: true, antigravity: true, dsh: true },
    syncTerminal: true,
    syncNative: true,
    recordHistory: true,
    ...overrides,
  };
}

/** What the settings context offers the session title card and the Agent pages' title row. */
export function sessionTitleContext(
  overrides: Partial<SessionTitleConfig> = {},
  state: { busy?: boolean; error?: string | null; message?: string; results?: CollaborationStyleApplyResult[] } = {},
) {
  return {
    sessionTitle: ref(sessionTitleSettings(overrides)),
    sessionTitleBusy: ref(state.busy ?? false),
    sessionTitleError: ref<string | null>(state.error ?? null),
    sessionTitleMessage: ref(state.message ?? ""),
    sessionTitleResults: ref<CollaborationStyleApplyResult[]>(state.results ?? []),
    saveSessionTitle: vi.fn(),
    retrySessionTitle: vi.fn(),
    clearSessionTitles: vi.fn(async () => 0),
  };
}
