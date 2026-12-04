import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { withChrome, withVite } from "./popup-baseline-browser.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const cases = [
  { label: "note → question", start: "1,2", representative: "n1", action: "__ng.addQuestion(1)",
    note: "n1", members: ["n1", "n2", "q1"], rows: ["q1"], calls: [["n1"], ["n2"], ["q1", ["n1", "n2", "q1"]]] },
  // Keep the sidebar present so the fixed browser viewport models a stable native main column.
  { label: "question → delayed older note", start: "q1,90", representative: "q1", action: "__ng.add(1,1)",
    prepend: true, members: ["n1", "q1"], rows: ["q1", "n90"], calls: [["n1"], ["q1", ["n1", "q1"]]] },
  { label: "question → separate newer note", start: "2,q1", representative: "q1", action: "__ng.add(3,102)",
    members: ["n2", "q1"], rows: ["q1", "n3"], calls: [] },
  { label: "late note group → second question", start: "3,4", representative: "n3", action: "__ng.addQuestion(2)",
    note: "n3", members: ["n3", "n4", "q2"], rows: ["q2"], calls: [["n3"], ["n4"], ["q2", ["n3", "n4", "q2"]]] },
];

function browserFixture() {
  const visiblePane = () => document.querySelector(".inbox-request:not([inert])");
  const paint = () => new Promise(resolve => requestAnimationFrame(() => setTimeout(resolve, 0)));
  let frame = 0;
  const advanceFrame = () => { frame++; requestAnimationFrame(advanceFrame); };
  requestAnimationFrame(advanceFrame);
  const scrollTop = Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop");
  const writes = [];
  const focus = [];
  let observed;
  let readingAnchor;
  Object.defineProperty(Element.prototype, "scrollTop", {
    ...scrollTop,
    set(value) {
      if (this === observed) writes.push({ frame, value, anchor: readingAnchor.getBoundingClientRect().top });
      scrollTop.set.call(this, value);
    },
  });
  window.verifyRequestPage = {
    visiblePane, paint,
    async capture(selector) {
      const pane = visiblePane();
      const content = pane.querySelector(".content");
      const anchor = content.querySelector(selector);
      const field = anchor.querySelector("textarea");
      const style = document.createElement("style");
      style.textContent = ".content, .content * { overflow-anchor: none !important }";
      document.head.append(style);
      content.scrollTop += anchor.getBoundingClientRect().top - content.getBoundingClientRect().top + 12;
      field.focus({ preventScroll: true });
      field.value = "Preserve this reply";
      field.dispatchEvent(new Event("input", { bubbles: true }));
      field.setSelectionRange(2, 7, "backward");
      await paint();
      await paint();
      observed = content;
      readingAnchor = anchor;
      for (const type of ["blur", "focusout"]) field.addEventListener(type, () => focus.push(type));
      const read = () => ({
        samePane: pane === visiblePane(), sameContent: content === visiblePane().querySelector(".content"),
        sameAnchor: anchor === content.querySelector(selector), sameField: field === anchor.querySelector("textarea"),
        focus: document.activeElement === field, text: field.value,
        selection: [field.selectionStart, field.selectionEnd, field.selectionDirection],
        scrollTop: content.scrollTop, offset: anchor.getBoundingClientRect().top, viewportTop: content.getBoundingClientRect().top,
        precedingBottom: anchor.previousElementSibling?.getBoundingClientRect().bottom ?? null,
        documentTop: anchor.getBoundingClientRect().top + content.scrollTop,
        max: content.scrollHeight - content.clientHeight,
      });
      this.result = () => ({ ...read(), writes, focusEvents: focus });
      __ng.calls.length = 0;
      return read();
    },
  };
}

await withVite(root, base => withChrome(async ({ send, events, evaluate, navigate }) => {
  const errors = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => {
    errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text);
  });
  events.addEventListener("Runtime.consoleAPICalled", ({ detail }) => {
    if (detail.type === "error" || detail.type === "warning") errors.push(detail.args.map(arg => arg.value ?? arg.description).join(" "));
  });
  await send("Runtime.enable");
  await send("Page.addScriptToEvaluateOnNewDocument", { source: `(${browserFixture})();` });
  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 720, deviceScaleFactor: 2, mobile: false });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  const wait = (label, ready) => evaluate(`(async () => {
    const deadline = performance.now() + 5000;
    while (performance.now() < deadline) {
      if (${ready}) return;
      await verifyRequestPage.paint();
    }
    throw new Error(${JSON.stringify(`Timed out waiting for ${label}`)});
  })()`);

  for (const example of cases) {
    if (process.argv[2] && !example.label.includes(process.argv[2])) continue;
    const questionId = example.members.at(-1);
    const anchor = example.note ? `.question-pane[data-note-member="${example.note}"]` : '.q-card[data-q-index="1"]';
    const ids = (selector, attribute) => `Array.from(document.querySelectorAll(${JSON.stringify(selector)}), el => el.getAttribute("${attribute}"))`;
    const rows = ids(".inbox-row", "data-inbox-row");
    const url = new URL("prototype/popup-note-group-live.html", base);
    url.search = new URLSearchParams({ verify: "", mixed: "", start: example.start, paragraphs: "24" }).toString();
    await navigate(url.href);
    await wait("initial card", `verifyRequestPage.visiblePane()?.dataset.inboxRequest === ${JSON.stringify(example.representative)}
      && !!verifyRequestPage.visiblePane().querySelector(${JSON.stringify(anchor)})
      && __ng.calls.some(c => c.command === "popup_inbox_finish")`);
    if (example.note) {
      await evaluate(`verifyRequestPage.visiblePane().querySelector(${JSON.stringify(`${anchor} [data-reply-primary]`)})
        .dispatchEvent(new MouseEvent("mousedown", { button: 0, bubbles: true, cancelable: true }))`);
    }
    await wait("initial editor", `!!verifyRequestPage.visiblePane().querySelector(${JSON.stringify(`${anchor} textarea`)})`);
    const before = await evaluate(`verifyRequestPage.capture(${JSON.stringify(anchor)})`);
    assert.ok(before.focus, `${example.label}: initial editor did not take focus`);
    await evaluate(example.action);
    await wait("question and sidebar after arrival", `verifyRequestPage.visiblePane()?.dataset.inboxRequest === "${questionId}"
      && JSON.stringify(${rows}) === ${JSON.stringify(JSON.stringify(example.rows))}
      && JSON.stringify(${ids(".inbox-request:not([inert]) .ng-head", "data-note-member")}) === ${JSON.stringify(JSON.stringify(example.members))}
      && (${example.calls.length === 0} || __ng.calls.findLastIndex(c => c.command === "popup_inbox_finish") > __ng.calls.findLastIndex(c => c.command === "popup_inbox_layout"))`);
    await evaluate("(async () => { await verifyRequestPage.paint(); await verifyRequestPage.paint(); })()");
    const after = await evaluate("verifyRequestPage.result()");
    await evaluate(`(() => {
      const question = verifyRequestPage.visiblePane().querySelector('.q-card[data-note-member="${questionId}"]');
      if (!question.querySelector('[data-find-seg="${questionId}:q-0-msg"]') || !question.querySelector('[data-find-seg="${questionId}:q-0-opt-0"]')) {
        throw new Error("The vertical question has unqualified find segments");
      }
    })()`);
    assert.ok(after.samePane && after.sameContent && after.sameAnchor && after.sameField, `${example.label}: a retained node was replaced`);
    assert.ok(after.focus, `${example.label}: editor lost focus`);
    assert.deepEqual(after.focusEvents, []);
    assert.equal(after.text, before.text);
    assert.deepEqual(after.selection, before.selection);
    assert.ok(Math.abs(after.offset - before.offset) <= 0.5,
      `${example.label}: reading geometry ${JSON.stringify({ before, after })}`);
    if (!example.prepend) {
      assert.equal(after.scrollTop, before.scrollTop);
      assert.deepEqual(after.writes, []);
    } else {
      const target = Math.max(0, Math.min(after.max, before.scrollTop + after.documentTop - before.documentTop));
      assert.ok(Math.abs(target - after.scrollTop) <= 0.5, `Expected scrollTop ${target}, got ${after.scrollTop}`);
      assert.ok(after.scrollTop > before.scrollTop, "Prepending the note did not exercise scroll compensation");
      assert.equal(new Set(after.writes.map(write => write.frame)).size, after.writes.length, "Multiple scrollTop writes in one frame");
    }
    const actual = await evaluate('__ng.calls.filter(c => c.command === "popup_inbox_activate")');
    assert.deepEqual(actual, example.calls.map(([requestId, page]) => ({ command: "popup_inbox_activate", args: page ? { requestId, page } : { requestId } })));
    assert.deepEqual(errors, []);
    process.stdout.write(`${JSON.stringify({ order: example.label, anchor: [before.offset, after.offset], scrollTop: [before.scrollTop, after.scrollTop],
      scrollWrites: after.writes.length, selection: after.selection, ipc: actual })}\n`);
  }
}));
