// What the sidebar says about each place besides its name: a count on a page (Agents that need an
// update), an orange dot on a page that has something wrong inside, and a small state dot on each
// sub-page (works, needs a look, off). Pure rules over the window's state, so they can be tested
// without a window and the overview reads the same verdicts.
import type { AgentId, AgentModeStatus, AppConfig } from "../../lib/types";
import { channelTone, type ChannelState } from "../setup/channelDefs";
import { agentTags } from "./agentCard";
import {
  AGENT_IDS,
  IM_CHANNEL_IDS,
  routeAddress,
  type ImChannelId,
  type NavLimits,
  type Page,
} from "./nav";

export type StatusDot = "ok" | "warn" | "off";

export interface NavStatusInput {
  config: AppConfig | null;
  limits: NavLimits;
  modes: Record<AgentId, AgentModeStatus>;
  modeReadError: Partial<Record<AgentId, boolean>>;
  piVersionLoading: boolean;
  /** Before the Agent status is read, every Agent would look "off": say nothing instead. */
  modeLoading: ReadonlySet<AgentId>;
  channelState: (id: ImChannelId) => ChannelState | null;
  updateAvailable: boolean;
}

export interface NavStatus {
  /** The orange number on a page row. */
  counts: Partial<Record<Page, number>>;
  /** The orange dot on a page row (the page, or one of its sub-pages, needs a look). */
  attention: Partial<Record<Page, boolean>>;
  /** The state dot of a sub-page, by its address (`agents/claude`). */
  dots: Record<string, StatusDot>;
}

type AgentStateInput = Pick<NavStatusInput, "modes" | "modeReadError" | "piVersionLoading"> & {
  modeLoading?: ReadonlySet<AgentId>;
};

function tagsOf(id: AgentId, input: AgentStateInput) {
  if (input.modeLoading?.has(id)) return [];
  return agentTags({
    id,
    status: input.modes[id],
    readError: input.modeReadError[id] === true,
    versionLoading: id === "pi" && input.piVersionLoading,
  });
}

/** The Agents with an update to apply, in the order the sidebar lists them. */
export function agentsToUpdate(input: AgentStateInput): AgentId[] {
  return AGENT_IDS.filter((id) => tagsOf(id, input).some((tag) => tag.key === "needsUpdate"));
}

/** The Agents whose card wears any warning or error tag: an update, an Agent too old, a profile issue. */
export function agentsNeedingAttention(input: AgentStateInput): AgentId[] {
  return AGENT_IDS.filter((id) => tagsOf(id, input).some((tag) => tag.tone !== "ok"));
}

export function buildNavStatus(input: NavStatusInput): NavStatus {
  const counts: NavStatus["counts"] = {};
  const attention: NavStatus["attention"] = {};
  const dots: NavStatus["dots"] = {};
  const dot = (page: Page, child: string, value: StatusDot) => {
    dots[routeAddress({ page, child })] = value;
  };

  if (!input.limits.everydayIntegrationsReadOnly) {
    const updating = agentsToUpdate(input).length;
    if (updating > 0) counts.agents = updating;
    const needing = new Set(agentsNeedingAttention(input));
    // An update is a number on the row; any other trouble (an Agent too old, a profile problem) is a dot.
    if (needing.size > 0 && updating === 0) attention.agents = true;
    for (const id of AGENT_IDS) {
      if (input.modeLoading.has(id)) continue;
      if (needing.has(id)) dot("agents", id, "warn");
      else dot("agents", id, input.modes[id].mode !== "none" ? "ok" : "off");
    }
  }

  const config = input.config;
  if (config) {
    dot("remote", "ios", config.channels.ios.enabled ? "ok" : "off");
    let remoteAttention = false;
    for (const id of IM_CHANNEL_IDS) {
      const state = input.channelState(id);
      if (state === null) continue;
      const tone = channelTone(state);
      dot("remote", id, tone === "ok" ? "ok" : tone === "warn" ? "warn" : "off");
      if (tone === "warn") remoteAttention = true;
    }
    if (input.limits.supportsAgentTasks) dot("remote", "tasks", config.agentTasks.enabled ? "ok" : "off");
    if (remoteAttention) attention.remote = true;
  }

  if (input.updateAvailable) attention.about = true;
  return { counts, attention, dots };
}
