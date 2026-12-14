import { effectScope, nextTick, ref, shallowRef, watch } from "vue";
import { describe, expect, it, vi } from "vitest";
import { useNoteVisitLayout } from "./useNoteVisitLayout";

describe("mixed visit layout", () => {
  it("compensates from the same visible question card after a note is prepended", async () => {
    const content = document.createElement("div");
    const card = document.createElement("div");
    card.className = "q-card";
    content.append(card);
    content.getBoundingClientRect = () => new DOMRect(0, 0, 500, 200);
    Object.defineProperties(content, { scrollHeight: { value: 800 }, clientHeight: { value: 200 } });
    content.scrollTop = 120;
    let cardTop = 160;
    card.getBoundingClientRect = () => new DOMRect(0, cardTop - content.scrollTop, 500, 160);

    const scope = effectScope();
    const layout = ref({ ids: ["q1"], questionId: null as string | null, flat: false, shown: true });
    const synced = vi.fn();
    scope.run(() => {
      useNoteVisitLayout(shallowRef(content), layout, vi.fn(), synced);
      watch(layout, () => {
        cardTop += 70;
        card.dataset.noteMember = "q1";
      });
    });
    try {
      layout.value = { ids: ["n1", "q1"], questionId: "q1", flat: true, shown: true };
      await nextTick();
      expect(content.scrollTop).toBe(190);
      expect(card.getBoundingClientRect().top).toBe(40);
      expect(synced).toHaveBeenCalledExactlyOnceWith(190);
    } finally { scope.stop(); }
  });

  it("anchors a visible file in a note when the message text has scrolled away", async () => {
    const content = document.createElement("div");
    content.innerHTML = '<div class="note-message"><div data-find-seg="message"></div><div class="attachments"><div class="attachment"></div></div></div>';
    const card = content.querySelector<HTMLElement>(".note-message")!;
    const file = card.querySelector<HTMLElement>(".attachment")!;
    content.getBoundingClientRect = () => new DOMRect(0, 0, 500, 200);
    Object.defineProperties(content, { scrollHeight: { value: 800 }, clientHeight: { value: 200 } });
    content.scrollTop = 240;
    card.getBoundingClientRect = () => new DOMRect(0, -200, 500, 300);
    let fileTop = 260;
    file.getBoundingClientRect = () => new DOMRect(0, fileTop - content.scrollTop, 100, 32);
    const scope = effectScope();
    const layout = ref({ ids: ["n1"], flat: false, shown: true });
    scope.run(() => {
      useNoteVisitLayout(shallowRef(content), layout, vi.fn(), vi.fn());
      watch(layout, () => { fileTop += 40; });
    });
    try {
      layout.value = { ids: ["n1", "n2"], flat: true, shown: true };
      await nextTick();
      expect(file.getBoundingClientRect().top).toBe(20);
    } finally { scope.stop(); }
  });

  it("never registers the sequential question pane as an entering note reply", async () => {
    const content = document.createElement("div");
    const question = document.createElement("div");
    question.className = "question-pane";
    question.dataset.noteMember = "q1";
    content.append(question);
    vi.stubGlobal("matchMedia", () => ({ matches: false }));
    const scope = effectScope();
    const layout = ref({ ids: ["n1"], questionId: "q1", flat: true, shown: true });
    const visit = scope.run(() => useNoteVisitLayout(shallowRef(content), layout, vi.fn(), vi.fn()))!;
    try {
      layout.value = { ...layout.value, ids: ["n1", "q1"] };
      await nextTick();
      expect(visit.replyIsEntering(question)).toBe(false);
      expect(question.classList.contains("ng-card-enter")).toBe(false);
    } finally { scope.stop(); vi.unstubAllGlobals(); }
  });
});
