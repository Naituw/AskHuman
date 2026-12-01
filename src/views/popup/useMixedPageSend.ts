import type { Ref } from "vue";
import type { NoteGroupPort, SendIntent } from "./noteGroupLink";
import type { PageRow } from "./noteGroups";

export interface MixedSendPlan {
  askId: string;
  noteIds: readonly string[];
  intent: SendIntent;
}

export function useMixedPageSend(deps: {
  running: Ref<boolean>;
  row: () => PageRow | null;
  pending: (id: string) => boolean;
  ready: (id: string) => boolean;
  port: (id: string) => NoteGroupPort | undefined;
  begin: (plan: MixedSendPlan) => void;
  end: (outcome: "all" | "stopped") => void;
  failed: (id: string, reason: "member" | "answer") => void;
}) {
  function eligible(askId: string, intent: SendIntent) {
    const row = deps.row();
    if (deps.running.value || row?.askId !== askId || !deps.pending(askId)) return;
    const question = deps.port(askId);
    if (question?.kind !== "ask" || !canUse(askId, question)) return;
    const noteIds = row.noteIds.filter(deps.pending);
    if (!noteIds.length) return;
    for (const id of noteIds) {
      const member = deps.port(id);
      if (member?.kind !== "note" || !canUse(id, member)) return;
    }
    if (question.answersIntent(intent)) return noteIds;
  }

  function canUse(id: string, port: NoteGroupPort) {
    return deps.ready(id) && !port.state.submitting.value && !port.state.picturesPending.value;
  }

  async function send(askId: string, intent: SendIntent, source: "button" | "key" | "preset") {
    if (source !== "button") return;
    const noteIds = eligible(askId, intent);
    if (!noteIds) return;
    deps.running.value = true;
    deps.begin({ askId, noteIds, intent });
    let outcome: "all" | "stopped" = "stopped";
    try {
      for (const id of noteIds) {
        if (!deps.pending(askId)) return;
        if (!deps.pending(id)) continue;
        const note = deps.port(id);
        if (note?.kind !== "note") { deps.failed(id, "member"); return; }
        const result = await note.submitNote();
        if (!deps.pending(id) || result === "sent" || result === "ended") continue;
        if (result === "skipped") deps.failed(id, "member");
        return;
      }
      if (!deps.pending(askId)) return;
      const question = deps.port(askId);
      if (question?.kind !== "ask") { deps.failed(askId, "member"); return; }
      if (!question.answersIntent(intent)) { deps.failed(askId, "answer"); return; }
      const result = await question.submitAnswer(intent);
      if (result === "sent") outcome = "all";
      else if (result === "skipped" && deps.pending(askId)) deps.failed(askId, "member");
    } finally {
      deps.end(outcome);
    }
  }

  return { canSend: (id: string, intent: SendIntent) => eligible(id, intent) !== undefined, send };
}
