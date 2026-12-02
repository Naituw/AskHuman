import assert from "node:assert/strict";
import { test } from "node:test";
import { compareSnapshots } from "./development/popup-baseline-diff.mjs";

const mixed = "inbox.mixed.light.606.en";
const raw = "#app/div[1]/textarea[3]";
const renumbered = "#app/div[1]/textarea[4]";
const question = ["q", "q", "question", "textarea[1]"];
const note = ["q", "n1", "reply", "textarea[1]"];
const sample = (focus, focusAddress) => ({
  state: { focus, focusAddress, selection: { start: 2, end: 4 }, ipc: [] },
});

function differences(left, right, name = mixed, options) {
  const reports = [];
  compareSnapshots(left, right, (kind, detail) => reports.push({ kind, detail }), undefined, name, options);
  return reports;
}

test("an expanded mixed cell matches the same focus address across a renumbered path", () => {
  const before = sample(raw, question);
  const after = sample(renumbered, question);
  assert.deepEqual(differences(before, after), []);
  assert.deepEqual(differences(before, after, "inbox.question.light.420.en").map(({ kind }) => kind), ["state"]);
  assert.deepEqual(differences(before, after, mixed, { rawMixedFocus: true }).map(({ kind }) => kind), ["state"]);
});

test("an expanded mixed cell detects a changed semantic focus target at the same raw path", () => {
  assert.deepEqual(differences(sample(raw, question), sample(raw, note)).map(({ kind }) => kind), ["state"]);
});

test("a missing focus address on either side falls back to the raw focus path", () => {
  for (const [left, right] of [[question, undefined], [undefined, question], [null, null]]) {
    assert.deepEqual(differences(sample(raw, left), sample(raw, right)), []);
    assert.deepEqual(differences(sample(raw, left), sample(renumbered, right)).map(({ kind }) => kind), ["state"]);
  }
});

test("equal mixed focus addresses leave DOM, rectangles, scroll, selection and ordered IPC strict", () => {
  const before = sample(raw, question);
  const after = sample(renumbered, question);
  const div = { tag: "div", attrs: {}, children: [] };
  before.dom = div;
  after.dom = { ...div, children: [{ tag: "button", attrs: {}, children: ["Go to question"] }] };
  before.rects = { viewport: {}, elements: { [raw]: { x: 10 } }, scroll: { "#app": { scrollTop: 0 } } };
  after.rects = { viewport: {}, elements: { [raw]: { x: 11 } }, scroll: { "#app": { scrollTop: 1 } } };
  after.state.selection.start = 3;
  before.state.ipc = [{ command: "first", args: { id: "n1" } }, { command: "second", args: { id: "q" } }];
  after.state.ipc = before.state.ipc.toReversed();
  const reports = differences(before, after);
  assert.deepEqual(reports.map(({ kind }) => kind), ["DOM", "rects", "scroll", "state", "state", "state"]);
  assert.match(reports[3].detail, /^selection:/);
  assert.match(reports[4].detail, /^IPC #\d removed:/);
  assert.match(reports[5].detail, /^IPC #\d added:/);
});
