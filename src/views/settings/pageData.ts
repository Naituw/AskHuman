// What each place of the settings window needs loaded before (or while) it is shown. The loads are
// data, not calls, so which page asks for what is one table that can be read and tested; the
// context runs them (each is guarded by its own state, so asking again is cheap).
import { DEFAULT_LIMITS, limitRoute, type NavLimits, type SettingsRoute } from "./nav";

export type SettingsLoad =
  | { type: "integration-status" }
  | { type: "pi-version" }
  | { type: "codex-version" }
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
    case "agents":
      return [{ type: "integration-status" }, { type: "pi-version" }, { type: "codex-version" }];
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
 * The loads started once `get_settings` has returned: the page being opened, plus the window's own
 * status, which always starts in the background whatever page opens. The sidebar shows the Agents
 * update badge and the app version with its "update available" mark, and the overview is built from
 * the same data.
 */
export function mountLoads(route: SettingsRoute, limits: NavLimits = DEFAULT_LIMITS): SettingsLoad[] {
  const loads: SettingsLoad[] = [];
  const add = (load: SettingsLoad) => {
    if (!loads.some((existing) => existing.type === load.type)) loads.push(load);
  };
  if (!limits.everydayIntegrationsReadOnly) add({ type: "integration-status" });
  add({ type: "about" });
  for (const load of pageLoads(route, limits)) add(load);
  return loads;
}
