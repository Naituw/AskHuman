import { shallowReactive, shallowRef, watch, type Ref } from "vue";

interface Layout {
  ids: readonly string[];
  questionId?: string | null;
  flat: boolean;
  shown: boolean;
}

function inView(rect: DOMRect, viewport: DOMRect) {
  return rect.bottom > viewport.top && rect.top < viewport.bottom;
}

function visibleText(root: HTMLElement, viewport: DOMRect, rect: DOMRect) {
  if (rect.top >= viewport.top) return null;
  const left = rect.left + parseFloat(getComputedStyle(root).paddingLeft);
  const caret = document.caretRangeFromPoint(left + 1, viewport.top + 1);
  if (!caret) return null;
  const node = caret.startContainer;
  if (!(node instanceof Text) || !root.contains(node) || !node.length) return null;
  const range = caret.cloneRange();
  const start = Math.min(range.startOffset, node.length - 1);
  range.setStart(node, start);
  range.setEnd(node, start + 1);
  return inView(range.getBoundingClientRect(), viewport) ? range : null;
}

function readAnchor(content: HTMLElement, before: Layout, after: Layout) {
  const viewport = content.getBoundingClientRect();
  const survivors = new Set(after.ids);
  for (const root of content.children) {
    if (!(root instanceof HTMLElement) || root.classList.contains("ng-card-enter")) continue;
    const id = before.flat ? root.dataset.noteMember : before.ids[0];
    if (id === undefined || !survivors.has(id)) continue;
    const rect = root.getBoundingClientRect();
    if (!inView(rect, viewport)) continue;
    // Notes keep their message text and attachments together. Questions use separate roots.
    const parts = root.matches(".note-message") ? root.children : [root];
    for (const part of parts) {
      if (!(part instanceof HTMLElement)) continue;
      if (part.hasAttribute("data-find-seg")) {
        const bounds = part.getBoundingClientRect();
        if (!inView(bounds, viewport)) continue;
        const line = visibleText(part, viewport, bounds);
        const fragment = line ?? Array.from(part.children).find(el => inView(el.getBoundingClientRect(), viewport)) ?? part;
        return { id, root, fragment, oldY: fragment.getBoundingClientRect().top - viewport.top };
      }
      if (part.matches(".attachments")) {
        const fragment = Array.from(part.querySelectorAll(".attachment")).find(el => inView(el.getBoundingClientRect(), viewport));
        if (fragment) return { id, root, fragment, oldY: fragment.getBoundingClientRect().top - viewport.top };
      }
    }
    if (root.matches(".question-pane, .q-card")) return { id, root, fragment: root, oldY: rect.top - viewport.top };
  }
  return null;
}

export function useNoteVisitLayout(
  contentEl: Readonly<Ref<HTMLElement | null>>,
  layout: Readonly<Ref<Layout>>,
  joined: (ids: readonly string[]) => void,
  syncScroll: (top: number) => void,
) {
  const enteringReplies = shallowReactive(new Set<HTMLElement>());
  const replyIsEntering = (root: HTMLElement | null) => root !== null && enteringReplies.has(root);
  const enteringQuestion = shallowRef<string | null>(null);
  const questionIsEntering = (id: string) => enteringQuestion.value === id;
  let programmaticTop: number | undefined;
  let pending: {
    content: HTMLElement;
    anchor: ReturnType<typeof readAnchor>;
    oldTop: number;
    entering: readonly string[];
  } | undefined;

  watch(layout, (after, before) => {
    const content = contentEl.value;
    if (!after.shown) programmaticTop = undefined;
    if (!content || !before.shown || !after.shown || !before.ids.length) return;
    if (before.flat === after.flat && before.ids.length === after.ids.length && before.ids.every((id, i) => id === after.ids[i])) return;
    const entering = after.ids.filter(id => !before.ids.includes(id));
    joined(entering);
    pending = { content, anchor: readAnchor(content, before, after), oldTop: content.scrollTop, entering };
  });

  watch(layout, after => {
    if (!after.shown || !after.flat) enteringQuestion.value = null;
    if (!after.shown) {
      enteringReplies.clear();
      for (const root of contentEl.value?.children ?? []) root.classList.remove("ng-card-enter");
    }
    if (!pending) return;
    const { content, anchor, oldTop, entering } = pending;
    pending = undefined;
    for (const root of enteringReplies) {
      if (root.parentElement !== content || !after.flat) enteringReplies.delete(root);
    }
    const viewport = content.getBoundingClientRect();
    if (anchor && after.ids.includes(anchor.id) && anchor.root.parentElement === content
      && (anchor.fragment instanceof Range
        ? !anchor.fragment.collapsed && anchor.root.contains(anchor.fragment.startContainer)
        : anchor.root.contains(anchor.fragment))) {
      const delta = anchor.fragment.getBoundingClientRect().top - viewport.top - anchor.oldY;
      const current = content.scrollTop;
      const max = Math.max(0, content.scrollHeight - content.clientHeight);
      const target = Math.max(0, Math.min(max, current + delta));
      if (target !== current) content.scrollTop = target;
    }
    const top = content.scrollTop;
    if (top !== oldTop) {
      programmaticTop = top;
      syncScroll(top);
    }

    if (entering.length && !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) {
      if (after.questionId && entering.includes(after.questionId)) enteringQuestion.value = after.questionId;
      for (const root of content.children) {
        if (!(root instanceof HTMLElement) || !root.dataset.noteMember || !entering.includes(root.dataset.noteMember)
          || root.dataset.noteMember === after.questionId) continue;
        // The reply pane also updates its own classes while entering.
        if (root.classList.contains("question-pane")) enteringReplies.add(root);
        else root.classList.add("ng-card-enter");
      }
    }
  }, { flush: "post" });

  function clearScrollMark() {
    programmaticTop = undefined;
  }

  function consumeLayoutScroll(top: number) {
    const matches = top === programmaticTop;
    clearScrollMark();
    return matches;
  }

  function onContentKeydown(event: KeyboardEvent) {
    const el = event.target as HTMLElement;
    if (el.closest("input, textarea, [contenteditable]")) return;
    if (["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End", " "].includes(event.key)) clearScrollMark();
  }

  function finishEntry(event: AnimationEvent) {
    const root = event.target as HTMLElement;
    if (event.animationName === "ng-card-fade" && root.classList.contains("ng-question-enter")) enteringQuestion.value = null;
    if (event.animationName !== "ng-card-slide") return;
    enteringReplies.delete(root);
    root.classList.remove("ng-card-enter");
  }

  return { replyIsEntering, questionIsEntering, consumeLayoutScroll, clearScrollMark, onContentKeydown, finishEntry };
}
