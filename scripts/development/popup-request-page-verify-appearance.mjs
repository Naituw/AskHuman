import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const output = "/tmp/rp-codex/p3-4-shots";
const filter = process.argv[2];
const pane = '.inbox-request:not([inert])';
const body = `${pane} .content`;
const note = `${pane} [data-note-reply="n2"]`;
const shotQuestion = `${pane} .ng-head[data-note-member="q1"]`;
const field = selector => `document.querySelector(${JSON.stringify(selector)})`;
const exists = selector => `!!${field(selector)}`;

await withVite(root, base => withChrome(async client => {
  const { send, evaluate, events, navigate } = client;
  const errors = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text));
  events.addEventListener("Runtime.consoleAPICalled", ({ detail }) => {
    if (detail.type === "warning" || detail.type === "error") errors.push(detail.args.map(arg => arg.value ?? arg.description).join(" "));
  });
  await send("Runtime.enable");
  const metrics = (width, height = 720) => send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
  const motion = (value) => send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value }] });
  const paint = () => evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))");
  const wait = (condition) => evaluate(`(async () => {
    const deadline = performance.now() + 5000;
    while (performance.now() < deadline) {
      if (${condition}) return;
      await new Promise(requestAnimationFrame);
    }
    throw new Error(${JSON.stringify(`Timed out: ${condition}`)});
  })()`);
  const run = steps => runScenario(client, steps, wait);
  const click = selector => run([{ click: selector }]);
  const start = async (params, width = 900) => {
    await metrics(width);
    const url = new URL("prototype/popup-note-group-live.html", base);
    url.search = new URLSearchParams(params).toString();
    await navigate(url.href);
    await wait(`${exists(`${pane} .footer`)} && __ng.calls.some(call => call.command === "popup_inbox_finish")`);
    await paint();
  };
  const shot = async name => {
    await mkdir(output, { recursive: true });
    const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
    await writeFile(join(output, `${name}.png`), Buffer.from(data, "base64"));
  };
  const log = value => process.stdout.write(`${JSON.stringify(value)}\n`);

  if (!filter || filter === "tools") {
    await motion("reduce");
    await start({ appearance: "", lang: "en" });
    const widths = await evaluate(`(() => {
      const tools = ${field(`${body} > .msg-tools[data-note-member="q1"]`)};
      const header = ${field(`${body} > .q-header[data-note-member="q1"]`)};
      const noteTools = ${field(`${body} > .msg-tools[data-note-member="n1"]`)};
      return [tools.offsetWidth, header.offsetWidth, noteTools.offsetWidth];
    })()`);
    assert.equal(widths[0], widths[1], `Q toolbar fits the note controls instead of its own row: ${widths}`);
    assert.ok(widths[2] < widths[1], `N tools unexpectedly occupy a full row: ${widths}`);
    const [questionPalette, notePalette] = await evaluate(`[
      ${field(`${shotQuestion} .note-tag`)}, ${field(`${pane} .ng-head[data-note-member="n1"] .note-tag`)}
    ].map(el => {
      const { color, backgroundColor, boxShadow } = getComputedStyle(el);
      return [color, backgroundColor, boxShadow];
    })`);
    questionPalette.forEach((color, index) => assert.notEqual(color, notePalette[index], "The question head uses the note palette"));
    await start({ appearance: "", slow: "", lang: "en" });
    await click(`${note} textarea`);
    const replyGap = await evaluate(`${field(note)}.getBoundingClientRect().top
      - ${field(`${body} > .msg-tools[data-note-member="n2"]`)}.getBoundingClientRect().bottom`);
    assert.equal(replyGap, 12, `A reply on its own line sits ${replyGap}px below the tools above it, not the 12px row gap`);
    await evaluate(`${field(`${note} textarea`)}.blur()`);
    const lastTools = `${body} > .msg-tools[data-note-end-row]`;
    await wait(exists(lastTools));
    const lastMargin = await evaluate(`getComputedStyle(${field(lastTools)}).marginBottom`);
    assert.equal(lastMargin, "4px", "The compact tools rule overrode the pure-note end-row margin");
    log({ scenario: "full-width question tools and compact note tools", widths, replyGap, lastMargin });
  }

  if (!filter || filter === "away-report") {
    // The report an Agent left when it ended its turn while the user was away has its own hue (amber) on the card, its head
    // and the sidebar's tag, and the ordinary notes beside it keep the note hue, in both themes.
    await motion("reduce");
    for (const theme of ["light", "dark"]) {
      await start({ appearance: "", lang: "en", theme, away: "2" });
      const palette = (selector, properties = ["color", "backgroundColor", "boxShadow"]) => evaluate(`(() => {
        const style = getComputedStyle(${field(selector)});
        return ${JSON.stringify(properties)}.map(property => style[property]);
      })()`);
      const differs = (report, plain, what) => report.forEach((value, index) => assert.notEqual(value, plain[index], `${theme}: ${what} uses the note palette`));
      differs(await palette(`${pane} .ng-head[data-note-member="n2"] .note-tag`), await palette(`${pane} .ng-head[data-note-member="n1"] .note-tag`), "the report's tag");
      const message = id => `${body} > .note-message[data-note-member="${id}"]`;
      const [card, plainCard] = [await palette(message("n2")), await palette(message("n1"))];
      assert.notEqual(card[1], plainCard[1], `${theme}: the report's card has the note's fill`);
      assert.notEqual(card[2], plainCard[2], `${theme}: the report's card has the note's ring`);
      const hue = await evaluate(`(() => {
        const read = (el, name) => getComputedStyle(el).getPropertyValue(name).trim();
        const root = document.documentElement;
        return {
          report: read(${field(`${pane} .ng-head[data-note-member="n2"]`)}, "--note"), away: read(root, "--away"),
          plain: read(${field(`${pane} .ng-head[data-note-member="n1"]`)}, "--note"), note: read(root, "--note"),
        };
      })()`);
      assert.ok(hue.away && hue.note && hue.away !== hue.note, `${theme}: the away hue is not a token of its own: ${JSON.stringify(hue)}`);
      assert.equal(hue.report, hue.away, `${theme}: the report's card is not the away hue`);
      assert.equal(hue.plain, hue.note, `${theme}: an ordinary note beside it changed hue`);
      // The question's row counts what came with it, one count per kind, with no tag: the colour is all that tells them apart.
      const count = kind => `[data-inbox-row="q1"] .inbox-row-count[data-kind="${kind}"]`;
      differs(await palette(count("report"), ["color"]), await palette(count("note"), ["color"]), "the sidebar's count for the report");
      if (!filter) await shot(`away-report-en-${theme}-900`);
      log({ scenario: "away report hue", theme, hue });
    }
  }

  if (!filter || filter === "arrival") {
    await motion("no-preference");
    await start({ appearance: "", slow: "", lang: "en", theme: "dark" });
    await click(await evaluate(exists(`${note} textarea`)) ? `${note} textarea` : `${note} [data-reply-primary]`);
    await run([{ type: "Retain this draft." }]);
    await evaluate(`(() => {
      const content = ${field(body)}, field = ${field(`${note} textarea`)};
      field.setSelectionRange(2, 9, "backward");
      const parent = field.parentElement, top = field.getBoundingClientRect().top, scroll = content.scrollTop;
      const animations = [];
      content.addEventListener("animationstart", e => animations.push({
        owner: e.target.dataset.noteMember ?? (e.target.matches(".todo-section") ? "todo" : null),
        name: e.animationName, transform: getComputedStyle(e.target).transform,
      }));
      window.arrivalState = () => ({
        sameContent: content === ${field(body)}, sameParent: field.parentElement === parent,
        sameField: field === ${field(`${note} textarea`)}, focus: document.activeElement === field,
        selection: [field.selectionStart, field.selectionEnd, field.selectionDirection], draft: field.value,
        dy: field.getBoundingClientRect().top - top, dscroll: content.scrollTop - scroll, animations,
      });
      __ng.calls.length = 0;
      __ng.addQuestion(1);
    })()`);
    await wait(exists(`${body} .question-status.status-loading`));
    assert.deepEqual(await evaluate("arrivalState().animations"), []);
    assert.equal(await evaluate(exists(shotQuestion)), false);
    if (!filter) await shot("slow-q-en-dark-900");
    await evaluate("__ng.release()");
    await wait(`${exists(shotQuestion)} && arrivalState().animations.length > 0`);
    await wait(`!${exists(`${body} .ng-question-enter`)}`);
    const { animations, dy, ...editor } = await evaluate("arrivalState()");
    assert.deepEqual(editor, { sameContent: true, sameParent: true, sameField: true, focus: true, selection: [2, 9, "backward"], draft: "Retain this draft.", dscroll: 0 });
    assert.ok(Math.abs(dy) <= 0.5, `Note editor moved ${dy}px`);
    assert.ok(animations.filter(a => a.owner === "q1").length >= 4, "The isolated fade did not cover the question roots");
    assert.ok(animations.some(a => a.owner === "todo"), "The question's visible Todo section did not fade with its card");
    for (const entry of animations) {
      assert.ok(entry.owner === "q1" || entry.owner === "todo");
      assert.equal(entry.name, "ng-card-fade");
      assert.equal(entry.transform, "none");
    }
    const ipc = await evaluate('__ng.calls.filter(c => c.command === "popup_inbox_activate")');
    assert.deepEqual(ipc, [
      { command: "popup_inbox_activate", args: { requestId: "n1" } },
      { command: "popup_inbox_activate", args: { requestId: "n2" } },
      { command: "popup_inbox_activate", args: { requestId: "q1", page: ["n1", "n2", "q1"] } },
    ]);
    log({ scenario: "slow Q fades in at readiness", dy, animations, ipc });
  }

  if (!filter || filter === "reduce-entry") {
    await motion("no-preference");
    await start({ appearance: "", slow: "", lang: "en" });
    await evaluate(`(() => {
      const members = new Set(), canceled = new Set();
      const scroller = ${field(body)};
      scroller.addEventListener("animationstart", event => {
        if (event.animationName === "ng-card-fade" && event.target.classList.contains("ng-question-enter")) {
          members.add(event.target);
        }
      });
      scroller.addEventListener("animationcancel", event => {
        if (event.animationName === "ng-card-fade" && members.has(event.target)) canceled.add(event.target);
      });
      window.questionFade = () => ({
        started: members.size,
        canceled: canceled.size,
        active: [...members].flatMap(el => el.getAnimations()).filter(animation => animation.animationName === "ng-card-fade").length,
      });
      __ng.addQuestion(1);
    })()`);
    await wait(exists(`${body} .question-status.status-loading`));
    await evaluate("__ng.release()");
    await wait("questionFade().started === 6");
    assert.equal(await evaluate("questionFade().active"), 6);
    await motion("reduce");
    assert.equal(await evaluate("questionFade().active"), 0, "All six in-flight Q fades must cancel under reduced motion");
    await wait(`questionFade().canceled === 6 && !${exists(`${body} .ng-question-enter`)}`);
    log({ scenario: "reducing motion cancels the question entry", ...await evaluate("questionFade()") });
  }

  if (!filter || filter === "ime") {
    await motion("reduce");
    await start({ verify: "", mixed: "", start: "3", paragraphs: "40", hold: "q1" });
    await run([{ scroll: body, deltaY: 10_000 }]);
    await wait(`${field(body)}.scrollTop === ${field(body)}.scrollHeight - ${field(body)}.clientHeight`);
    await click(`${pane} .question-pane textarea`);
    await run([{ scroll: body, deltaY: -420 }]);
    const dock = `${pane} .composer-dock-target`;
    await wait(`${field(`${dock} textarea`)} === document.activeElement`);
    await evaluate(`(() => {
      const target = ${field(dock)}, field = ${field(`${dock} textarea`)}, parent = field.parentElement;
      const composition = [], dockDepartures = [];
      for (const type of ["compositionstart", "compositionend", "blur", "focusout"]) {
        field.addEventListener(type, event => composition.push([event.type, event.isTrusted, event.data ?? null]));
      }
      new MutationObserver(records => {
        for (const { removedNodes } of records) for (const node of removedNodes) {
          if (node.contains(field)) dockDepartures.push(composition.some(event => event[0] === "compositionend"));
        }
      }).observe(target, { childList: true, subtree: true });
      window.imeState = () => ({
        sameDock: target === ${field(dock)}, docked: target.contains(field), sameParent: field.parentElement === parent,
        connected: field.isConnected, focused: document.activeElement === field, value: field.value,
        model: __ng.readCommitted("n3"), composition: [...composition], dockDepartures: [...dockDepartures],
        inputs: __ng.changes.filter(c => c.id === "n3").map(c => c.value),
      });
    })()`);
    await send("Input.imeSetComposition", { text: "zh", selectionStart: 2, selectionEnd: 2 });
    const composing = await evaluate("imeState()");
    assert.deepEqual(composing, { sameDock: true, docked: true, sameParent: true, connected: true, focused: true,
      value: "zh", model: "", composition: [["compositionstart", true, ""]], dockDepartures: [], inputs: [] });
    await evaluate("__ng.addQuestion(1)");
    await wait(exists(`${body} .question-status.status-loading`));
    assert.deepEqual(await evaluate("imeState()"), composing, "Slow Q changed the docked editor during composition");
    await evaluate("__ng.releaseReady()");
    await wait(exists(shotQuestion));
    assert.deepEqual(await evaluate("imeState()"), composing, "Ready Q changed the docked editor during composition");
    await send("Input.imeSetComposition", { text: "中文", selectionStart: 2, selectionEnd: 2 });
    await run([{ type: "中文" }]);
    await wait(`imeState().docked === false && ${field(`${pane} [data-note-reply="n3"] textarea`)} === document.activeElement`);
    const committed = await evaluate("imeState()");
    assert.equal(committed.sameDock, true);
    assert.equal(committed.sameParent, true);
    assert.equal(committed.value, "中文");
    assert.equal(committed.model, "中文");
    assert.deepEqual(committed.inputs, ["中文"]);
    assert.deepEqual(committed.composition.filter(event => event[0] === "compositionend").map(event => event[2]), ["中文"]);
    assert.deepEqual(committed.dockDepartures, [true]);
    log({ scenario: "slow Q preserves a docked native Chromium composition", composing, committed });
  }

  if (!filter || filter === "shots") {
    await motion("reduce");
    for (const lang of ["zh", "en"]) for (const theme of ["light", "dark"]) {
      await start({ appearance: "", lang, theme });
      assert.equal(await evaluate(`${field(shotQuestion)}.querySelector(".question-card-tag").textContent.trim()`), lang === "zh" ? "提问" : "Question");
      assert.equal(await evaluate(exists(`${pane} .brand-time`)), false);
      await shot(`page-${lang}-${theme}-900`);
      await click(`${note} [data-reply-primary]`);
      await run([{ type: lang === "zh" ? "是哪个提交移除了重试？我想看一下讨论。" : "Which commit removed retries? I’d like to read the discussion." }]);
      await shot(`editing-${lang}-${theme}-900`);
      await click(`${note} .ng-finish`);
      await click(`${body} [data-note-member="q1"] .option`);
      assert.equal(await evaluate(`${field(`${pane} .footer .btn-primary`)}.disabled`), false);
      await shot(`ready-${lang}-${theme}-900`);
    }
    await start({ appearance: "", lang: "en" }, 420);
    const narrow = await evaluate(`(() => {
      const footer = ${field(`${pane} .footer`)}, right = footer.lastElementChild.getBoundingClientRect().right;
      return { width: footer.clientWidth, right, viewport: innerWidth };
    })()`);
    assert.ok(narrow.width < 520 && narrow.right <= narrow.viewport, `The narrow footer clips its last button: ${JSON.stringify(narrow)}`);
    await shot("footer-en-light-420");
    await start({ appearance: "", lang: "zh", mini: "" });
    await click(`${pane} .btn-later`);
    await wait(exists('.inbox-root[data-view="collapsed"][data-settled="yes"]'));
    const mini = await evaluate(`(() => {
      const bounds = ${field(".mini-ring")}.getBoundingClientRect();
      return { width: Math.ceil(bounds.width), height: Math.ceil(bounds.height) };
    })()`);
    assert.equal(mini.width, 320);
    await metrics(mini.width, mini.height);
    await paint();
    assert.ok(await evaluate(`!!document.querySelector('[data-inbox-row="q1"]')`));
    await shot("mini-zh-light-320");
    log({ scenario: "appearance captures", expanded: 12, narrow, mini, output });
  }
  assert.deepEqual(errors, []);
}));
