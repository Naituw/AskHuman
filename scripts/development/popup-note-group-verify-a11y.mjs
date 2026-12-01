import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import { runVerification } from "./popup-note-group-verify-browser.mjs";
import { VISIBLE } from "./popup-note-group-verify-ime.mjs";

const checks = (selector, name, role = "button", expanded) => ({ selector, name, role, expanded });
const ghost = checks(".ng-ghost", "回复这条", "button", false);
const ack = checks(".ng-ack", "只收这条");
const copy = checks(".mt-btn:has(.mt-copy)", "复制 Message");
const source = checks(".mt-btn:not(:has(.mt-copy))", "查看源码");
const picture = checks(".img-btn", "添加图片");
const editor = checks("textarea", "回复这条留言", "textbox");
const finish = checks(".ng-finish", "完成 ⌘↵");
const reply = "回滚已核对";
const bubble = checks(".ng-bubble-text", reply, "button", false);
const edit = checks(".ng-bubble-actions button:first-child", "修改", "button", false);
const clear = checks(".ng-bubble-actions button:last-child", "删除这条回复");
const todo = { ...checks(".todo-toggle", "待办 1", "button", false), member: null };

function controls(member, ...entries) {
  return entries.map(entry => ({ ...entry, member }));
}
function card(index, waiting = false) {
  const files = index === 2
    ? ["report.md", "details.txt"].map((file, i) =>
      checks(`[data-attachment-index="${i}"]`, `/tmp/n2/${file}`, "group"))
    : [];
  return controls(`n${index}`, ...(waiting ? [] : [ack]), checks("a", `Review note ${index}`, "link"),
    ...files, copy, source, ...(waiting ? [bubble, edit, clear] : [ghost]));
}

function locate({ member, selector }) {
  return member ? `${VISIBLE} [data-note-member="${member}"] ${selector}` : `${VISIBLE} ${selector}`;
}
function axProperty(node, name) {
  return node.properties?.find(property => property.name === name)?.value.value;
}

async function assertSourceOrder() {
  const popup = new URL("../../src/views/popup/", import.meta.url);
  const files = (await readdir(popup)).filter(name => /\.(vue|css)$/.test(name)).map(name => new URL(name, popup));
  files.push(...["views/PopupInboxView.vue", "components/MarkdownContent.vue", "styles/base.css", "styles/controls.css"]
    .map(name => new URL(`../../src/${name}`, import.meta.url)));
  for (const file of files) {
    const source = (await readFile(file, "utf8")).replace(/\/\*[\s\S]*?\*\/|<!--[\s\S]*?-->/g, "");
    assert.doesNotMatch(source, /(?:^|[;{]|style=["'])\s*order\s*:/m, `${file.pathname}: CSS order`);
    assert.doesNotMatch(source, /\btabindex\s*=\s*["']\s*\+?[1-9]\d*\s*["']/i, `${file.pathname}: positive tabindex`);
  }
}

await assertSourceOrder();
await runVerification(async client => {
  const { send, evaluate, drive, wait, open } = client;
  await send("DOM.enable");
  await send("Accessibility.enable");
  const tab = reverse => drive([{ key: reverse ? "Shift+Tab" : "Tab" }]);
  const text = str => JSON.stringify(str);
  const content = `${VISIBLE} .content`;
  const nextCard = controls("n3", ack)[0];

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
    const actual = node && { name: node.name?.value.trim(), role: node.role.value, expanded: axProperty(node, "expanded") };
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
    await wait("three links, two attachments and one Todo", `
      verify.content().querySelectorAll(".note-message a").length === 3 &&
      verify.content().querySelectorAll(".attachment").length === 2 &&
      verify.content().querySelector(".todo-toggle[aria-expanded=false]")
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
    for (const node of visitFocusables) assert.ok(node.name?.value.trim(), `unnamed ${node.role.value} (DOM ${node.backendDOMNodeId})`);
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
      if (before.selector === source.selector && after.selector === ghost.selector) {
        assert.ok(b.right <= a.x && a.y < b.bottom && b.y < a.bottom, "quiet reply shares the tools row to its left");
      } else if (a.y < b.bottom && b.y < a.bottom) {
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
    const entries = [...card(1), ...card(2, waiting), ...card(3), todo];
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
    await at("after Todo", { ...checks(".btn-later", "稍后回答"), member: null });
    await walk(waiting ? "waiting reverse" : "quiet reverse", entries.toReversed(), true);

    await drive([{ click: locate(todo) }]);
    await wait("Todo expanded", 'verify.content().querySelector(".todo-toggle[aria-expanded=true]")');
    await at("Todo expanded", { ...todo, expanded: true });
  }

  for (const filled of [false, true]) for (const reverse of [false, true]) {
    await openPage();
    await openMiddle();
    if (filled) await drive([{ type: reply }]);
    const label = `${filled ? "filled" : "empty"} editor ${reverse ? "reverse" : "forward"}`;
    console.log(JSON.stringify({ label, initial: await at(label, controls("n2", editor)[0]) }));
    const exit = reverse ? controls("n2", source)[0] : nextCard;
    const steps = reverse ? [exit] : [...controls("n2", ...(filled ? [finish, picture] : [picture])), exit];
    await walk(label, steps, reverse);
    const state = filled ? "waiting" : "quiet";
    assert.equal(await evaluate('verify.pane("n2").dataset.replyState'), state, label);
    await walk(`${label} continues`, reverse ? controls("n2", copy) : controls("n3", checks("a", "Review note 3", "link")), reverse);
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
  assert.deepEqual(sent, Array.from({ length: 4 }, () => [true, "none", true]), "all n1 sent roots ignore pointer input");
  const nodes = await axTree();
  for (const expected of [...controls("n1", checks("a", "Review note 1", "link"), copy, source, ghost), todo]) {
    const id = await backendNode(`document.querySelector(${text(locate(expected))})`);
    const node = nodes.find(node => node.backendDOMNodeId === id && !node.ignored);
    assert.equal(node?.name?.value.trim(), expected.name, `sending: AX still exposes ${expected.selector}`);
  }
  console.log(JSON.stringify({ sending: { noPointerRoots: sent.length, axIncludesSentContentAndTodo: true } }));
});
