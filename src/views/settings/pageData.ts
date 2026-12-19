// What each place of the settings window needs loaded before (or while) it is shown. The loads are
// data, not calls, so which page asks for what is one table that can be read and tested; the
// context runs them (each is guarded by its own state, so asking again is cheap).
import type { AgentId } from "../../lib/types";
import { DEFAULT_LIMITS, limitRoute, type NavLimits, type SettingsRoute } from "./nav";

export type SettingsLoad =
  | { type: "integration-status"; agent?: AgentId }
  | { type: "pi-version" | "codex-version"; background?: true }
  | { type: "general" }
  | { type: "about" }
  | { type: "agent-tasks"; force: boolean };

/**
 * The loads a place needs. A window that must not touch the everyday Agent integration (a Dev
 * Instance) has no Agents page and reads no Agent status: nothing on its pages would show it.
 */
export function pageLoads(route: SettingsRoute, limits: NavLimits = DEFAULT_LIMITS): SettingsLoad[] {
  const shown = limitRoute(route, limits);
  const agentStatus = !limits.everydayIntegrationsReadOnly;
  switch (shown.page) {
    case "overview":
      return [...(agentStatus ? [{ type: "integration-status" } as const] : []), { type: "about" }];
    case "general":
    case "popup":
      return [{ type: "general" }];
    case "agents": {
      if (!shown.child) return [
        { type: "integration-status" },
        { type: "pi-version", background: true },
        { type: "codex-version", background: true },
      ];
      if (shown.child === "behavior") return [{ type: "integration-status" }];
      const loads: SettingsLoad[] = [{ type: "integration-status", agent: shown.child as AgentId }];
      if (shown.child === "pi") loads.push({ type: "pi-version" });
      if (shown.child === "codex") loads.push({ type: "codex-version" });
      return loads;
    }
    case "remote":
      return shown.child === "tasks" && limits.supportsAgentTasks
        ? [{ type: "agent-tasks", force: false }]
        : [];
    case "about":
      return [{ type: "about" }];
    default:
      return [];
  }
}

/**
 * The loads started once `get_settings_fast` has returned: the page being opened, plus the window's own
 * status, which always starts in the background whatever page opens. The sidebar shows the Agents
 * update badge and the app version with its "update available" mark, and the overview is built from
 * the same data.
 */
export function mountLoads(route: SettingsRoute, limits: NavLimits = DEFAULT_LIMITS): SettingsLoad[] {
  const page = pageLoads(route, limits);
  const background: SettingsLoad[] = [];
  if (!limits.everydayIntegrationsReadOnly) background.push({ type: "integration-status" });
  background.push({ type: "about" });
  return [...background.filter(load => !page.some(item => item.type === load.type)), ...page];
}
