// What writing a session title into an Agent's own interface does for that Agent, as the line under its
// "session title rule" row in Settings → Agents. The level comes from the backend
// (`agents::native_title::level`), so the table lives in one place; this only picks the words.
import type { AgentId, NativeTitleLevel } from "../../lib/types";

/** The key under `settings.sessionTitle.native` of the line to show, or null when there is nothing to say. */
export type NativeTitleNote =
  | "live"
  | "liveDsh"
  | "later"
  | "laterCodex"
  | "laterClaude"
  | "claudeNeedsTracking"
  | "none";

export function nativeTitleNote(
  agent: AgentId,
  level: NativeTitleLevel,
  options: {
    /** The "Show the title in the Agent's own interface" switch. */
    syncNative: boolean;
    /** Lifecycle tracking is installed for the Agent (Claude Code takes a title from its hook). */
    tracking: boolean;
  },
): NativeTitleNote | null {
  // With the switch off the Agent's interface is left alone, and the switch above says so.
  if (!options.syncNative) return null;
  // DeepSeek Harness takes the title through a connected host, so it names that condition.
  if (level === "live") return agent === "dsh" ? "liveDsh" : "live";
  if (level === "none") return "none";
  if (agent === "claude") return options.tracking ? "laterClaude" : "claudeNeedsTracking";
  if (agent === "codex") return "laterCodex";
  return "later";
}
