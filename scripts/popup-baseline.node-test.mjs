import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { JSDOM } from "jsdom";
import { matrix } from "./development/popup-baseline.mjs";
import { compareSnapshots, parseKinds } from "./development/popup-baseline-diff.mjs";
import { capturePage, groupAddress, normalizeCalls, normalizeDom } from "./development/popup-baseline-snapshot.mjs";

test("the 312 legacy cells keep their enumeration and fixture inputs", () => {
  const prefix = JSON.stringify(matrix.slice(0, 312));
  assert.equal(createHash("sha256").update(prefix).digest("hex"), "0cee32ad3ba6d33a984307fb12a2822b09af412f35271ecc2714474aae2d844c");
});

test("the first 336 cells keep their enumeration and fixture inputs", () => {
  const prefix = JSON.stringify(matrix.slice(0, 336));
  assert.equal(createHash("sha256").update(prefix).digest("hex"), "0448ba13a9cdc6699aff3e163cf7a8077427b4342019cc32bc3be5580575061a");
});

test("the first 340 cells keep their enumeration and fixture inputs", () => {
  const prefix = JSON.stringify(matrix.slice(0, 340));
  assert.equal(createHash("sha256").update(prefix).digest("hex"), "6d1af0b05ea708c759c1662c4a517570cb8cb3569a8cedcfb052e3fcd8d82e0e");
});

test("the 348-cell inventory deterministically appends the exact mixed keys", async () => {
  const base = ["light", "dark"].flatMap(theme => [566, 606, 666, 786].flatMap(width =>
    ["en", "zh"].map(lang => `inbox.mixed.${theme}.${width}.${lang}`)));
  const states = ["light.900.en", "dark.900.zh"].flatMap(variant => [
    "editing", "sending", "cancel-confirm", "question-init-error",
  ].map(state => `inbox.mixed.${variant}.${state}`));
  const mini = ["light", "dark"].flatMap(theme => ["en", "zh"].map(lang => `inbox.mixed.${theme}.900.${lang}.mini`));
  const multi = [["light", "en"], ["dark", "zh"]].flatMap(([theme, lang]) => [606, 900].flatMap(width =>
    ["sequential", "vertical"].map(flow => `inbox.mixed.${theme}.${width}.${lang}.multi-${flow}-last`)));
  const keys = matrix.map(cell => cell.name);
  assert.equal(keys.length, 348);
  assert.equal(new Set(keys).size, 348);
  assert.deepEqual(keys.slice(312), [...base, ...states, ...mini, ...multi]);
  const rebuilt = await import("./development/popup-baseline.mjs?inventory-repeat");
  assert.deepEqual(rebuilt.matrix, matrix);
});

function dom(markup, visit) {
  const page = new JSDOM(`<div id="app">${markup}</div>`);
  try {
    return normalizeDom(page.window.document.querySelector("#app"), visit);
  } finally {
    page.window.close();
  }
}

function differences(base, cand, kinds, name) {
  const result = [];
  compareSnapshots(base, cand, (kind, detail) => result.push([kind, detail]), kinds, name);
  return result;
}

test("DOM normalization keeps real structure, ordered text, and control attributes", () => {
  const paths = [];
  const result = dom(
    'Hello<!--fragment--> world<section data-v-deadbeef class="content" data-live="yes" inert>' +
    '<button id="popup-composer-dock-target-42" role="button" aria-controls="popup-composer-dock-target-42" tabindex="0" disabled>Send</button>' +
    '<input data-v-cafe hidden type="text" placeholder="Type" contenteditable="false" style="color: red"></section>',
    (_, path) => paths.push(path),
  );
  assert.deepEqual(result, {
    tag: "div", attrs: { id: "app" }, children: [
      "Hello world",
      {
        tag: "section", attrs: { class: "content", "data-live": "yes", inert: "" }, children: [
          {
            tag: "button", attrs: {
              "aria-controls": "popup-composer-dock-target-<seq>", disabled: "",
              id: "popup-composer-dock-target-<seq>", role: "button", tabindex: "0",
            }, children: ["Send"],
          },
          {
            tag: "input", attrs: { contenteditable: "false", hidden: "", placeholder: "Type", type: "text" }, children: [],
          },
        ],
      },
    ],
  });
  assert.deepEqual(paths, ["#app", "#app/section[1]", "#app/section[1]/button[1]", "#app/section[1]/input[2]"]);
});

test("normalizing dock IDs preserves which element an ARIA attribute refers to", () => {
  const fixture = (first, second, target) => dom(`
    <button aria-controls="popup-composer-dock-target-${target}">Open</button>
    <div id="popup-composer-dock-target-${first}"></div>
    <div id="popup-composer-dock-target-${second}"></div>
  `);
  assert.deepEqual(fixture(1, 2, 1), fixture(7, 8, 7));
  assert.notDeepEqual(fixture(1, 2, 1), fixture(7, 8, 8));
});

test("only volatile IPC callback identifiers are normalized, with references kept", () => {
  assert.deepEqual(normalizeCalls([
    { command: "plugin:event|listen", args: { event: "popup-show", handler: 98278945 } },
    { command: "popup_init", args: { requestId: "baseline-question", id: 152 } },
    { command: "plugin:event|unlisten", args: { event: "popup-show", id: 98278945 } },
  ]), [
    { command: "plugin:event|listen", args: { event: "popup-show", handler: "<callback-1>" } },
    { command: "popup_init", args: { requestId: "baseline-question", id: 152 } },
    { command: "plugin:event|unlisten", args: { event: "popup-show", id: "<callback-1>" } },
  ]);
});

test("identical DOM, geometry, scroll, focus, selection and IPC produce no differences", () => {
  const base = {
    dom: dom('<textarea>Draft</textarea>'),
    rects: {
      viewport: { width: 420, height: 720 }, devicePixelRatio: 2,
      elements: { "#app": { x: 0, y: 0, width: 420, height: 720 } },
      scroll: { "#app": { scrollTop: 0, scrollHeight: 730, clientHeight: 720 } },
    },
    state: { focus: "#app/textarea[1]", selection: { start: 1, end: 3 }, ipc: [{ command: "popup_init", args: {} }] },
  };
  assert.deepEqual(differences(base, structuredClone(base)), []);
});

test("an otherwise identical wrapper-only change is visible", () => {
  const base = { dom: dom("<button>Send</button>") };
  const cand = { dom: dom("<section><button>Send</button></section>") };
  assert.ok(differences(base, cand).some(([kind, detail]) => kind === "DOM" && detail.includes("#app/section[1]: node added")));
});

test("changing only inert is visible", () => {
  const base = { dom: dom("<div><button>Send</button></div>") };
  const cand = { dom: dom("<div inert><button>Send</button></div>") };
  assert.deepEqual(differences(base, cand), [["DOM", '#app/div[1]: @inert (missing) → ""']]);
});

test("reports sibling moves and edits to attributes and text", () => {
  const base = { dom: dom('<div><button>1</button><button>2</button></div><p role="status">Before</p>') };
  const cand = { dom: dom('<div><button>2</button><button>1</button></div><p role="alert">After</p>') };
  assert.deepEqual(differences(base, cand), [
    ["DOM", "#app/div[1]/button[1]: node moved to #app/div[1]/button[2]"],
    ["DOM", '#app/p[2]: @role "status" → "alert"'],
    ["DOM", '#app/p[2]/text()[1]: text "Before" → "After"'],
  ]);
});

test("reports a 0.01-pixel shift, scroll and selection changes, and reordered IPC", () => {
  const base = {
    rects: {
      viewport: { width: 420, height: 720 }, devicePixelRatio: 2,
      elements: { "#app": { y: 0 } },
      scroll: { "#app": { scrollTop: 0 } },
    },
    state: {
      focus: "#app/textarea[1]", selection: { start: 1, end: 3 },
      ipc: [{ command: "popup_init", args: {} }, { command: "popup_show_window", args: {} }],
    },
  };
  const cand = structuredClone(base);
  cand.rects.elements["#app"].y = 0.01;
  cand.rects.scroll["#app"].scrollTop = 1;
  cand.state.selection.end = 4;
  cand.state.ipc.reverse();
  assert.deepEqual(differences(base, cand), [
    ["rects", "#app y: 0 → 0.01"],
    ["scroll", "#app scrollTop: 0 → 1"],
    ["state", 'selection: {"start":1,"end":3} → {"start":1,"end":4}'],
    ["state", "IPC #1 removed: popup_init {}"],
    ["state", "IPC #2 added: popup_init {}"],
  ]);
});

test("selecting pixels, scroll and state skips DOM and rect differences", () => {
  const base = {
    dom: dom("<button>Send</button>"),
    rects: { viewport: { width: 420 }, elements: { "#app": { x: 0 } }, scroll: { "#app": { scrollTop: 0 } } },
    state: { focus: "/body", selection: null, ipc: [] },
  };
  const cand = structuredClone(base);
  cand.dom = dom("<section><button>Send</button></section>");
  cand.rects.elements["#app"].x = 1;
  const kinds = parseKinds("pixels,scroll,state");
  assert.deepEqual(differences(base, cand, kinds), []);
  cand.rects.scroll["#app"].scrollTop = 10;
  cand.state.focus = "#app/button[1]";
  assert.deepEqual(differences(base, cand, kinds).map(([kind]) => kind), ["scroll", "state"]);
  assert.throws(() => parseKinds("dom,unknown"), /Unknown comparison kind "unknown"/);
});

const groupCell = "inbox.group.light.600.zh.group-2";
const behaviorKinds = parseKinds("pixels,scroll,state");
const rectKinds = parseKinds("rects");
const groupDifferences = (base, cand, kinds = behaviorKinds) => differences(base, cand, kinds, groupCell);
const draftSelector = '[data-note-reply="n1"] textarea';

function groupSnapshot({ flat = false, stacked = !flat, focused = draftSelector, swapTools = false,
  selectedIndex = 0, members = ["n1", "n2"], banner = true, extraContent = "" } = {}) {
  const card = id => {
    const member = flat ? ` data-note-member="${id}"` : "";
    const tools = [
      '<button class="mt-btn" aria-label="Copy"><svg class="mt-copy"></svg></button>',
      '<button class="mt-btn" aria-label="Source"><svg></svg></button>',
    ];
    if (swapTools) tools.reverse();
    const roots = `
      <header class="ng-head"${member}>Note</header>
      <div class="markdown-body"${member}><p>Text</p></div>
      <div class="attachments"${member}>
        ${[0, 1].map(i => `<div tabindex="0" class="attachment${id === "n1" && selectedIndex === i ? " selected" : ""}" data-attachment-index="${i}">File</div>`).join("")}
      </div>
      <div class="msg-tools"${member}>${tools.join("")}</div>
      <div class="question-pane" data-note-reply="${id}"${member}><textarea name="reply">Draft</textarea></div>`;
    return flat ? roots : `<section data-note-card="${id}"><div class="note-group-slot">${roots}</div></section>`;
  };
  const cards = members.map(card).join("");
  const verification = '<details class="dev-verification"><summary>Verify</summary></details>';
  const layer = '<div class="an-layer"><div class="an-editor" style="overflow-y:scroll"><textarea>Annotation</textarea></div></div>';
  const preview = '<aside class="attachment-preview"><div class="attachment-preview-body" style="overflow-y:scroll" tabindex="0"></div></aside>';
  const page = new JSDOM(`<div id="app"><div data-inbox-request="n1">
    <div class="popup-shell"><div class="popup-main">
      <header class="navbar"><button>Minimize</button></header>
      <div class="content" style="overflow-y:scroll">${banner ? verification : ""}
        ${stacked ? `<div class="note-group-stack">${cards}</div>` : cards}
        <div class="todo-section"><button>Todos</button></div>${extraContent}
      </div>
      <div class="footer"><button>Send</button></div>
    </div>${layer}${flat ? layer + preview : `<div class="note-group-layers">${layer}${preview}</div>`}</div>
  </div></div>`, { runScripts: "outside-only" });
  try {
    const { document } = page.window;
    page.window.__ng = { unmocked: [], calls: [{ command: "popup_init", args: {} }, { command: "popup_show_window", args: {} }] };
    for (const scroll of document.querySelectorAll('[style*="overflow-y"]')) {
      Object.defineProperties(scroll, { scrollHeight: { value: 730 }, clientHeight: { value: 720 } });
    }
    for (const [index, head] of [...document.querySelectorAll(".ng-head")].entries()) {
      head.getBoundingClientRect = () => ({ x: 0, y: 100 + 200 * index, width: 400, height: 20 });
    }
    document.querySelector(focused).focus();
    return JSON.parse(page.window.eval(`JSON.stringify((${capturePage})(${normalizeDom}, ${normalizeCalls}, ${groupAddress}))`));
  } finally {
    page.window.close();
  }
}

function expectDifferences(t, actual, expected) {
  assert.deepEqual(actual, expected);
  for (const [kind, detail] of actual) t.diagnostic(`${kind}  ${detail}`);
}

test("flattening a group preserves behavior and all non-shell rectangles", () => {
  for (const focused of [draftSelector, ".attachment-preview-body", ":is(.note-group-layers > .an-layer, .an-layer + .an-layer) textarea", ".footer button", ".navbar button"]) {
    const base = groupSnapshot({ focused });
    const cand = groupSnapshot({ flat: true, focused });
    assert.deepEqual(groupDifferences(base, cand), []);
    assert.notDeepEqual(base.rects.elements, cand.rects.elements);
    const raw = groupDifferences(base, cand, parseKinds());
    assert.deepEqual([...new Set(raw.map(([kind]) => kind))], ["DOM"]);
  }
  const flat = groupSnapshot({ flat: true });
  for (const [stacked, count] of [[true, 6], [false, 5]]) {
    const legacy = groupSnapshot({ stacked });
    assert.deepEqual(compareSnapshots(legacy, flat, assert.fail, rectKinds, groupCell), { base: count, candidate: 0 });
    assert.deepEqual(compareSnapshots(flat, legacy, assert.fail, rectKinds, groupCell), { base: 0, candidate: count });
  }
});

test("capture addresses every rectangle, including the shell and page regions", () => {
  const { elements, elementAddresses } = groupSnapshot().rects;
  assert.deepEqual(Object.keys(elementAddresses), Object.keys(elements));
  const addresses = Object.values(elementAddresses);
  assert.deepEqual(addresses.filter(([, , role]) => role === "shell"), [
    ["n1", null, "shell", "stack"], ["n1", "n1", "shell", "card"], ["n1", "n1", "shell", "slot"],
    ["n1", "n2", "shell", "card"], ["n1", "n2", "shell", "slot"], ["n1", null, "shell", "layers"],
  ]);
  assert.ok(addresses.some(address => JSON.stringify(address) === '["n1",null,"todo","button[1]"]'));
  assert.ok(addresses.some(address => JSON.stringify(address) === '["n1",null,"banner","summary[1]"]'));
});

test("mixed vertical cards of the same question request have distinct addresses", () => {
  const extraContent = [0, 1].map(i =>
    `<div class="q-card" data-note-member="q" data-q-index="${i}"><textarea></textarea></div>`).join("");
  const snapshot = groupSnapshot({ flat: true, extraContent, focused: '[data-q-index="1"] textarea' });
  const addresses = Object.values(snapshot.rects.elementAddresses);
  assert.deepEqual(addresses.filter(([, id]) => id === "q"), [
    ["n1", "q", "question", "q[0]"], ["n1", "q", "question", "q[0]/textarea[1]"],
    ["n1", "q", "question", "q[1]"], ["n1", "q", "question", "q[1]/textarea[1]"],
  ]);
  assert.deepEqual(snapshot.state.focusAddress, ["n1", "q", "question", "q[1]/textarea[1]"]);
});

test("a retained singleton visit addresses its unmarked question content", () => {
  const page = new JSDOM('<div data-inbox-request="b" inert><div class="popup-main"><div class="content"><div class="question-pane"><textarea></textarea></div></div></div></div>');
  try {
    assert.deepEqual(groupAddress(page.window.document.querySelector("textarea"), "#app"),
      ["b", "b", "singleton", "div[1]/textarea[1]"]);
  } finally {
    page.window.close();
  }
});

test("a 0.01-pixel change in a group member descendant fails", t => {
  const base = groupSnapshot();
  const cand = groupSnapshot({ flat: true });
  assert.deepEqual(groupDifferences(base, cand, rectKinds), []);
  const path = Object.keys(cand.rects.elements).find(path => path.endsWith("/p[1]"));
  cand.rects.elements[path].y += 0.01;
  expectDifferences(t, groupDifferences(base, cand, rectKinds), [["rects", '["n1","n1","body","p[1]"] y: 0 → 0.01']]);
});

test("swapping same-role member roots at different positions fails even when raw rectangles match", t => {
  const base = groupSnapshot({ flat: true });
  const cand = groupSnapshot({ flat: true, members: ["n2", "n1"] });
  assert.deepEqual(cand.rects.elements, base.rects.elements);
  expectDifferences(t, groupDifferences(base, cand, rectKinds), [
    ["rects", '["n1","n1","head",""] y: 100 → 300'],
    ["rects", '["n1","n2","head",""] y: 300 → 100'],
  ]);
});

test("capture rejects an unrecognized group content element", () => {
  for (const flat of [false, true]) {
    assert.throws(() => groupSnapshot({ flat, extraContent: '<div class="new-region"></div>' }),
      /Unknown group content element at #app\/.*\/div\[\d+\] \(div\.new-region\) in visit n1/);
  }
});

test("added and removed addressed page elements both fail group rectangle comparison", t => {
  const withBanner = groupSnapshot();
  const withoutBanner = groupSnapshot({ flat: true, banner: false });
  const rect = '{"x":0,"y":0,"width":0,"height":0}';
  for (const [base, cand, change] of [
    [withoutBanner, withBanner, `(missing) → ${rect}`], [withBanner, withoutBanner, `${rect} → (missing)`],
  ]) {
    expectDifferences(t, groupDifferences(base, cand, rectKinds), [
      ["rects", `["n1",null,"banner",""]: ${change}`],
      ["rects", `["n1",null,"banner","summary[1]"]: ${change}`],
    ]);
  }
});

test("group rectangle address maps must be present on both sides", t => {
  const complete = groupSnapshot();
  const old = structuredClone(complete);
  delete old.rects.elementAddresses;
  for (const [base, cand, sides] of [[old, complete, ["base"]], [complete, old, ["candidate"]], [old, old, ["base", "candidate"]]]) {
    expectDifferences(t, groupDifferences(base, cand, rectKinds),
      sides.map(side => ["rects", `${side}: missing group rects.elementAddresses`]));
  }
  expectDifferences(t, groupDifferences(complete, {}, rectKinds), [["rects", "candidate: missing group rects.elementAddresses"]]);
});

test("group rectangles reject missing, extra, conflicting and colliding address entries", t => {
  const snap = groupSnapshot();
  const { elements, elementAddresses } = snap.rects;
  const [scroller] = Object.keys(snap.rects.scroll);
  const [card, slot] = Object.keys(elementAddresses).filter(path => elementAddresses[path][1] === "n1" && elementAddresses[path][2] === "shell");
  const slotAddress = JSON.stringify(elementAddresses[slot]);
  const cardAddress = JSON.stringify(elementAddresses[card]);
  const scrollerAddress = JSON.stringify(elementAddresses[scroller]);
  elementAddresses[scroller] = ["n1", null, "todo", "wrong"];
  const wrongAddress = JSON.stringify(elementAddresses[scroller]);
  delete elements[slot];
  const anotherShell = Object.keys(elementAddresses).find(path => elementAddresses[path][3] === "layers");
  elementAddresses[anotherShell] = elementAddresses[card];
  delete elementAddresses["#app"];
  const actual = groupDifferences(snap, snap, parseKinds("rects,scroll,state"));
  expectDifferences(t, actual, ["base", "candidate"].flatMap(side => [
    ["rects", `${side}: missing or invalid group address for #app: (missing)`],
    ["rects", `${side}: conflicting group addresses for ${scroller}: ${scrollerAddress} and ${wrongAddress}`],
    ["rects", `${side}: group address collision ${cardAddress}: ${card} and ${anotherShell}`],
    ["rects", `${side}: group address without an element rectangle for ${slot}: ${slotAddress}`],
  ]));
});

test("group rectangles still compare viewport and device pixel ratio", t => {
  const base = groupSnapshot();
  const cand = groupSnapshot({ flat: true });
  cand.rects.viewport.width--;
  cand.rects.devicePixelRatio++;
  expectDifferences(t, groupDifferences(base, cand, rectKinds), [
    ["rects", `viewport width: ${base.rects.viewport.width} → ${cand.rects.viewport.width}`],
    ["rects", `devicePixelRatio: ${base.rects.devicePixelRatio} → ${cand.rects.devicePixelRatio}`],
  ]);
});

test("group focus on the adjacent card's same-name textarea fails", t => {
  expectDifferences(t, groupDifferences(groupSnapshot(), groupSnapshot({ flat: true, focused: '[data-note-reply="n2"] textarea' })), [
    ["state", 'focus: ["n1","n1","reply","textarea[1]"] → ["n1","n2","reply","textarea[1]"]'],
  ]);
});

test("swapping the group copy and source buttons changes the focused control", t => {
  const focused = ':is([data-note-card="n1"] .msg-tools, .msg-tools[data-note-member="n1"]) > button:first-child';
  const base = groupSnapshot({ focused });
  const cand = groupSnapshot({ flat: true, focused, swapTools: true });
  expectDifferences(t, groupDifferences(base, cand), [
    ["state", 'focus: ["n1","n1","tools","copy"] → ["n1","n1","tools","source"]'],
  ]);
});

test("changing a group attachment index fails for the focused pill and the preview", t => {
  const base = groupSnapshot({ focused: ".attachment.selected" });
  const cand = groupSnapshot({ flat: true, focused: ".attachment.selected", selectedIndex: 1 });
  const scroll = '{"scrollTop":0,"scrollHeight":730,"clientHeight":720}';
  expectDifferences(t, groupDifferences(base, cand), [
    ["scroll", `["n1","n1","preview","attachment[0]/div[1]"]: ${scroll} → (missing)`],
    ["scroll", `["n1","n1","preview","attachment[1]/div[1]"]: (missing) → ${scroll}`],
    ["state", 'focus: ["n1","n1","attachments","attachment[0]"] → ["n1","n1","attachments","attachment[1]"]'],
  ]);
});

test("dropping a group scroll object fails", t => {
  const base = groupSnapshot();
  const cand = groupSnapshot({ flat: true });
  const path = Object.keys(cand.rects.scroll)[0];
  delete cand.rects.scroll[path];
  delete cand.rects.scrollAddresses[path];
  expectDifferences(t, groupDifferences(base, cand), [
    ["scroll", '["n1",null,"scroller",""]: {"scrollTop":0,"scrollHeight":730,"clientHeight":720} → (missing)'],
  ]);
});

test("changing group scrollTop by one fails", t => {
  const base = groupSnapshot();
  const cand = groupSnapshot({ flat: true });
  cand.rects.scroll[Object.keys(cand.rects.scroll)[0]].scrollTop++;
  expectDifferences(t, groupDifferences(base, cand), [
    ["scroll", '["n1",null,"scroller",""] scrollTop: 0 → 1'],
  ]);
});

test("dropping an ordered IPC call fails for a group", t => {
  const base = groupSnapshot();
  const cand = groupSnapshot({ flat: true });
  cand.state.ipc.pop();
  expectDifferences(t, groupDifferences(base, cand), [["state", "IPC #2 removed: popup_show_window {}"]]);
});

test("missing, conflicting and colliding group addresses fail even against themselves", t => {
  const snap = groupSnapshot({ focused: ".attachment-preview-body" });
  const [scroller, firstLayer, secondLayer] = Object.keys(snap.rects.scroll);
  delete snap.rects.scrollAddresses[scroller];
  snap.rects.scrollAddresses[secondLayer] = snap.rects.scrollAddresses[firstLayer];
  snap.state.focusAddress = ["n1", "n2", "preview", "attachment[0]/div[1]"];
  const result = groupDifferences(snap, snap);
  for (const side of ["base", "candidate"]) {
    assert.ok(result.some(([kind, detail]) => kind === "scroll" && detail === `${side}: missing or invalid group address for ${scroller}`));
    assert.ok(result.some(([kind, detail]) => kind === "scroll" && detail.startsWith(`${side}: group address collision`)));
    assert.ok(result.some(([kind, detail]) => kind === "state" && detail.startsWith(`${side}: conflicting group addresses for ${snap.state.focus}`)));
  }
  for (const [kind, detail] of result) t.diagnostic(`${kind}  ${detail}`);
});

test("adding an element to a standalone cell still fails full comparison", t => {
  const base = {
    dom: dom("<textarea>Draft</textarea>"),
    rects: { viewport: { width: 600 }, devicePixelRatio: 2, elements: { "#app/textarea[1]": { y: 0 } }, scroll: {} },
  };
  const cand = structuredClone(base);
  cand.dom = dom("<textarea>Draft</textarea><button>Send</button>");
  cand.rects.elements["#app/button[2]"] = { y: 25 };
  expectDifferences(t, differences(base, cand, parseKinds(), "standalone.note.light.600.zh"), [
    ["DOM", "#app/button[2]: node added <button>"],
    ["rects", '#app/button[2]: (missing) → {"y":25}'],
  ]);
});

test("a non-group inbox compares rectangles by raw path even with address maps", () => {
  const base = groupSnapshot();
  const cand = groupSnapshot({ flat: true });
  assert.deepEqual(groupDifferences(base, cand, rectKinds), []);
  const raw = differences(base, cand, rectKinds, "inbox.note.light.600.zh");
  assert.ok(raw.some(([kind, detail]) => kind === "rects" && detail.startsWith("#app/") && detail.includes("/section[")));
});

test("compare CLI filters cells and keeps reporting a missing cell with restricted kinds", () => {
  const dir = mkdtempSync(join(tmpdir(), "popup-baseline-test-"));
  try {
    const base = join(dir, "base");
    const cand = join(dir, "candidate");
    const script = fileURLToPath(new URL("./development/popup-baseline-compare.mjs", import.meta.url));
    const args = [script, base, cand, "--kinds", "scroll"];
    const shared = "inbox.group.light.600.zh.group-2";
    const missing = "inbox.group.light.900.zh.group-2";
    const rects = { viewport: { width: 600 }, elements: {}, scroll: {} };
    mkdirSync(base);
    mkdirSync(cand);
    writeFileSync(join(base, `${shared}.rects.json`), JSON.stringify(rects));
    writeFileSync(join(cand, `${shared}.rects.json`), JSON.stringify({ ...rects, viewport: { width: 500 } }));
    writeFileSync(join(base, `${shared}.dom.json`), "{}");
    writeFileSync(join(base, `${missing}.dom.json`), "{}");
    assert.equal(execFileSync(process.execPath, [...args, "--filter", ".600."], { encoding: "utf8" }).trim(), "1 cells, no differences");
    const result = spawnSync(process.execPath, args, { encoding: "utf8" });
    assert.equal(result.status, 1);
    assert.match(result.stdout, /1\/2 cells differ \(files 1\)/);
    assert.match(result.stdout, /cell missing from/);
    assert.doesNotMatch(result.stdout, /rects|DOM/);
  } finally {
    rmSync(dir, { recursive: true });
  }
});
