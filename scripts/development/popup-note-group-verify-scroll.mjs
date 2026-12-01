import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { runVerification } from "./popup-note-group-verify-browser.mjs";
import { activateLongEditor, checkCommit, checkComposition, compose, observeEditor } from "./popup-note-group-verify-ime.mjs";

export function observeScrollWrites() {
  const { get, set, ...flags } = Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop");
  Object.defineProperty(Element.prototype, "scrollTop", {
    ...flags, get,
    set(value) {
      const read = this.matches(".content") && window.verify?.readGeometry;
      if (!read) {
        set.call(this, value);
        return;
      }
      const before = read();
      set.call(this, value);
      verify.writes.push({ value, before, after: read() });
    },
  });
}

function prepareReading(position) {
  const content = verify.content();
  const note = content.querySelector(".note-message[data-note-member=n3], .note-message:not([data-note-member])");
  const paragraphs = note.querySelectorAll("p");
  const block = paragraphs[position === "top" || position === "nearTop" ? 0 : position === "bottom" ? paragraphs.length - 2 : Math.floor(paragraphs.length / 2)];
  const text = document.createTreeWalker(block, NodeFilter.SHOW_TEXT).nextNode();
  const range = document.createRange();
  range.setStart(text, 0);
  range.setEnd(text, 1);

  const geometry = () => {
    const { top, bottom } = content.getBoundingClientRect();
    const { top: y, bottom: lineBottom } = range.getBoundingClientRect();
    const rect = note.getBoundingClientRect();
    return {
      y, offset: y - top, viewportTop: top, viewportBottom: bottom, lineBottom,
      scrollTop: content.scrollTop, scrollHeight: content.scrollHeight, clientHeight: content.clientHeight,
      max: content.scrollHeight - content.clientHeight, dpr: devicePixelRatio,
      noteTop: rect.top, noteBottom: rect.bottom, sameText: range.startContainer === text && text.isConnected,
      sameContent: verify.content() === content,
      anchor: getComputedStyle(content).overflowAnchor,
    };
  };
  if (position === "middle") content.scrollTop += geometry().offset + 3;
  else if (position === "bottom") content.scrollTop = content.scrollHeight;
  else content.scrollTop = position === "nearTop" ? 40 : 0;
  return geometry;
}

function armScroll(ids) {
  const geometry = verify.geometry;
  const active = document.activeElement;
  const startCalls = __ng.calls.length;
  const startScroll = __ng.scroll.length;
  const focus = [];
  const recordFocus = event => focus.push(event.type);
  for (const type of ["blur", "focusin", "focusout"]) document.addEventListener(type, recordFocus, true);
  const details = () => {
    const representative = verify.visit().dataset.inboxRequest;
    return {
      representative,
      active: document.activeElement === active,
      focus: [...focus],
      model: __ng.readState("n3"),
      selected: [...document.querySelectorAll(".inbox-row.selected")].map(el => el.dataset.inboxRow),
      unread: [...document.querySelectorAll(".inbox-row.unread")].map(el => el.dataset.inboxRow),
      calls: __ng.calls.slice(startCalls).filter(c =>
        ["popup_inbox_activate", "submit_popup", "cancel_popup", "submit_confirm_action"].includes(c.command)),
      routes: __ng.scroll.slice(startScroll),
    };
  };
  verify.readGeometry = geometry;
  verify.writes = [];
  const before = geometry();
  const beforeState = details();
  let observer;
  const frame = new Promise(resolve => {
    observer = new MutationObserver(async () => {
      if (!verify.visit() || JSON.stringify(verify.members()) !== JSON.stringify(ids)) return;
      observer.disconnect();
      const patched = geometry();
      await verify.paint();
      resolve({ patched, paint: geometry() });
    });
    observer.observe(verify.visit(), { childList: true, subtree: true, attributes: true });
  });
  verify.readScroll = async () => {
    const { patched, paint } = await frame;
    return { before, beforeState, writes: verify.writes, patched, paint, settled: geometry(), state: details() };
  };
  verify.disarmScroll = () => {
    delete verify.readGeometry;
    observer.disconnect();
    for (const type of ["blur", "focusin", "focusout"]) document.removeEventListener(type, recordFocus, true);
  };
}

export async function prepare(client, position) {
  await client.wait("long n3 paragraphs", 'verify.content().querySelectorAll(".note-message[data-note-member=n3] p, .note-message:not([data-note-member]) p").length >= 40');
  await client.evaluate(`verify.geometry = (${prepareReading})(${JSON.stringify(position)})`);
  await client.evaluate("(async () => { await verify.paint(); await verify.paint(); })()");
  const view = await client.evaluate("verify.geometry()");
  assert.ok(view.noteBottom - view.noteTop > view.clientHeight, "n3 must be taller than the scroller");
  if (position === "middle") {
    assert.ok(view.noteTop < view.viewportTop && view.noteBottom > view.viewportBottom);
    assert.ok(view.lineBottom > view.viewportTop && view.y < view.viewportBottom, "The same text line must be visible");
  }
}

// `flushes` is how many separate layout flushes the event is expected to make. The layout may correct the reading line once
// in each, and a correction puts the reading line back where it was before the event.
function assertScroll(result, { append, clamped = false, position, flushes = 1 }) {
  const { before, writes, patched, paint, settled, beforeState, state } = result;
  const epsilon = Math.max(1 / 64, 1 / before.dpr);
  const clamp = (top, max) => Math.min(Math.max(top, 0), max);
  const pre = writes.at(-1)?.before ?? patched;
  const ideal = pre.scrollTop + pre.offset - before.offset;
  const expected = clamp(ideal, settled.max);
  assert.ok(settled.sameText && settled.sameContent, "Lost the original text node or scroller");
  assert.ok(writes.length <= flushes, `The layout wrote scrollTop ${writes.length} times in ${flushes} layout flush(es)`);
  if (!clamped) {
    for (const { value, after } of writes) {
      assert.ok(Math.abs(after.offset - before.offset) <= epsilon,
        `A correction to ${value} left the reading line at ${after.offset}, not ${before.offset}`);
    }
  }
  assert.ok(Math.abs(expected - settled.scrollTop) <= epsilon,
    `scrollTop accepted ${settled.scrollTop}, expected ${expected} from target ${ideal}, range [0, ${settled.max}]`);
  if (clamped) {
    assert.ok(Math.abs(expected - ideal) > epsilon, `Expected a clamped target, got ${ideal} in [0, ${settled.max}]`);
  } else {
    assert.ok(Math.abs(settled.offset - before.offset) <= epsilon,
      `Reading offset changed from ${before.offset} to ${settled.offset}`);
  }
  if (append) assert.equal(writes.length, 0, "Appending below the anchor wrote scrollTop");
  assert.equal(paint.scrollTop, patched.scrollTop, "Scroll changed by the first paint");
  assert.equal(settled.scrollTop, paint.scrollTop, "Scroll changed after the first paint");
  assert.equal(settled.offset, paint.offset, "Reading line jumped after the first paint");
  assert.equal(state.model.scrolled, settled.scrollTop > 0);
  assert.deepEqual([state.model.current, state.model.allViewed, state.model.model],
    [beforeState.model.current, beforeState.model.allViewed, beforeState.model.model]);
  assert.equal(state.active, true);
  assert.deepEqual(state.focus, []);
  assert.deepEqual(state.routes.filter(e => e.source === "onScroll"), [], "Layout reached the user scroll route");
}

export async function runStep(client, label, step, options) {
  const { action, ids } = step;
  await client.evaluate(`(${armScroll})(${JSON.stringify(ids)})`);
  await client.evaluate(action);
  await client.cards(ids);
  await client.wait("host layout and entry motion settled", `!verify.content().getAnimations({ subtree: true }).some(a => a.playState === "running" && Number.isFinite(a.effect.getComputedTiming().endTime))
    && __ng.calls.findLastIndex(c => c.command === "popup_inbox_finish") > __ng.calls.findLastIndex(c => c.command === "popup_inbox_layout")`);
  await client.evaluate("(async () => { await verify.paint(); await verify.paint(); })()");
  const result = await client.evaluate("verify.readScroll()");
  await client.evaluate("verify.disarmScroll()");
  console.log(JSON.stringify({ label, step: step.name, ...result }));
  assertScroll(result, { ...step, ...options });
  return result;
}

const readingSteps = [
  { name: "insert n2 above", action: "__ng.add(2)", ids: ["n1", "n2", "n3", "n5"] },
  { name: "remove middle n2", action: '__ng.end("n2")', ids: ["n1", "n3", "n5"] },
  { name: "remove representative n1", action: '__ng.end("n1")', ids: ["n3", "n5"] },
  { name: "append n6", action: "__ng.add(6)", ids: ["n3", "n5", "n6"], append: true },
];

export async function disableAnchoring(client) {
  await client.evaluate(`(() => {
            const style = document.createElement("style");
            style.textContent = ".content, .content * { overflow-anchor: none !important }";
            document.head.append(style);
          })()`);
}

// A member that is on the page but whose form is still loading draws nothing, so nothing may scroll; the layout corrects
// the reading line when its card finally appears.
async function lateReady(client, anchor) {
  const label = `900/${anchor}/reduce/late`;
  await client.open({ start: [1, 3, 5], paragraphs: 40, hold: "n2" });
  if (anchor === "none") await disableAnchoring(client);
  await client.evaluate("document.activeElement.blur()");
  await prepare(client, "middle");
  const before = await client.evaluate("verify.geometry()");
  await client.evaluate(`(${armScroll})(["n1", "n3", "n5"])`);
  await client.evaluate("__ng.add(2)");
  await client.wait("n2 asked for its form", '__ng.calls.some(c => c.command === "popup_init" && c.args.requestId === "n2")');
  await client.evaluate("(async () => { await verify.paint(); await verify.paint(); })()");
  const waiting = await client.evaluate("({ writes: verify.writes.length, now: verify.geometry(), members: verify.members() })");
  await client.evaluate("verify.disarmScroll()");
  assert.deepEqual(waiting.members, ["n1", "n3", "n5"]);
  assert.equal(waiting.writes, 0, "A member that is not ready wrote scrollTop");
  assert.deepEqual([waiting.now.scrollTop, waiting.now.offset], [before.scrollTop, before.offset]);
  await runStep(client, label, { name: "late n2 becomes ready above", action: "__ng.releaseReady()", ids: ["n1", "n2", "n3", "n5"] },
    { position: "middle" });
}

// Removing the card above the reading line near the top would target a negative scrollTop, which clamps to the top.
async function clampNearTop(client, anchor) {
  await client.open({ start: [1, 3, 5], paragraphs: 40 });
  if (anchor === "none") await disableAnchoring(client);
  await client.evaluate("document.activeElement.blur()");
  await prepare(client, "nearTop");
  const trace = await runStep(client, `900/${anchor}/reduce/near-top`, {
    name: "remove representative n1 near the top", action: '__ng.end("n1")', ids: ["n3", "n5"], clamped: true,
  }, { position: "nearTop" });
  assert.equal(trace.settled.scrollTop, 0, "The clamped target did not end at the top");
}

async function main(client) {
  await client.send("Page.addScriptToEvaluateOnNewDocument", { source: `(${observeScrollWrites})();` });
  for (const width of [600, 900]) {
    for (const anchor of ["auto", "none"]) {
      for (const motion of ["reduce", "no-preference"]) {
        const label = `${width}/${anchor}/${motion}`;
        await client.open({ start: [1, 3, 5], paragraphs: 40, hold: "n4", width, motion });
        if (anchor === "none") await disableAnchoring(client);
        await client.evaluate("document.activeElement.blur()");
        await prepare(client, "middle");
        let changed = 0;
        for (const step of readingSteps) {
          const trace = await runStep(client, label, step, { position: "middle" });
          assert.equal(trace.before.anchor, anchor);
          changed += trace.writes.filter(w => w.before.scrollTop !== w.after.scrollTop).length;
        }
        assert.ok(anchor !== "none" || changed > 0, "Disabled anchoring never took the manual correction branch");
      }
    }
  }
  for (const anchor of ["none", "auto"]) {
    await lateReady(client, anchor);
    await clampNearTop(client, anchor);
  }
  for (const anchor of ["none", "auto"]) {
    // Another session's note keeps the Sidebar on screen. In the app the window grows when a Sidebar appears and the main
    // column keeps its width (popup-inbox-collapse D5); this fixed viewport would narrow it and reflow the text, and the
    // Sidebar's own appearance is not what is being verified.
    await client.open({ start: [3], others: [90], paragraphs: 40 });
    if (anchor === "none") await disableAnchoring(client);
    await activateLongEditor(client, "n3", true);
    await prepare(client, "middle");
    await client.evaluate(`verify.readEditor = (${observeEditor})("n3")`);
    await compose(client, "zh");
    const marked = await client.evaluate("verify.readEditor()");
    checkComposition(marked, { value: "zh", model: "", docked: true });
    // Two flushes: n3's card turns flat as soon as the page has two members, and n1's card is drawn once its form is ready.
    const trace = await runStep(client, `900/${anchor}/reduce/dock`, {
      name: "n1 takes over while n3 stays docked", action: "__ng.add(1)", ids: ["n1", "n3"], flushes: 2,
    });
    assert.ok(Math.abs(trace.before.scrollTop - trace.settled.scrollTop) > 1, "No change in the reading line's document position");
    const state = await client.evaluate("verify.readEditor()");
    checkComposition(state, { value: "zh", model: "", docked: true, selection: marked.selection });
    await compose(client, "中文");
    await client.drive([{ type: "中文" }]);
    await client.wait("edit returns home", 'verify.pane("n3").querySelector("textarea") === document.activeElement');
    checkCommit(await client.evaluate("verify.readEditor()"), "n3", "中文", [2, 2]);
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await runVerification(main);
