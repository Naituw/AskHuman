// Fixtures shared by the Agent pages' tests: a fully integrated Agent that needs nothing, to which a
// test adds only the one thing it is about.
import type { AgentId, AgentMode, AgentModeStatus } from "../../lib/types";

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
    ...overrides,
  };
}
