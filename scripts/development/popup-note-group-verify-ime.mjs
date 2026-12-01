import assert from "node:assert/strict";
import { runVerification } from "./popup-note-group-verify-browser.mjs";

export function observeEditor(id) {
  const area = verify.editor(id);
  const chain = node => {
    const ancestors = [];
    const boundary = node.closest(".content, .popup-shell");
    for (let el = node; el; el = el.parentElement) {
      ancestors.push(el);
      if (el === boundary) break;
    }
    return ancestors;
  };
  const baseline = chain(area);
  const dock = verify.visit().querySelector(".composer-dock");
  const target = dock.querySelector(".composer-dock-target");
  const selection = () => [area.selectionStart, area.selectionEnd, area.selectionDirection];
  const events = [];
  const moves = [];
  const changeStart = __ng.changes.length;
  const callStart = __ng.calls.length;
  const sentStart = __ng.sent.length;
  for (const type of ["compositionstart", "compositionupdate", "compositionend", "beforeinput", "input", "blur", "focusout", "focusin"]) {
    document.addEventListener(type, event => {
      if (event.target !== area) return;
      events.push({
        type, data: event.data, inputType: event.inputType, isComposing: event.isComposing, isTrusted: event.isTrusted,
        selection: selection(),
      });
    }, true);
  }
  new MutationObserver(records => {
    for (const record of records) {
      for (const [type, nodes] of [["removed", record.removedNodes], ["added", record.addedNodes]]) {
        for (const node of nodes) {
          if (baseline.includes(node) || node === dock || node === target) {
            moves.push({ type, node: node.nodeName, class: node.className, parent: record.target.className,
              afterEnd: events.some(event => event.type === "compositionend") });
          }
        }
      }
    }
  }).observe(document.body, { childList: true, subtree: true });

  return () => {
    const actual = verify.visit() ? verify.editor(id) : null;
    const current = actual ? chain(actual) : [];
    return {
      sameNode: actual === area, sameChain: current.length === baseline.length && current.every((el, i) => el === baseline[i]),
      focused: document.activeElement === area, value: area.value, selection: selection(),
      docked: target.contains(area), dockVisible: dock.getClientRects().length > 0,
      sameDock: verify.visit()?.querySelector(".composer-dock") === dock && dock.querySelector(".composer-dock-target") === target,
      model: __ng.readCommitted(id), changes: __ng.changes.slice(changeStart), events, moves,
      sent: __ng.sent.slice(sentStart),
      business: __ng.calls.slice(callStart).filter(({ command }) => ["submit_popup", "cancel_popup", "submit_confirm_action"].includes(command)),
    };
  };
}

export function checkComposition(state, { value, model, selection, docked = false }) {
  assert.equal(state.sameNode, true, "The editing textarea was replaced or removed");
  assert.equal(state.sameChain, true, "The editing textarea's ancestor chain changed");
  assert.equal(state.focused, true, "IME lost its focused textarea");
  assert.equal(state.value, value, "Unexpected marked text");
  assert.equal(state.model, model, "Premature model change");
  if (selection) assert.deepEqual(state.selection, selection, "Unexpected marked selection");
  assert.equal(state.sameDock, true, "The dock section or target was replaced");
  assert.equal(state.docked, docked);
  assert.equal(state.dockVisible, docked);
  assert.deepEqual(state.moves, [], "An editing ancestor was detached or attached");
  assert.deepEqual(state.changes, [], "A model change occurred during composition");
  assert.deepEqual(state.events.filter(({ type }) => ["blur", "focusout", "compositionend"].includes(type)), []);
  assert.deepEqual(state.events.filter(({ type }) => type === "compositionstart").map(e => e.isTrusted), [true]);
  assert.deepEqual(state.sent, []);
  assert.deepEqual(state.business, []);
}

export function checkCommit(state, id, value, selection) {
  assert.equal(state.sameNode, true);
  assert.equal(state.focused, true);
  assert.equal(state.value, value);
  assert.equal(state.model, value);
  assert.deepEqual(state.selection.slice(0, 2), selection);
  assert.deepEqual(state.changes, [{ id, value }]);
  assert.deepEqual(state.events.filter(e => e.type === "compositionend").map(e => e.data), ["中文"]);
  assert.deepEqual(state.business, []);
  assert.deepEqual(state.sent, []);
}

export function compose(client, text) {
  return client.send("Input.imeSetComposition", { text, selectionStart: text.length, selectionEnd: text.length });
}

export const VISIBLE = ".inbox-root[data-view=expanded][data-shifting=no] .inbox-request:not([data-answer-phase]):not([inert])";

export async function wheel(client, deltaY, condition) {
  await client.drive([{ scroll: `${VISIBLE} .content`, deltaY }]);
  await client.wait("wheel moved the content", condition);
  await client.evaluate("(async () => { await verify.paint(); await verify.paint(); })()");
}

export async function activateLongEditor(client, id, dock) {
  await client.wait("long note fills more than one viewport",
    'verify.content().querySelector(".note-message").getBoundingClientRect().height > verify.content().clientHeight');
  await wheel(client, 10_000, "verify.content().scrollTop === verify.content().scrollHeight - verify.content().clientHeight");
  await client.drive([{ click: `${VISIBLE} .question-pane textarea` }]);
  if (dock) {
    await wheel(client, -420, "verify.visit().querySelector('.composer-dock-target textarea') === document.activeElement");
  }
  assert.equal(await client.evaluate(`verify.editor("${id}") === document.activeElement`), true);
}

async function dockRound(client, docked) {
  const { evaluate, open, drive, wait } = client;
  const name = docked ? "dock defers return while n1 takes over" : "inline composition defers docking";
  await open({ start: [3], paragraphs: 40 });
  await activateLongEditor(client, "n3", docked);
  await evaluate(`verify.readEditor = (${observeEditor})("n3")`);
  async function step(label) {
    const state = await evaluate("verify.readEditor()");
    console.log(JSON.stringify({ scenario: name, step: label, ...state }));
    return state;
  }
  assert.equal((await step("initial")).model, "");
  await compose(client, "zh");
  const marked = await step("zh");
  checkComposition(marked, { value: "zh", model: "", docked });
  if (docked) {
    await evaluate("__ng.add(1)");
    await client.cards(["n1", "n3"]);
    await evaluate("(async () => { await verify.paint(); await verify.paint(); })()");
    checkComposition(await step("older representative arrives"), { value: "zh", model: "", docked, selection: marked.selection });
    await evaluate("__ng.add(2)");
    await client.cards(["n1", "n2", "n3"]);
    checkComposition(await step("unrelated editor's card arrives"), { value: "zh", model: "", docked, selection: marked.selection });
    await evaluate('__ng.end("n2")');
    await client.cards(["n1", "n3"]);
    checkComposition(await step("unrelated editor's card leaves"), { value: "zh", model: "", docked, selection: marked.selection });
    await wheel(client, 10_000, "verify.content().scrollTop === verify.content().scrollHeight - verify.content().clientHeight");
    checkComposition(await step("wheel back toward home"), { value: "zh", model: "", docked, selection: marked.selection });
  } else {
    const top = await evaluate("verify.content().scrollTop");
    await wheel(client, -420, `verify.content().scrollTop < ${top}`);
    checkComposition(await step("wheel requests dock"), { value: "zh", model: "", docked, selection: marked.selection });
  }
  await compose(client, "中文");
  checkComposition(await step("中文"), { value: "中文", model: "", docked });
  await drive([{ type: "中文" }]);
  if (docked) {
    await wait("composer returns after commit",
      "!verify.visit().querySelector('.composer-dock-target textarea') && verify.pane('n3').querySelector('textarea') === document.activeElement");
  }
  const final = await step("commit");
  checkCommit(final, "n3", "中文", [2, 2]);
  if (!docked) {
    await wheel(client, -420, "verify.visit().querySelector('.composer-dock-target textarea') === document.activeElement");
  }
  const moved = await step("move after commit");
  assert.equal(moved.sameNode, true);
  assert.equal(moved.sameDock, true);
  assert.equal(moved.sameChain, false);
  assert.equal(moved.docked, !docked);
  assert.equal(moved.dockVisible, !docked);
  assert.deepEqual(moved.moves.map(move => [move.type, move.afterEnd]), [["removed", true], ["added", true]]);
}

// `click: false` composes in the field that is open and focused by default, which the user never activated.
async function inlineRound(client, { name, start, id, seed = "", selected, hold, transitions, click = true }) {
  const { open, drive, evaluate, wait } = client;
  await open({ start, hold });
  const selector = start.length === 1 ? ".question-pane textarea" : `[data-note-reply=${id}] textarea`;
  if (click) await drive([{ click: `${VISIBLE} ${selector}` }]);
  if (seed) await drive([{ type: seed }]);
  if (selected) await evaluate(`verify.editor("${id}").setSelectionRange(${selected[0]}, ${selected[1]}, "backward")`);
  await evaluate(`verify.readEditor = (${observeEditor})("${id}")`);

  async function step(label) {
    const state = await evaluate("verify.readEditor()");
    console.log(JSON.stringify({ scenario: name, step: label, ...state }));
    return state;
  }

  const initial = await step("initial");
  assert.equal(initial.model, seed);
  assert.equal(initial.focused, true);
  if (selected) assert.deepEqual(initial.selection, [...selected, "backward"]);

  const prefix = selected ? seed.slice(0, selected[0]) : "";
  const suffix = selected ? seed.slice(selected[1]) : "";
  await compose(client, "zh");
  const marked = await step("zh");
  checkComposition(marked, { value: prefix + "zh" + suffix, model: seed });
  assert.deepEqual(marked.selection.slice(0, 2), [prefix.length + 2, prefix.length + 2]);
  for (const [label, action, ids, representative] of transitions) {
    await evaluate(action);
    await client.cards(ids, representative);
    const state = await step(label);
    checkComposition(state, { value: marked.value, model: seed, selection: marked.selection });
  }
  for (const text of ["中", "中文"]) {
    await compose(client, text);
    const state = await step(text);
    checkComposition(state, { value: prefix + text + suffix, model: seed });
    assert.deepEqual(state.selection.slice(0, 2), [prefix.length + text.length, prefix.length + text.length]);
  }

  await drive([{ type: "中文" }]);
  const end = prefix.length + 2;
  const final = prefix + "中文" + suffix;
  checkCommit(await step("commit"), id, final, [end, end]);
  await drive([{ type: "!" }]);
  await wait("ordinary character in the same model", `__ng.readCommitted("${id}") === ${JSON.stringify(prefix + "中文!" + suffix)}`);
  const after = await step("ordinary character");
  assert.equal(after.sameNode, true);
  assert.deepEqual(after.changes, [{ id, value: final }, { id, value: prefix + "中文!" + suffix }]);
}

const lateMemberTransitions = [
  ["1→2", "__ng.add(5)", ["n3", "n5"]],
  ["n2 starts loading", `__ng.add(2); (async () => {
    const deadline = performance.now() + 5000;
    while (!__ng.calls.some(c => c.command === "popup_init" && c.args.requestId === "n2")) {
      if (performance.now() >= deadline) throw new Error("n2 never requested its form");
      await verify.paint();
    }
  })()`, ["n3", "n5"]],
  ["n2 ready and takes over", "__ng.releaseReady()", ["n2", "n3", "n5"]],
  ["insert middle n4", "__ng.add(4)", ["n2", "n3", "n4", "n5"]],
  ["middle n4 leaves", '__ng.end("n4")', ["n2", "n3", "n5"]],
  ["n5 leaves", '__ng.end("n5")', ["n2", "n3"]],
  ["representative n2 leaves", '__ng.end("n2")', ["n3"]],
];

async function main(client) {
  await inlineRound(client, { name: "empty n3, late n2, removals", start: [3], id: "n3", hold: "n2", transitions: lateMemberTransitions });
  await inlineRound(client, { name: "empty n3 in the default field, late n2, removals", start: [3], id: "n3", hold: "n2", click: false, transitions: lateMemberTransitions });
  await inlineRound(client, {
    name: "n2 non-representative, selected substring", start: [1, 2], id: "n2", seed: "preREPLACEsuffix", selected: [3, 10],
    transitions: [["representative n1 leaves", '__ng.end("n1")', ["n2"]]],
  });
  await dockRound(client, true);
  await dockRound(client, false);
}

if (process.argv[1] === new URL(import.meta.url).pathname) await runVerification(main);
