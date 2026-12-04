import assert from "node:assert/strict";
import { runVerification } from "./popup-note-group-verify-browser.mjs";
import { disableAnchoring, observeScrollWrites } from "./popup-note-group-verify-scroll.mjs";

function prepareReading(position) {
  const content = verify.content();
  const note = [...content.querySelectorAll(".note-message")].at(-1);
  // Keep focus on a persistent control without making the inactive reply dock.
  const focused = content.querySelector(".msg-tools button");
  focused.focus({ preventScroll: true });
  content.scrollTop = position === "bottom" ? content.scrollHeight
    : position === "middle" ? Math.round((content.scrollHeight - content.clientHeight) / 2) : 0;

  verify.armReading = () => {
    const visible = content.getBoundingClientRect();
    const paragraphs = [...note.querySelectorAll("p")];
    const lines = position === "bottom" ? paragraphs.reverse() : paragraphs;
    const range = document.createRange();
    const text = lines.map(p => p.firstChild).find(node => {
      const offset = position === "bottom" ? node.length - 1 : 0;
      range.setStart(node, offset);
      range.setEnd(node, offset + 1);
      const { top, bottom } = range.getBoundingClientRect();
      return top < visible.bottom && bottom > visible.top;
    });
    if (!text) throw new Error("No visible reading line");
    const focus = [];
    for (const type of ["blur", "focusout", "focusin"]) {
      document.addEventListener(type, event => focus.push(event.type), true);
    }
    verify.writes = [];
    verify.readGeometry = () => ({
      y: range.getBoundingClientRect().top, scrollTop: content.scrollTop,
      max: content.scrollHeight - content.clientHeight,
    });
    verify.readReading = () => ({
      ...verify.readGeometry(),
      sameContent: verify.content() === content,
      sameText: range.startContainer === text && text.isConnected,
      focused: document.activeElement === focused,
      focus: [...focus],
      writes: verify.writes.map(write => write.value),
      roots: [...content.children].map(el => [el.className, el.dataset.noteMember ?? "", el.getBoundingClientRect().height]),
    });
  };
}

function watchPromotionFooter() {
  const footer = verify.visit().querySelector(".popup-main > .footer");
  const action = footer.querySelector(".note-send");
  const label = [...action.childNodes].find(node => node.nodeType === Node.TEXT_NODE && node.nodeValue.trim());
  verify.readPromotionFooter = () => ({
    sameFooter: verify.visit().querySelector(".popup-main > .footer") === footer,
    sameAction: action.parentElement === footer,
    sameLabel: label.parentElement === action,
    label: label.nodeValue.trim(),
    disabled: action.disabled,
  });
}

function checkReading(before, held, ready, label, lateNote) {
  for (const snapshot of [before, held, ready]) {
    assert.ok(snapshot.sameContent && snapshot.sameText, `${label}: reading nodes replaced`);
    assert.ok(snapshot.focused, `${label}: focus left the note's tools`);
    assert.deepEqual(snapshot.focus, [], `${label}: focus moved`);
  }
  assert.ok(held.writes.length <= (lateNote ? 1 : 0), `${label}: unexpected writes while held`);
  assert.ok(ready.writes.length - held.writes.length <= 1, `${label}: more than one scrollTop write for readiness`);
  assert.ok(Math.abs(held.y - before.y) <= 0.5, `${label} held: reading line moved by ${held.y - before.y} px`);
  const delta = ready.y - before.y;
  const ideal = ready.scrollTop + delta;
  const clamp = Math.max(0, Math.min(ready.max, ideal));
  assert.ok(Math.abs(clamp - ready.scrollTop) <= 0.5,
    `${label} ready: reading line moved by ${delta} px (scrollTop ${ready.scrollTop}, required ${ideal}, range 0–${ready.max})`);
}

await runVerification(async client => {
  const { base, send, navigate, wait, evaluate } = client;
  await send("Page.addScriptToEvaluateOnNewDocument", { source: `(${observeScrollWrites})();` });
  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 720, deviceScaleFactor: 2, mobile: false });
  const paint = () => evaluate("(async () => { await verify.paint(); await verify.paint(); })()");
  const layoutFinished = '__ng.calls.findLastIndex(c => c.command === "popup_inbox_finish") > __ng.calls.findLastIndex(c => c.command === "popup_inbox_layout")';
  const failures = [];
  const fixture = process.argv[2];
  for (const motion of ["reduce", "no-preference"]) {
    await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: motion }] });
    for (const anchoring of ["auto", "none"]) {
      for (const [kind, hold, action, readyCard, start = "2,90"] of [
        ["tall", "q1", "__ng.addQuestion(1)", '.q-card[data-note-member="q1"][data-q-index="7"]'],
        ["short", "q1", "__ng.addQuestion(1)", '.question-pane[data-note-member="q1"]'],
        ["late-note", "n4", "__ng.add(4)", '.ng-head[data-note-member="n4"]'],
        ["multi-tall", "q1", "__ng.addQuestion(1)", '.q-card[data-note-member="q1"][data-q-index="7"]', "1,2,3,90"],
        ["multi-short", "q1", "__ng.addQuestion(1)", '.question-pane[data-note-member="q1"]', "1,2,3,90"],
        ["multi-tall-ready", null, "__ng.addQuestion(1)", '.q-card[data-note-member="q1"][data-q-index="7"]', "1,2,3,90"],
        ["multi-short-ready", null, "__ng.addQuestion(1)", '.question-pane[data-note-member="q1"]', "1,2,3,90"],
      ]) {
        if (fixture && kind !== fixture) continue;
        const multi = kind.startsWith("multi-");
        const short = kind.includes("short");
        for (const position of multi || kind === "late-note" ? ["bottom"] : ["bottom", "middle", "top"]) {
          const label = `${kind}/${position}/${anchoring}/${motion}`;
          // The bystander keeps the sidebar present and the main column the same width.
          const url = new URL("prototype/popup-note-group-live.html", base);
          url.search = new URLSearchParams({ verify: "", mixed: "", start, paragraphs: "60",
            ...(hold ? { hold } : {}), ...(short ? { questionCount: "1" } : {}) });
          await navigate(url.href);
          await wait("settled initial notes", `verify.visit()?.dataset.inboxRequest === "n${start.split(",")[0]}" && ${layoutFinished}
            && verify.content().querySelectorAll(".note-message").length === ${start.split(",").length - 1}
            && verify.content().querySelectorAll(".note-message p").length >= 60 && verify.content().querySelector(".todo-section")`);
          if (anchoring === "none") await disableAnchoring(client);
          await evaluate(`(${prepareReading})(${JSON.stringify(position)})`);
          await paint();
          await evaluate("verify.armReading()");
          const before = await evaluate("verify.readReading()");
          if (multi) await evaluate(`(${watchPromotionFooter})()`);
          assert.equal(await evaluate("getComputedStyle(verify.content()).overflowAnchor"), anchoring, label);
          if (position === "bottom") assert.equal(before.scrollTop, before.max, label);
          await evaluate(action);
          let held = before;
          const footers = [];
          if (hold) {
            await wait("held init and host layout", `__ng.calls.some(c => c.command === "popup_init" && c.args.requestId === "${hold}")
              && ${layoutFinished} && ${kind === "late-note" ? "true" : 'verify.content().querySelector(".question-status[role=status]")'}`);
            await paint();
            held = await evaluate("verify.readReading()");
            if (multi) footers.push(await evaluate("verify.readPromotionFooter()"));
            await evaluate("__ng.releaseReady()");
          }
          await wait("member ready and entry motion finished", `verify.content().querySelector(${JSON.stringify(readyCard)})
            && ${layoutFinished} && !verify.content().getAnimations({ subtree: true }).some(a => a.playState === "running" && Number.isFinite(a.effect.getComputedTiming().endTime))`);
          await paint();
          const ready = await evaluate("verify.readReading()");
          if (multi) footers.push(await evaluate("verify.readPromotionFooter()"));
          const shifts = [held.y - before.y, ready.y - before.y];
          const impossible = [held, ready].map(({ y, scrollTop, max }) => y - before.y + scrollTop).map((ideal, i) =>
            ideal < -0.5 || ideal > [held.max, ready.max][i] + 0.5);
          console.log(JSON.stringify({ label, shifts, impossible, before, held, ready, ...(multi ? { footers } : {}) }));
          try {
            checkReading(before, held, ready, label, kind === "late-note");
            if (multi) {
              for (const snapshot of footers) {
                assert.ok(snapshot.sameFooter && snapshot.sameAction && snapshot.sameLabel,
                  `${label}: the footer, its action, and the action's text must survive promotion`);
              }
              assert.ok(shifts.every(shift => Math.abs(shift) <= 0.5), label);
              if (hold) {
                assert.equal(footers[0].disabled, true, label);
                assert.equal(footers[0].label, short ? "发送" : "提交", label);
              }
              assert.equal(footers.at(-1).label, short ? "发送" : "下一个", label);
            }
            if (kind === "late-note") {
              const heads = snapshot => snapshot.roots.filter(([classes]) => classes === "ng-head").map(([, id]) => id);
              assert.deepEqual(heads(held), ["n2"], label);
              assert.deepEqual(heads(ready), ["n2", "n4"], label);
              assert.ok(shifts.every(shift => Math.abs(shift) <= 0.5), label);
            }
          } catch (error) {
            failures.push(error.message);
          }
        }
      }
    }
  }
  for (const [kind, index, sequence, rows] of [
    ["newer-after-question", 3, 102, ["q1", "n3"]],
    ["delayed-older-above-question", 1, 1, ["q1"]],
  ]) {
    if (fixture && kind !== fixture) continue;
    const url = new URL("prototype/popup-note-group-live.html", base);
    url.search = new URLSearchParams({ verify: "", mixed: "", start: "2,q1", paragraphs: "60" });
    await navigate(url.href);
    await wait("settled question page", `verify.visit()?.dataset.inboxRequest === "q1" && ${layoutFinished}
      && verify.content().querySelector('[data-note-member="n2"].note-message')`);
    await disableAnchoring(client);
    await evaluate(`(${prepareReading})("middle")`);
    await paint();
    await evaluate("verify.armReading()");
    const before = await evaluate("verify.readReading()");
    const sidebar = '[...document.querySelectorAll(".inbox-row")].map(row => row.dataset.inboxRow)';
    assert.deepEqual(await evaluate(sidebar), ["q1"]);
    await evaluate(`__ng.add(${index}, ${sequence})`);
    await wait("arrival", kind === "newer-after-question"
      ? `document.querySelector('[data-inbox-row="n3"]') && ${layoutFinished}`
      : `verify.content().querySelector('.ng-head[data-note-member="n1"]') && ${layoutFinished}`);
    await paint();
    const after = await evaluate("verify.readReading()");
    assert.deepEqual(await evaluate(sidebar), rows);
    assert.ok(after.sameContent && after.sameText && after.focused, kind);
    assert.deepEqual(after.focus, []);
    const shift = after.y - before.y;
    if (kind === "newer-after-question") {
      assert.equal(shift, 0);
      assert.equal(after.scrollTop, before.scrollTop);
      assert.deepEqual(after.writes, []);
      assert.deepEqual(after.roots, before.roots);
    } else {
      assert.ok(Math.abs(shift) <= 0.5, `Reading line moved by ${shift} px`);
      assert.ok(after.scrollTop > before.scrollTop);
      assert.equal(after.writes.length, 1);
    }
    console.log(JSON.stringify({ label: kind, shift, rows, before: before.scrollTop, after: after.scrollTop, writes: after.writes }));
  }
  assert.deepEqual(failures, [], failures.join("\n"));
});
