import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { JSDOM } from "jsdom";
import { compareSnapshots, parseKinds } from "./development/popup-baseline-diff.mjs";
import { capturePage, groupAddress, normalizeCalls, normalizeDom } from "./development/popup-baseline-snapshot.mjs";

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
const groupDifferences = (base, cand, kinds = behaviorKinds) => differences(base, cand, kinds, groupCell);
const draftSelector = '[data-note-reply="n1"] textarea';

function groupSnapshot({ flat = false, focused = draftSelector, swapTools = false, selectedIndex = 0 } = {}) {
  const card = id => {
    const member = flat ? ` data-note-member="${id}"` : "";
    const tools = [
      '<button class="mt-btn" aria-label="Copy"><svg class="mt-copy"></svg></button>',
      '<button class="mt-btn" aria-label="Source"><svg></svg></button>',
    ];
    if (swapTools) tools.reverse();
    const roots = `
      <header class="ng-head"${member}>Note</header>
      <div class="markdown-body"${member}>Text</div>
      <div class="attachments"${member}>
        ${[0, 1].map(i => `<div tabindex="0" class="attachment${id === "n1" && selectedIndex === i ? " selected" : ""}" data-attachment-index="${i}">File</div>`).join("")}
      </div>
      <div class="msg-tools"${member}>${tools.join("")}</div>
      <div class="question-pane" data-note-reply="${id}"${member}><textarea name="reply">Draft</textarea></div>`;
    return flat ? roots : `<section data-note-card="${id}"><div class="note-group-slot">${roots}</div></section>`;
  };
  const layer = '<div class="an-layer"><div class="an-editor" style="overflow-y:scroll"><textarea>Annotation</textarea></div></div>';
  const preview = '<aside class="attachment-preview"><div class="attachment-preview-body" style="overflow-y:scroll" tabindex="0"></div></aside>';
  const page = new JSDOM(`<div id="app"><div data-inbox-request="n1">
    <div class="popup-shell"><div class="popup-main">
      <header class="navbar"><button>Minimize</button></header>
      <div class="content" style="overflow-y:scroll">${card("n1")}${card("n2")}</div>
      <div class="footer"><button>Send</button></div>
    </div>${layer}${flat ? layer + preview : `<div class="note-group-layers">${layer}${preview}</div>`}</div>
  </div></div>`, { runScripts: "outside-only" });
  try {
    const { document } = page.window;
    page.window.__ng = { unmocked: [], calls: [{ command: "popup_init", args: {} }, { command: "popup_show_window", args: {} }] };
    for (const scroll of document.querySelectorAll('[style*="overflow-y"]')) {
      Object.defineProperties(scroll, { scrollHeight: { value: 730 }, clientHeight: { value: 720 } });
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

test("flattening a group changes only raw DOM and rectangle paths", () => {
  for (const focused of [draftSelector, ".attachment-preview-body", ":is(.note-group-layers > .an-layer, .an-layer + .an-layer) textarea", ".footer button", ".navbar button"]) {
    const base = groupSnapshot({ focused });
    const cand = groupSnapshot({ flat: true, focused });
    assert.deepEqual(groupDifferences(base, cand), []);
    const raw = groupDifferences(base, cand, parseKinds());
    assert.deepEqual([...new Set(raw.map(([kind]) => kind))], ["DOM", "rects"]);
    assert.ok(raw.some(([kind, detail]) => kind === "rects" && detail.includes("/section[")));
  }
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
  const base = { dom: dom("<textarea>Draft</textarea>") };
  const cand = { dom: dom("<textarea>Draft</textarea><button>Send</button>") };
  expectDifferences(t, differences(base, cand, parseKinds(), "standalone.note.light.600.zh"), [
    ["DOM", "#app/button[2]: node added <button>"],
  ]);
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
