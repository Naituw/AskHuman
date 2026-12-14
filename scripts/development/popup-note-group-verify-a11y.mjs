import assert from "node:assert/strict";
import { mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import { parse } from "vue/compiler-sfc";
import { runVerification } from "./popup-note-group-verify-browser.mjs";
import { VISIBLE } from "./popup-note-group-verify-ime.mjs";

const checks = (selector, name, role = "button", expanded) => ({ selector, name, role, expanded });
const ghost = checks(".ng-ghost", "回复这条", "button", false);
const copy = checks(".mt-btn:has(.mt-copy)", "复制 Message");
const source = checks(".mt-btn:not(:has(.mt-copy))", "查看源码");
const picture = checks(".img-btn", "添加图片");
const editor = checks("textarea", "回复这条留言", "textbox");
const finish = checks(".ng-finish", "完成 ⌘↵");
const reply = "回滚已核对";
const bubble = checks(".ng-bubble-text", reply, "button", false);
const edit = checks(".ng-bubble-actions button:first-child", "修改", "button", false);
const clear = checks(".ng-bubble-actions button:last-child", "删除这条回复");

function controls(member, ...entries) {
  return entries.map(entry => ({ ...entry, member }));
}
function card(index, waiting = false) {
  const files = index === 2
    ? ["report.md", "details.txt"].map((file, i) =>
      checks(`[data-attachment-index="${i}"]`, `/tmp/n2/${file}`, "group"))
    : [];
  return controls(`n${index}`, copy, source, checks("a", `Review note ${index}`, "link"),
    ...files, ...(waiting ? [bubble, edit, clear] : [ghost]));
}

function locate({ member, selector }) {
  return member ? `${VISIBLE} [data-note-member="${member}"] ${selector}` : `${VISIBLE} ${selector}`;
}
const axName = node => node?.name?.value.replaceAll("\u2060", "").trim();
function axProperty(node, name) {
  return node.properties?.find(property => property.name === name)?.value.value;
}

async function assertSourceOrder() {
  const popup = new URL("../../src/views/popup/", import.meta.url);
  const files = (await readdir(popup)).filter(name => /\.(vue|css)$/.test(name)).map(name => new URL(name, popup));
  files.push(...["views/PopupInboxView.vue", "components/MarkdownContent.vue", "styles/base.css", "styles/controls.css"]
    .map(name => new URL(`../../src/${name}`, import.meta.url)));
  for (const file of files) {
    const text = await readFile(file, "utf8");
    let source = text;
    if (file.pathname.endsWith(".vue")) {
      const { descriptor } = parse(text);
      source = [descriptor.template?.content, ...descriptor.styles.map(style => style.content)].join("\n");
    }
    source = source.replace(/\/\*[\s\S]*?\*\/|<!--[\s\S]*?-->/g, "");
    // The workspace also orders footer buttons and recommendation badges outside the note cards.
    const styles = file.pathname.endsWith("/workspace.css")
      ? source.split("}").filter(rule => /\.(ng-|note-(?!footer))/.test(rule)).join("}")
      : source;
    assert.doesNotMatch(styles, /(?:^|[;{]|style=["'])\s*order\s*:/m, `${file.pathname}: CSS order`);
    assert.doesNotMatch(source, /\btabindex\s*=\s*["']\s*\+?[1-9]\d*\s*["']/i, `${file.pathname}: positive tabindex`);
  }
}

await assertSourceOrder();
await runVerification(async client => {
  const { send, evaluate, drive, wait, open, navigate, base } = client;
  await send("Emulation.setFocusEmulationEnabled", { enabled: true });
  await send("DOM.enable");
  await send("Accessibility.enable");
  const tab = reverse => drive([{ key: reverse ? "Shift+Tab" : "Tab" }]);
  const text = str => JSON.stringify(str);
  const content = `${VISIBLE} .content`;
  const nextCard = card(3)[0];

  async function axTree() {
    return (await send("Accessibility.getFullAXTree")).nodes;
  }

  async function backendNode(expression) {
    const { result } = await send("Runtime.evaluate", { expression, objectGroup: "note-a11y" });
    const { node } = await send("DOM.describeNode", { objectId: result.objectId });
    return node.backendNodeId;
  }

  async function at(label, expected) {
    const matched = await evaluate(`document.activeElement.matches(${text(locate(expected))})`);
    const id = await backendNode("document.activeElement");
    const node = (await axTree()).find(node => node.backendDOMNodeId === id && !node.ignored);
    const actual = node && { name: axName(node), role: node.role.value, expanded: axProperty(node, "expanded") };
    const { name, role, expanded } = expected;
    assert.ok(matched, `${label}: expected ${expected.member ?? "page"} ${expected.selector}, got ${JSON.stringify(actual)}`);
    assert.deepEqual(actual, { name, role, expanded }, `${label}: ${expected.member ?? "page"} ${expected.selector}`);
    return { member: expected.member, ...actual };
  }

  async function walk(label, entries, reverse) {
    const sequence = [];
    for (const [i, step] of entries.entries()) {
      await tab(reverse);
      sequence.push(await at(`${label} Tab ${i + 1}`, step));
    }
    console.log(JSON.stringify({ label, sequence }));
  }

  async function openPage(holdSubmit) {
    await open({ start: [1, 2, 3], others: [90], controls: "", holdSubmit });
    await wait("three links and two attachments without a Todo picker", `
      verify.content().querySelectorAll(".note-message a").length === 3 &&
      verify.content().querySelectorAll(".attachment").length === 2 &&
      !verify.content().querySelector(".todo-toggle")
    `);
    await drive([{ key: "Escape" }]);
    await wait("all replies quiet", 'verify.content().querySelectorAll("[data-reply-state=quiet]").length === 3');
  }

  async function openMiddle() {
    await drive([{ click: locate(controls("n2", ghost)[0]) }]);
    await wait("non-representative n2 editor", 'verify.visit().dataset.inboxRequest === "n1" && verify.editor("n2") === document.activeElement');
  }

  async function auditTree(entries) {
    const selectors = [VISIBLE, content, ...[1, 2, 3].map(i => `${content} > .ng-head[data-note-member="n${i}"]`), ...entries.map(locate)];
    const ids = [];
    for (const selector of selectors) ids.push(await backendNode(`document.querySelector(${text(selector)})`));
    const [visitId, contentId, ...rest] = ids;
    const heads = rest.slice(0, 3);
    const controls = rest.slice(3);
    const nodes = await axTree();
    const byId = new Map(nodes.map(node => [node.nodeId, node]));
    function exposedTree(node, exposed = []) {
      if (!node.ignored) exposed.push(node);
      for (const id of node.childIds ?? []) exposedTree(byId.get(id), exposed);
      return exposed;
    }
    const visitNodes = exposedTree(nodes.find(node => node.backendDOMNodeId === visitId));
    const contentNodes = exposedTree(nodes.find(node => node.backendDOMNodeId === contentId));
    assert.deepEqual(nodes.filter(node => !node.ignored && node.role.value === "banner"), [], "unexpected banner landmark");
    assert.deepEqual(heads.map(id => visitNodes.find(node => node.backendDOMNodeId === id)?.role.value),
      ["sectionheader", "sectionheader", "sectionheader"], "card head roles");
    const focusables = contentNodes.filter(node => axProperty(node, "focusable"));
    assert.deepEqual(focusables.map(node => node.backendDOMNodeId), controls, "AX focusable reading order");
    const visitFocusables = visitNodes.filter(node => axProperty(node, "focusable"));
    for (const node of visitFocusables) assert.ok(axName(node), `unnamed ${node.role.value} (DOM ${node.backendDOMNodeId})`);
    const emptyGroups = visitNodes.filter(node => node.role.value === "group" && !node.childIds?.length);
    assert.deepEqual(emptyGroups, [], "empty groups");
    await send("Runtime.releaseObjectGroup", { objectGroup: "note-a11y" });
    console.log(JSON.stringify({ ax: { banners: 0, heads: heads.length, contentFocusables: focusables.length, namedFocusables: visitFocusables.length, emptyGroups: 0 } }));
  }

  async function visualOrder(entries) {
    const measurements = await evaluate(`(() => {
      const elements = ${text(entries.map(locate))}.map(selector => document.querySelector(selector));
      const rect = el => { const { x, y, right, bottom } = el.getBoundingClientRect(); return { x, y, right, bottom }; };
      return {
        boxes: elements.map(rect),
        reordered: [...verify.content().querySelectorAll("*")].filter(el => el.tabIndex > 0 || getComputedStyle(el).order !== "0").map(el => el.outerHTML.slice(0, 160)),
      };
    })()`);
    assert.deepEqual(measurements.reordered, [], "positive tabindex or CSS order");
    for (let i = 1; i < entries.length; i++) {
      const before = entries[i - 1], after = entries[i];
      const a = measurements.boxes[i - 1], b = measurements.boxes[i];
      if (a.y < b.bottom && b.y < a.bottom) {
        assert.ok(a.right <= b.x, `${before.selector} must be left of ${after.selector}`);
      } else {
        assert.ok(a.bottom <= b.y, `${before.selector} must be above ${after.selector}`);
      }
    }
  }

  for (const waiting of [false, true]) {
    await openPage();
    if (waiting) {
      await openMiddle();
      await drive([{ type: reply }, { key: "Meta+Enter" }]);
      await wait("n2 waiting", 'verify.pane("n2").dataset.replyState === "waiting"');
    }
    const entries = [...card(1), ...card(2, waiting), ...card(3)];
    await visualOrder(entries);
    await auditTree(entries);
    const previous = await evaluate(`(() => {
      const button = [...verify.visit().querySelectorAll(".navbar button")].filter(el => !el.disabled && el.getClientRects().length).at(-1);
      button.focus();
      return button === document.activeElement;
    })()`);
    assert.equal(previous, true, "seed the tab traversal before the first card");
    await walk(waiting ? "waiting forward" : "quiet forward", entries);
    await tab(false);
    await at("after last reply", { ...checks(".btn-later", "稍后回答"), member: null });
    await walk(waiting ? "waiting reverse" : "quiet reverse", entries.toReversed(), true);
  }

  for (const filled of [false, true]) for (const reverse of [false, true]) {
    await openPage();
    await openMiddle();
    if (filled) await drive([{ type: reply }]);
    const label = `${filled ? "filled" : "empty"} editor ${reverse ? "reverse" : "forward"}`;
    console.log(JSON.stringify({ label, initial: await at(label, controls("n2", editor)[0]) }));
    const beforeEditor = card(2).slice(0, -1);
    const exit = reverse ? beforeEditor.at(-1) : nextCard;
    const steps = reverse ? [exit] : [...controls("n2", ...(filled ? [finish, picture] : [picture])), exit];
    await walk(label, steps, reverse);
    const state = filled ? "waiting" : "quiet";
    assert.equal(await evaluate('verify.pane("n2").dataset.replyState'), state, label);
    await walk(`${label} continues`, reverse ? [beforeEditor.at(-2)] : controls("n3", source), reverse);
    await walk(`${label} returns after folding`, [
      exit,
      controls("n2", filled ? reverse ? bubble : clear : ghost)[0],
    ], !reverse);
  }

  await openPage("n1");
  await drive([{ click: `${VISIBLE} .note-send` }]);
  await wait("n1 submitting", 'verify.content().querySelector("[data-note-member=n1][data-sent]")');
  const sent = await evaluate(`[...verify.content().querySelectorAll(":scope > [data-note-member=n1]")].map(root => {
    const { x, y, width, height } = root.getBoundingClientRect();
    const hit = document.elementFromPoint(x + width / 2, y + height / 2);
    return [root.hasAttribute("data-sent"), getComputedStyle(root).pointerEvents, hit !== null && !root.contains(hit)];
  })`);
  assert.deepEqual(sent, Array.from({ length: 3 }, () => [true, "none", true]), "all n1 sent roots ignore pointer input");
  const nodes = await axTree();
  for (const expected of card(1)) {
    const id = await backendNode(`document.querySelector(${text(locate(expected))})`);
    const node = nodes.find(node => node.backendDOMNodeId === id && !node.ignored);
    assert.equal(axName(node), expected.name, `sending: AX still exposes ${expected.selector}`);
  }
  console.log(JSON.stringify({ sending: { noPointerRoots: sent.length, axIncludesSentContent: true } }));
  const button = `${content} > .question-skip`;
  const question = `${content} [data-note-member=q1]`;
  const answer = `${question}.question-pane textarea`;
  const heldNote = `${content} [data-note-reply=n2] textarea`;
  const actualFocus = () => evaluate("document.activeElement.outerHTML.slice(0, 180)");
  const focused = async (selector, label) => {
    assert.equal(await evaluate(`document.activeElement.matches(${text(selector)})`), true, `${label}: ${await actualFocus()}`);
  };
  async function openMixed(options = {}) {
    const url = new URL("prototype/popup-note-group-live.html", base);
    url.search = new URLSearchParams({ footerCheck: "", lang: "en", theme: "light", ...options }).toString();
    await navigate(url.href);
    await wait("ready footer fixture", 'window.__ng?.calls.some(call => call.command === "popup_inbox_finish") && verify.visit()?.querySelector(".footer")');
    await evaluate("verify.paint()");
  }

  async function tabIntoContent() {
    await evaluate(`(() => {
      const navbar = verify.visit().querySelector(".navbar");
      [...navbar.querySelectorAll("button")].filter(el => !el.disabled && el.getClientRects().length).at(-1).focus();
      verify.content().scrollTop = 0;
    })()`);
    await tab(false);
  }

  async function enterContent(name) {
    await tabIntoContent();
    await focused(button, "first Tab in content");
    await at("skip button AX", checks(".content > .question-skip", name));
  }
  async function pressEnter() {
    const key = { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 };
    await send("Input.dispatchKeyEvent", { ...key, type: "keyDown", text: "\r", unmodifiedText: "\r" });
    await send("Input.dispatchKeyEvent", { ...key, type: "keyUp" });
  }
  async function pressSpace() {
    const key = { key: " ", code: "Space", windowsVirtualKeyCode: 32 };
    await send("Input.dispatchKeyEvent", { ...key, type: "rawKeyDown" });
    await send("Input.dispatchKeyEvent", { ...key, type: "keyUp" });
  }
  async function insideScroller(selector) {
    const visible = await evaluate(`(() => {
      const field = document.querySelector(${text(selector)}).getBoundingClientRect();
      const page = verify.content().getBoundingClientRect();
      return field.bottom > page.top && field.top < page.bottom;
    })()`);
    assert.equal(visible, true, `${selector} is scrolled into view`);
  }
  const terminalIpc = () => evaluate('__ng.calls.filter(call => ["submit_popup", "cancel_popup"].includes(call.command))');
  const output = process.env.POPUP_A11Y_SHOTS;
  if (output) await mkdir(output, { recursive: true });

  for (const [lang, theme, name, activate] of [
    ["en", "light", "Go to question", pressEnter],
    ["zh", "dark", "跳到提问", pressSpace],
  ]) {
    await openMixed({ lang, theme, long: "", bareEnter: "" });
    await wait("mixed answer field", `document.querySelector(${text(answer)})`);
    const rowId = await backendNode('document.querySelector("[data-inbox-row=q1]")');
    const row = (await axTree()).find(node => node.backendDOMNodeId === rowId && !node.ignored);
    assert.equal(row.role.value, "button");
    assert.match(row.name.value, lang === "en"
      ? /^2 notes and 1 question: Add the idempotency key now\?.*Review the pairing timeout/
      : /^共 2 条留言和 1 个提问：.*要现在加幂等键吗？.*核对配对接口的超时处理/);
    const rest = await evaluate(`(() => {
      const scroller = verify.content(), skip = document.querySelector(${text(button)});
      const snapshot = () => ({
        scroll: [scroller.scrollTop, scroller.scrollHeight, scroller.scrollWidth],
        rects: [...scroller.children].filter(el => el !== skip).map(el => el.getBoundingClientRect().toJSON()),
      });
      const before = snapshot(), css = getComputedStyle(skip);
      skip.remove();
      const detached = snapshot();
      scroller.prepend(skip);
      return { before, detached, position: css.position, clipPath: css.clipPath };
    })()`);
    assert.deepEqual(rest.before, rest.detached, "hidden skip control does not affect any sibling rect or scrolling");
    assert.equal(rest.position, "absolute");
    assert.equal(rest.clipPath, "inset(50%)");
    await evaluate(`document.querySelector(${text(content + " [data-note-reply=n2] [data-reply-primary]")}).click()`);
    await wait("note editor", `document.querySelector(${text(heldNote)})`);
    await evaluate(`(() => {
      for (const [selector, value] of [[${text(heldNote)}, "draft on the note"], [${text(answer)}, "draft on the question"]]) {
        const field = document.querySelector(selector);
        field.value = value;
        field.dispatchEvent(new InputEvent("input", { bubbles: true }));
        field.setSelectionRange(2, 8, "backward");
      }
    })()`);
    await enterContent(name);
    const clip = await evaluate(`getComputedStyle(document.querySelector(${text(button)})).clipPath`);
    assert.equal(clip, "none", "keyboard focus reveals the control");
    await insideScroller(button);
    const clearance = await evaluate(`(() => {
      const link = document.querySelector(${text(button)});
      const pane = link.closest(".popup-main");
      const head = verify.content().querySelector(".ng-head");
      const skip = link.getBoundingClientRect();
      const label = head.querySelector("time").getBoundingClientRect();
      const tools = head.querySelector(".msg-tools").getBoundingClientRect();
      const width = pane.style.width;
      pane.style.width = "320px";
      const narrowGap = head.getBoundingClientRect().top - link.getBoundingClientRect().bottom;
      pane.style.width = width;
      return [skip.left - label.right, tools.left - skip.right, narrowGap];
    })()`);
    assert.ok(clearance.every(gap => gap >= 4), `the focus ring must clear the date and both tools: ${clearance}`);
    if (output) {
      await evaluate("verify.paint()");
      const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
      await writeFile(`${output}/skip-focused-${lang}-${theme}.png`, Buffer.from(data, "base64"));
    }
    await activate();
    await focused(answer, "skip to existing textbox");
    await insideScroller(answer);
    assert.deepEqual(await evaluate(`(() => {
      const field = document.activeElement;
      return [field.value, field.selectionStart, field.selectionEnd, field.selectionDirection, (document.querySelector(${text(heldNote)})?.value ?? document.querySelector(${text(content + " [data-note-reply=n2] .ng-bubble-text")})?.textContent)];
    })()`), ["draft on the question", 2, 8, "backward", "draft on the note"]);
    assert.deepEqual(await terminalIpc(), []);
    console.log(JSON.stringify({ label: "free-text skip", lang, theme, name, rowName: row.name.value, terminalIpc: 0 }));
  }

  await openMixed({ strict: "", flow: "vertical", long: "" });
  await enterContent("Go to question");
  await pressSpace();
  await focused(`${question}.q-card[data-q-index="0"][role="region"]`, "strict vertical answer region");
  await insideScroller(`${question}.q-card[data-q-index="0"]`);
  const strictId = await backendNode("document.activeElement");
  const strictNode = (await axTree()).find(node => node.backendDOMNodeId === strictId && !node.ignored);
  assert.deepEqual([strictNode.role.value, strictNode.name.value], ["region", "Question 1/2"]);
  assert.deepEqual(await terminalIpc(), []);
  console.log(JSON.stringify({ label: "strict vertical skip", role: strictNode.role.value, name: strictNode.name.value }));

  await openMixed({ strict: "", flow: "sequential", long: "" });
  await drive([{ click: `${VISIBLE} .footer > button:last-child` }]);
  const stepTwo = `${question}.question-pane[role="region"][aria-label$="2/2"]`;
  await wait("second step", `document.querySelector(${text(stepTwo)})`);
  await enterContent("Go to question");
  await pressEnter();
  await focused(stepTwo, "strict step two");
  await insideScroller(`${question}.question-pane[role="region"]`);
  assert.deepEqual(await terminalIpc(), []);
  console.log(JSON.stringify({ label: "strict sequential skip", step: 2 }));

  await openMixed({ strict: "", flow: "sequential", long: "" });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "no-preference" }] });
  await evaluate(`(() => {
    const style = document.createElement("style");
    style.textContent = ".q-slide-next-leave-active { transition-duration: 30s !important; }";
    document.head.append(style);
  })()`);
  await drive([{ click: `${VISIBLE} .footer > button:last-child` }]);
  await wait("outgoing step", 'verify.content().querySelector(".q-slide-next-leave-active")');
  await enterContent("Go to question");
  await pressEnter();
  await focused(button, "while the step transition has no mounted focus target");
  assert.deepEqual(await terminalIpc(), []);
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  console.log(JSON.stringify({ label: "skip during outgoing step", terminalIpc: 0 }));

  for (const members of ["question", "notes", "slow", "failed"]) {
    await openMixed(members === "question" || members === "notes" ? { members } : { slow: "" });
    if (members === "slow" || members === "failed") {
      await evaluate("__ng.addQuestion(1)");
      await wait("held question", 'verify.content().querySelector(".question-status.status-loading")');
    }
    if (members === "failed") {
      await evaluate("__ng.settleInit('question init failed')");
      await wait("question init error", 'verify.content().querySelector(".question-status[role=alert]")');
    }
    assert.equal(await evaluate(`document.querySelector(${text(button)}) === null`), true, members);
    await tabIntoContent();
    await focused(`${content} *`, `${members}: normal content Tab stop`);
    console.log(JSON.stringify({ label: "no skip", members }));
  }
});
