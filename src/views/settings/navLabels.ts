// How the places of the settings window present themselves: the name in the sidebar and the page head,
// the tile (an icon on a colour, or a brand badge), and the trail ("Agents › Claude Code"). Kept apart
// from the route model (nav.ts) so that stays free of the UI, and from the components so the sidebar,
// the page heads, the search and the overview all say the same thing.
import type { AgentId } from "../../lib/types";
import { isPage, type Page, type SettingsRoute } from "./nav";
import type { IconName } from "./shell/icons";

export type Translate = (key: string, params?: Record<string, unknown>) => string;

export type TileTone = "slate" | "gray" | "blue" | "indigo" | "purple" | "green" | "pink";

export const AGENT_TITLES: Readonly<Record<AgentId, string>> = {
  cursor: "Cursor",
  claude: "Claude Code",
  codex: "Codex",
  grok: "Grok",
  antigravity: "Antigravity",
  pi: "Pi",
  dsh: "DeepSeek Harness",
};

/** The tile a page wears in the sidebar and in search results. */
export const PAGE_TILES: Readonly<Record<Page, { icon: IconName; tone: TileTone }>> = {
  overview: { icon: "overview", tone: "slate" },
  general: { icon: "general", tone: "gray" },
  popup: { icon: "popup", tone: "blue" },
  away: { icon: "away", tone: "indigo" },
  agents: { icon: "agents", tone: "purple" },
  remote: { icon: "remote", tone: "green" },
  about: { icon: "about", tone: "indigo" },
};

/** The i18n key of a page's name. */
export function pageLabelKey(page: Page): string {
  return `settings.ui.nav.${page}`;
}

// A sub-page's brand badge has the id of the sub-page itself.

const CHILD_LABEL_KEYS: Readonly<Record<string, string>> = {
  "preference-sync": "settings.preferenceSync",
  "todo-sync": "settings.experimental.todoSync.title",
  behavior: "settings.ui.nav.behavior",
  ios: "settings.ui.nav.ios",
  feishu: "settings.channels.feishuTitle",
  telegram: "settings.channels.telegramTitle",
  dingding: "settings.channels.dingtalkTitle",
  slack: "settings.channels.slackTitle",
  tasks: "settings.ui.nav.tasks",
};

/** The short name of a place, as the sidebar writes it. */
export function routeLabel(route: SettingsRoute, t: Translate): string {
  if (!isPage(route.page)) return "";
  if (route.child === "") return t(pageLabelKey(route.page));
  const key = CHILD_LABEL_KEYS[route.child];
  if (key) return t(key);
  if (route.page === "agents") return AGENT_TITLES[route.child as AgentId] ?? route.child;
  return route.child;
}

/** `Agents › Claude Code`: where a place is, for search results and the like. */
export function routeCrumb(route: SettingsRoute, t: Translate): string {
  const page = t(pageLabelKey(route.page));
  return route.child === "" ? page : `${page} › ${routeLabel(route, t)}`;
}
