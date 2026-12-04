import type { PopupInboxRequest } from "../lib/types";
import { makeNote, type LiveParams } from "./requestPageLiveMock";

export function experimentNote(index: number, params: LiveParams) {
  const note = makeNote(index, params);
  if (note.interaction.type !== "ask") throw new Error("Expected an experiment note");
  note.interaction.request.questions[0].predefinedOptions[0].text = "Received";
  return note;
}

export function experimentQuestion(id: string, sequence: number, params: LiveParams): PopupInboxRequest {
  const item = experimentNote(sequence, params);
  item.requestId = id;
  if (item.interaction.type !== "ask") throw new Error("Expected an experiment question");
  Object.assign(item.interaction.request, {
    id, async: false, single: false, selectOnly: false, annotatable: true,
    message: { text: "The rollback checklist is ready. Please confirm the plan before rollout.", files: [] },
    questions: [{ message: "Which rollout plan should we use?", predefinedOptions: [] }],
  });
  if (id === "b") item.agentSessionId = "other-session";
  return item;
}
