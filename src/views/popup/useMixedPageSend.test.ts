// @vitest-environment node
import { ref } from "vue";
import { describe, expect, it, vi } from "vitest";
import type { AskPort, GroupAnnotationRow, PageMemberPort, NotePort, SendIntent, SubmitResult } from "./pageMemberLink";
import { groupPages, type PageRow } from "./requestPageProjection";
import { PROJECT, note, question } from "./pageProjection.testkit";
import { useMixedPageSend } from "./useMixedPageSend";

const intent: SendIntent = { kind: "answer" };

function setup() {
  const members = [note("n1", 1), note("n2", 2), question("q", 3)];
  const marks = { visited: new Set<string>(), drafts: new Set<string>(), secondary: new Set<string>() };
  const original = groupPages(members, [PROJECT], null, marks).byMember.get("q")!;
  const row = ref<PageRow | null>(original);
  const running = ref(false);
  const pending = new Set(["n1", "n2", "q"]);
  const ready = new Set(pending);
  const port = () => ({
    state: {
      discardSummary: ref({ noteReplies: 0, answers: 0, annotations: 0, images: 0, files: 0, selectedTodos: 0, armedDirectives: 0 }),
      discardReady: ref(true),
      submitting: ref(false), picturesPending: ref(false), hasContent: ref(false),
      listening: ref(false), modal: ref(false), notes: ref<GroupAnnotationRow[]>([]), heading: ref({ time: "", excerpt: "" }),
    },
    modalKeydown: () => false, attachmentKey: () => false, nativeKeydown: () => false, ownsDockElement: () => false, paste: async () => {},
    locateNote() {}, editNote() {}, removeNote() {}, toggleSpeech() {}, stopSpeech() {},
  });
  function notePort(): NotePort & { submitNote: ReturnType<typeof vi.fn<() => Promise<SubmitResult>>> } {
    const common = port();
    return { ...common, kind: "note", state: { ...common.state, replyFilled: ref(false), focusedReplyActivity: ref(null), typed: ref(false), action: ref("received") },
      submit: async () => "sent", submitNote: vi.fn<() => Promise<SubmitResult>>(async () => "sent"),
      focusReply() {}, focusDefaultReply() {}, replyActivity: () => null, ownsReplyControl: () => false, clearReply() {},
    };
  }
  const one = notePort(), two = notePort();
  const ask = { ...port(), kind: "ask" as const, answersIntent: vi.fn(() => true),
    submitAnswer: vi.fn<() => Promise<SubmitResult>>(async () => "sent"),
    focusDefaultIfVisible() {},
  } satisfies AskPort;
  const ports = new Map<string, PageMemberPort>([["n1", one], ["n2", two], ["q", ask]]);
  const begin = vi.fn();
  const end = vi.fn(() => { running.value = false; });
  const failed = vi.fn();
  const runner = useMixedPageSend({
    running, row: () => row.value,
    pending: id => pending.has(id), ready: id => ready.has(id), port: id => ports.get(id), begin, end, failed,
  });
  const send = () => runner.send("q", intent);
  const canSend = () => runner.canSend("q", intent);
  return { runner, begin, end, failed, one, two, ask, running, pending, ready, row, ports, send, canSend };
}

describe("mixed send admission and runner", () => {
  it("rejects missing or wrong-kind ports even when the projection and readiness list include them", async () => {
    const f = setup();
    f.ports.delete("n2");
    expect(f.canSend()).toBe(false);
    await f.send();
    f.ports.set("n2", f.ask);
    expect(f.canSend()).toBe(false);
    await f.send();
    expect(f.begin).not.toHaveBeenCalled();
  });

  it("rejects another visit and an absent Q", async () => {
    const f = setup();
    f.ports.set("other", f.ask);
    f.pending.add("other");
    f.ready.add("other");
    await f.runner.send("other", intent);
    f.pending.delete("q");
    await f.send();
    expect(f.begin).not.toHaveBeenCalled();
  });

  it("rejects a painted mixed row whose last note has already ended", async () => {
    const f = setup();
    f.pending.delete("n1");
    f.pending.delete("n2");
    expect(f.canSend()).toBe(false);
    await f.send();
    expect(f.ask.submitAnswer).not.toHaveBeenCalled();
  });

  it("shares the running lock before its first await and rejects a second call in the same stack", async () => {
    const f = setup();
    const start = f.send();
    const second = f.send();
    await Promise.all([start, second]);
    expect(f.begin).toHaveBeenCalledOnce();
    expect(f.one.submitNote).toHaveBeenCalledExactlyOnceWith();
    expect(f.two.submitNote).toHaveBeenCalledExactlyOnceWith();
    expect(f.ask.submitAnswer).toHaveBeenCalledExactlyOnceWith(intent);
    expect(f.end).toHaveBeenCalledExactlyOnceWith("all");
  });

  it.each(["n2", "q"])("stops if %s loses its port during the first invoke", async id => {
    const f = setup();
    f.one.submitNote.mockImplementationOnce(async () => {
      f.ports.delete(id);
      return "sent";
    });
    await f.send();
    expect(f.failed).toHaveBeenCalledExactlyOnceWith(id, "member");
    expect(f.end).toHaveBeenCalledExactlyOnceWith("stopped");
    expect(f.ask.submitAnswer).not.toHaveBeenCalled();
  });

  it.each(["n2", "q"])("surfaces a pending skipped result on %s without treating it as sent", async id => {
    const f = setup();
    (id === "q" ? f.ask.submitAnswer : f.two.submitNote).mockResolvedValueOnce("skipped");
    await f.send();
    expect(f.failed).toHaveBeenCalledExactlyOnceWith(id, "member");
    expect(f.end).toHaveBeenCalledExactlyOnceWith("stopped");
  });

  it("continues past a remote note when its invoke is rejected after the terminal", async () => {
    const f = setup();
    f.one.submitNote.mockImplementationOnce(async () => {
      f.pending.delete("n1");
      return "failed";
    });
    await f.send();
    expect(f.two.submitNote).toHaveBeenCalledOnce();
    expect(f.ask.submitAnswer).toHaveBeenCalledOnce();
    expect(f.end).toHaveBeenCalledExactlyOnceWith("all");
  });
});
