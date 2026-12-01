import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { JSDOM } from "jsdom";
import { compareSnapshots, parseKinds } from "./development/popup-baseline-diff.mjs";
import { normalizeCalls, normalizeDom } from "./development/popup-baseline-snapshot.mjs";

function dom(markup, visit) {
  const page = new JSDOM(`<div id="app">${markup}</div>`);
  try {
    return normalizeDom(page.window.document.querySelector("#app"), visit);
  } finally {
    page.window.close();
  }
}

function differences(base, cand, kinds) {
  const result = [];
  compareSnapshots(base, cand, (kind, detail) => result.push([kind, detail]), kinds);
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
