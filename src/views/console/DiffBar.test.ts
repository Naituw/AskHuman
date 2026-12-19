import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { DiffStatPage } from "../../lib/types";
import DiffBar from "./DiffBar.vue";

const git = vi.hoisted(() => ({
  consoleDiffStat: vi.fn(),
  consoleDiffFile: vi.fn(),
  consoleStage: vi.fn(),
}));
vi.mock("../../lib/ipc", () => git);

const page = (project: string, count = 1): DiffStatPage => ({
  root: project,
  files: Array.from({ length: count }, (_, i) => ({ path: project + i, kind: "M", adds: 1, dels: 2 })),
});

function deferStat() {
  let resolve!: (value: DiffStatPage) => void;
  git.consoleDiffStat.mockReturnValueOnce(new Promise<DiffStatPage>(done => { resolve = done; }));
  return resolve;
}

let view: VueWrapper;
beforeEach(() => {
  i18n.global.locale.value = "en";
  git.consoleDiffStat.mockReset().mockImplementation(async project => page(project));
  git.consoleDiffFile.mockReset().mockResolvedValue({ lines: [{ kind: "add", text: "new line" }] });
  git.consoleStage.mockReset().mockResolvedValue(1);
});
afterEach(() => view.unmount());

function open() {
  view = mount(DiffBar, { props: { project: "A", editTick: 0 }, global: { plugins: [i18n] } });
}

it("runs the queued project as soon as the first request settles and never displays its stale reply", async () => {
  const a = deferStat();
  const b = deferStat();
  open();
  await view.setProps({ project: "B" });
  await view.setProps({ editTick: 1 });
  window.dispatchEvent(new Event("focus"));
  expect(view.get<HTMLButtonElement>(".diffbar-row .btn").element.disabled).toBe(true);
  expect(git.consoleDiffStat.mock.calls).toEqual([["A"]]);
  a(page("A", 42));
  await flushPromises();
  expect(git.consoleDiffStat.mock.calls).toEqual([["A"], ["B"]]);
  expect(view.find(".diffbar-stat").exists()).toBe(false);
  expect(view.find(".diff-file").exists()).toBe(false);
  b(page("B"));
  await flushPromises();
  expect(view.get(".d-adds").text()).toBe("+1");
  await view.get(".diffbar-head").trigger("click");
  await flushPromises();
  expect(view.get(".fpath").text()).toBe("B0");
});

it("publishes each valid B response during continuous ticks and coalesces each burst into one follow-up", async () => {
  open();
  await flushPromises();
  const replies = [deferStat(), deferStat(), deferStat(), deferStat()];
  await view.setProps({ project: "B" });
  for (let i = 0; i < 3; i++) {
    await view.setProps({ editTick: i + 1 });
    window.dispatchEvent(new Event("focus"));
    window.dispatchEvent(new Event("focus"));
    replies[i](page("B", i + 1));
    await flushPromises();
    expect(view.get(".d-adds").text()).toBe("+" + (i + 1));
    expect(view.get<HTMLButtonElement>(".diffbar-row .btn").element.disabled).toBe(false);
    expect(git.consoleDiffStat).toHaveBeenCalledTimes(i + 3);
  }
  replies[3](page("B", 4));
  await flushPromises();
  expect(view.get(".d-adds").text()).toBe("+4");
  expect(git.consoleDiffStat.mock.calls).toEqual([["A"], ["B"], ["B"], ["B"], ["B"]]);
});

it("waits for a previous project's file read and drops its hunks before refreshing the new project", async () => {
  let finish!: (value: unknown) => void;
  git.consoleDiffFile.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  open();
  await flushPromises();
  await view.get(".diffbar-head").trigger("click");
  await flushPromises();
  await view.get(".diff-file-main").trigger("click");
  git.consoleDiffStat.mockClear();
  await view.setProps({ project: "B" });
  expect(git.consoleDiffStat).not.toHaveBeenCalled();
  finish({ lines: [{ kind: "add", text: "from A" }] });
  await flushPromises();
  expect(git.consoleDiffStat.mock.calls).toEqual([["B"]]);
  await view.get(".diffbar-head").trigger("click");
  expect(view.get(".fpath").text()).toBe("B0");
  expect(view.find(".hunks").exists()).toBe(false);
});

it("clears visible paths, totals and confirmation and blocks staging until B has its own results", async () => {
  open();
  await flushPromises();
  const a = deferStat();
  const b = deferStat();
  await view.get(".diffbar-head").trigger("click");
  expect(view.get(".fpath").text()).toBe("A0");
  await view.get(".diffbar-row .btn").trigger("click");
  expect(view.find(".stage-confirm-text").exists()).toBe(true);
  await view.setProps({ project: "B" });
  expect(view.find(".stage-confirm-text, .diff-file, .diffbar-stat, .d-adds").exists()).toBe(false);
  const button = view.get<HTMLButtonElement>(".diffbar-row .btn");
  expect(button.element.disabled).toBe(true);
  button.element.click();
  expect(git.consoleStage).not.toHaveBeenCalled();
  a(page("A", 10));
  await flushPromises();
  expect(view.find(".diffbar-stat").exists()).toBe(false);
  expect(button.element.disabled).toBe(true);
  b(page("B"));
  await flushPromises();
  expect(view.get<HTMLButtonElement>(".diffbar-row .btn").element.disabled).toBe(false);
  await view.get(".diffbar-row .btn").trigger("click");
  await view.get(".btn.primary").trigger("click");
  expect(git.consoleStage.mock.calls).toEqual([["B", ["B0"]]]);
});

it("discards an older generation even when switching back to A and skips superseded B", async () => {
  const old = deferStat();
  const latest = deferStat();
  open();
  await view.setProps({ project: "B" });
  await view.setProps({ project: "A" });
  old(page("A", 12));
  await flushPromises();
  expect(git.consoleDiffStat.mock.calls).toEqual([["A"], ["A"]]);
  expect(view.find(".diffbar-stat").exists()).toBe(false);
  latest(page("A", 2));
  await flushPromises();
  expect(view.get(".d-adds").text()).toBe("+2");
});

it("mounts no collapsed file rows and retains the open hunk across a fold", async () => {
  git.consoleDiffStat.mockResolvedValue(page("A", 50));
  open();
  await flushPromises();
  expect(view.findAll(".diff-file")).toHaveLength(0);
  await view.get(".diffbar-head").trigger("click");
  expect(view.findAll(".diff-file")).toHaveLength(50);
  await view.get(".diff-file-main").trigger("click");
  await flushPromises();
  expect(view.get(".hunks").text()).toContain("new line");
  await view.get(".diffbar-head").trigger("click");
  expect(view.findAll(".diff-file")).toHaveLength(0);
  await view.get(".diffbar-head").trigger("click");
  expect(view.get(".hunks").text()).toContain("new line");
  expect(git.consoleDiffFile).toHaveBeenCalledTimes(1);
});
