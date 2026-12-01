import { flushPromises } from "@vue/test-utils";
import { expect } from "vitest";
import type { PopupInboxRequest, PopupSubmission } from "../../lib/types";
import { note, question } from "./pageProjection.testkit";
import type { useRequestPageInbox } from "./requestPageInbox.testkit";

export function noteToSend(id: string, sequence: number, receipt = "Received") {
  const item = note(id, sequence);
  if (item.interaction.type !== "ask") throw new Error("Expected note");
  item.interaction.request.questions[0].predefinedOptions = [{ text: receipt, recommended: false }];
  return item;
}

export function askToSend(id: string, sequence: number, patch?: Partial<PopupInboxRequest>) {
  const item = question(id, sequence, patch);
  if (item.interaction.type !== "ask") throw new Error("Expected ask");
  item.interaction.request.selectOnly = false;
  return item;
}

export function holdSubmissions(rig: ReturnType<typeof useRequestPageInbox>) {
  type Args = { requestId: string; submission: PopupSubmission; wake?: boolean };
  const calls: { serial: number; command: string; args: Args }[] = [];
  const timeline: unknown[][] = [];
  const pending = new Map<string, { resolve: () => void; reject: (error: string) => void }>();
  const original = rig.invoke.getMockImplementation()!;
  rig.invoke.mockImplementation((command, ...args) => {
    if (command !== "submit_popup") return original(command, ...args);
    const submission: Args = args[0];
    calls.push({ serial: calls.length + 1, command, args: submission });
    timeline.push(["call", submission.requestId]);
    expect(pending.has(submission.requestId)).toBe(false);
    return new Promise<void>((resolve, reject) => pending.set(submission.requestId, { resolve, reject }));
  });
  async function settle(id: string, error?: string) {
    const call = pending.get(id);
    expect(call).toBeDefined();
    pending.delete(id);
    timeline.push(error === undefined ? ["resolve", id] : ["reject", id, error]);
    if (error === undefined) call!.resolve();
    else call!.reject(error);
    await flushPromises();
  }
  async function terminal(requestId: string, winner = "popup", completion?: "sent", keepDraft?: boolean) {
    timeline.push(["terminal", requestId, winner, completion, keepDraft]);
    rig.events.get("popup-inbox-terminal")!({ payload: { requestId, winner, completion, keepDraft } });
    await flushPromises();
  }
  return { calls, timeline, ids: () => calls.map(call => call.args.requestId), settle, terminal };
}
