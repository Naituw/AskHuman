import type { PopupInboxRequest } from "../../lib/types";

export const PROJECT = "/work/app";

export function note(id: string, sequence: number, patch: Partial<PopupInboxRequest> = {}): PopupInboxRequest {
  return {
    requestId: id, sequence, project: PROJECT, source: "Codex", lang: "en", createdAtMs: 1,
    agentKind: "codex", agentSessionId: "s1",
    interaction: { type: "ask", request: {
      id, isMarkdown: true, async: true, replyMode: "interject", selectOnly: true, single: true, outputFormat: "json",
      message: { text: `Note ${id}`, files: [] }, questions: [{ message: "", predefinedOptions: [] }],
    } },
    ...patch,
  };
}
/** The report an Agent left when it ended its turn while the user was away: a note the daemon marked. */
export function awayReport(id: string, sequence: number, patch: Partial<PopupInboxRequest> = {}): PopupInboxRequest {
  const base = note(id, sequence, patch);
  if (base.interaction.type !== "ask") throw new Error("Expected an ask interaction");
  return { ...base, interaction: { type: "ask", request: { ...base.interaction.request, awayReport: true } } };
}
export function question(id: string, sequence: number, patch: Partial<PopupInboxRequest> = {}): PopupInboxRequest {
  const base = note(id, sequence);
  if (base.interaction.type !== "ask") throw new Error("Expected an ask interaction");
  return { ...base, interaction: { type: "ask", request: { ...base.interaction.request, async: false, questions: [{ message: "Which?", predefinedOptions: [] }] } }, ...patch };
}
export function permission(id: string, sequence: number): PopupInboxRequest {
  return { ...note(id, sequence), kind: "permission", interaction: { type: "confirm", request: { id, title: "Run it?", message: "", options: [] } as never } };
}
