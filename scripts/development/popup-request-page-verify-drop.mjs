import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const output = "/tmp/rp-codex/p3-4c2-shots";
const pane = ".inbox-request:not([inert])";
const noteReply = id => pane + ` [data-note-reply="${id}"]`;
const note = noteReply("n1");
const editor = note + " textarea";
const noteMessage = pane + ' .note-message[data-note-member="n1"]';
const secondNoteMessage = pane + ' .note-message[data-note-member="n2"]';
const third = pane + ' .q-card[data-note-member="q1"][data-q-index="2"]';
const field = selector => `document.querySelector(${JSON.stringify(selector)})`;
const selected = process.argv[2];
const paths = ["/tmp/verification-report.pdf"];

await withVite(root, base => withChrome(async client => {
  const { evaluate, send, navigate, events } = client;
  const errors = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text));
  events.addEventListener("Runtime.consoleAPICalled", ({ detail }) => {
    if (["warning", "error"].includes(detail.type)) errors.push(detail.args.map(arg => arg.value ?? arg.description).join(" "));
  });
  await send("Runtime.enable");
  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 720, deviceScaleFactor: 1, mobile: false });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  const wait = condition => evaluate(`(async () => {
    const deadline = performance.now() + 5000;
    while (performance.now() < deadline) {
      if (${condition}) return;
      await new Promise(requestAnimationFrame);
    }
    throw new Error(${JSON.stringify("Timed out: " + condition)});
  })()`);
  async function prepare(strict, lang, theme, notesOnly) {
    const url = new URL("prototype/popup-note-group-live.html", base);
    url.search = new URLSearchParams({ dropCheck: "", lang, theme,
      ...(strict ? { strict: "" } : {}), ...(notesOnly ? { notesOnly: "" } : {}) }).toString();
    await navigate(url.href);
    await wait(`${field(notesOnly ? secondNoteMessage : third)} && __ng.calls.some(call => call.command === "popup_inbox_finish")`);
  }
  async function point(selector) {
    return evaluate(`(() => {
      const target = ${field(selector)};
      const content = target.closest(".content");
      const viewport = content.getBoundingClientRect();
      const box = target.getBoundingClientRect();
      const inset = Math.min(20, box.height / 2);
      if (box.top + inset > viewport.bottom - 70) content.scrollTop += box.top + inset - viewport.bottom + 70;
      const shown = target.getBoundingClientRect();
      const x = Math.floor(shown.left + shown.width / 2);
      const y = Math.floor(shown.top + inset);
      if (!target.contains(document.elementFromPoint(x, y))) throw new Error("Expected a real hit on the drop surface");
      return { x, y };
    })()`);
  }
  const drag = (type, position) => evaluate(`__TAURI_INTERNALS__.invoke("plugin:event|emit", {
    event: "tauri://drag-${type}", payload: { paths: ${JSON.stringify(paths)}, position: ${JSON.stringify(position)} }
  })`);
  const calls = names => evaluate(`__ng.calls.filter(call => ${JSON.stringify(names)}.includes(call.command))`);
  const ledger = () => calls(["popup_inbox_activate", "popup_show_window", "popup_inbox_layout"]);
  // Every card wearing a drop mark: a question card is marked itself, a note card (a run of elements) by its own frame.
  const marks = () => evaluate(`Array.from(document.querySelectorAll(${JSON.stringify(pane + " [data-drop-label]")}))
    .map(el => el.matches(".ng-drop")
      ? [el.getAttribute("data-drop-frame"), "frame", el.getAttribute("data-drop-label"),
        getComputedStyle(el.firstElementChild).outlineStyle, getComputedStyle(el, "::after").content, getComputedStyle(el).position]
      : [el.getAttribute("data-note-member"), el.getAttribute("data-q-index"), el.getAttribute("data-drop-label"),
        getComputedStyle(el, "::before").outlineStyle, getComputedStyle(el, "::after").content, getComputedStyle(el).position])`);
  // How far the frame of a note card stands off the run of elements the card is made of, on each side.
  const standoff = id => evaluate(`(() => {
    const frame = document.querySelector(${JSON.stringify(`${pane} [data-drop-frame="${id}"]`)});
    const run = Array.from(document.querySelector(${JSON.stringify(pane + " .content")}).querySelectorAll(
      ':scope > [data-note-member="${id}"], :scope > [data-note-drop-member="${id}"]')).map(el => el.getBoundingClientRect());
    const box = frame.getBoundingClientRect();
    return { elements: run.length >= 2, top: Math.round(Math.min(...run.map(r => r.top)) - box.top),
      left: Math.round(Math.min(...run.map(r => r.left)) - box.left), right: Math.round(box.right - Math.max(...run.map(r => r.right))),
      bottom: Math.round(box.bottom - Math.max(...run.map(r => r.bottom))) };
  })()`);
  async function shot(name) {
    await mkdir(output, { recursive: true });
    const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
    await writeFile(join(output, name + ".png"), Buffer.from(data, "base64"));
  }
  const variants = [
    ["a", false, false, third], ["b", false, true, third],
    ["c", true, false, third], ["d", true, true, third],
    ["e", false, false, noteMessage],
    ["f", false, true, secondNoteMessage, true],
  ];
  let tested = 0;
  let scrolled = 0;
  for (const [scenario, strict, focused, target, notesOnly = false] of variants) {
    if (selected && selected !== scenario) continue;
    for (const lang of ["zh", "en"]) for (const theme of ["light", "dark"]) {
      await prepare(strict, lang, theme, notesOnly);
      if (focused) {
        await runScenario(client, [{ click: note + " [data-reply-primary]" }], wait);
        await wait(`${field(editor)} === document.activeElement`);
      } else {
        await evaluate("document.activeElement.blur()");
      }
      const intoNote = target !== third;
      const targetId = intoNote ? notesOnly ? "n2" : "n1" : "q1";
      const aimed = intoNote ? noteReply(targetId) : third;
      const position = await point(target);
      const snapshots = await ledger();
      await evaluate(`window.dropSurface = { pane: ${field(pane)}, content: ${field(pane + " .content")},
        reply: ${field(note)}, input: ${field(editor)}, focused: document.activeElement }`);
      if (intoNote) assert.equal(await evaluate(field(aimed) + ".dataset.replyState"), "quiet");
      await drag("enter", position);
      if (strict) {
        await wait('document.querySelector(".inbox-root").dataset.dragging === "yes"');
        assert.deepEqual(await marks(), []);
      } else {
        const text = intoNote ? (lang === "zh" ? "松手添加到这条留言" : "Release to add to this note")
          : (lang === "zh" ? "松手添加到第 3 题" : "Release to add to question 3");
        await wait(field(intoNote ? pane + ` [data-drop-frame="${targetId}"]` : aimed + "[data-drop-label]"));
        assert.deepEqual(await marks(), [[targetId, intoNote ? "frame" : "2", text, "dashed", JSON.stringify(text), intoNote ? "absolute" : "relative"]]);
        if (intoNote) {
          assert.deepEqual(await standoff(targetId), { elements: true, top: 8, left: 8, right: 8, bottom: 8 });
          // The frame follows its card when the page scrolls under it (a short page has nothing to scroll).
          const moved = await evaluate(`(() => {
            const content = ${field(pane + " .content")};
            const before = content.scrollTop;
            content.scrollTop = before + 24;
            return content.scrollTop - before;
          })()`);
          await evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))");
          assert.deepEqual(await standoff(targetId), { elements: true, top: 8, left: 8, right: 8, bottom: 8 });
          await evaluate(`${field(pane + " .content")}.scrollTop -= ${moved}`);
          await evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))");
          scrolled += moved;
        }
        assert.equal(await evaluate(field(pane + " .drop-hint") + " === null"), true);
        await shot(`${scenario}-${lang}-${theme}-900`);
      }
      await drag("drop", position);
      await wait('__ng.calls.some(call => call.command === "popup_drop_log" && call.args.entry.action === "drop")');
      const [{ args: { entry } }] = (await calls(["popup_drop_log"])).filter(call => call.args.entry.action === "drop");
      assert.deepEqual([entry.requestId, entry.target, entry.outcome, entry.paths],
        [targetId, "card", strict ? "not_accepting" : "added", paths]);
      if (strict) {
        await wait(field(".inbox-notice"));
        assert.match(await evaluate(field(".inbox-notice") + ".textContent"),
          lang === "zh" ? /不接收附件/ : /does not take attachments/);
        assert.equal(await evaluate("document.querySelectorAll('.reply-file').length"), 0);
        await shot(`${scenario}-${lang}-${theme}-900`);
      } else {
        const destination = aimed + " .rf-name";
        await wait(field(destination));
        assert.equal(await evaluate(field(destination) + ".textContent"), "verification-report.pdf");
        assert.equal(await evaluate("document.querySelectorAll('.reply-file').length"), 1);
        if (intoNote) assert.equal(await evaluate(field(aimed) + ".dataset.replyState"), "waiting");
      }
      assert.deepEqual(await ledger(), snapshots);
      assert.equal(await evaluate(`dropSurface.pane === ${field(pane)} && dropSurface.content === ${field(pane + " .content")}
        && dropSurface.reply === ${field(note)} && (${intoNote && !focused} || dropSurface.input === ${field(editor)})
        && dropSurface.focused === document.activeElement`), true);
      assert.deepEqual(await calls(["submit_popup", "cancel_popup"]), []);
      tested++;
    }
  }
  assert.deepEqual(errors, []);
  assert.ok(selected || scrolled > 0, "Expected at least one scenario whose page scrolls under the frame");
  process.stdout.write(JSON.stringify({ scenarios: tested, scrolledPx: scrolled, screenshots: output, consoleErrors: errors.length }) + "\n");
}));
