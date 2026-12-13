import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import InboxFlightView from "./InboxFlightView.vue";
import { arrivalTiming } from "./inboxArrival";

const native = vi.hoisted(() => ({
  workspace: vi.fn(),
  plan: (_: { payload: unknown }) => {},
}));
vi.mock("./inboxWorkspace", () => ({ workspace: native.workspace }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_: string, fn: typeof native.plan) => {
    native.plan = fn;
    return () => {};
  },
}));

let view: VueWrapper;
let hidden: boolean;
let frame: FrameRequestCallback;
const plan = { id: "a", badge: "codex", origin: { x: 420, y: 307 }, target: { x: 32, y: 40 } };
const duration = arrivalTiming.appear + arrivalTiming.first + arrivalTiming.second + arrivalTiming.fly;
beforeEach(async () => {
  hidden = true;
  native.workspace.mockClear();
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  vi.spyOn(performance, "now").mockReturnValue(0);
  vi.stubGlobal("requestAnimationFrame", (fn: FrameRequestCallback) => { frame = fn; return 1; });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  view = mount(InboxFlightView, { global: { stubs: { BrandBadge: true } } });
  await flushPromises();
});
afterEach(() => { view.unmount(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

it("waits for visibility, bounces once at screen center and retargets the same flight", async () => {
  expect(native.workspace).toHaveBeenCalledWith({ kind: "flightReady" });
  native.plan({ payload: plan });
  expect(view.find(".inbox-arrival-floater").exists()).toBe(false);
  hidden = false;
  document.dispatchEvent(new Event("visibilitychange"));
  await flushPromises();
  frame(arrivalTiming.appear);
  const icon = view.get(".inbox-arrival-floater");
  expect(icon.attributes("style")).toContain("translate3d(376px, 263px, 0)");
  native.plan({ payload: { ...plan, id: "b", badge: "claude", target: { x: 760, y: 431 } } });
  await flushPromises();
  expect(view.findAll(".inbox-arrival-floater")).toHaveLength(1);
  expect(icon.attributes("data-arrival-badge")).toBe("claude");
  frame(duration - 1);
  const point = icon.attributes("style")!.match(/translate3d\(([^p]+)px, ([^p]+)px/)!;
  expect(Number(point[1])).toBeCloseTo(716, 1);
  expect(Number(point[2])).toBeCloseTo(387, 1);
  frame(duration);
  await flushPromises();
  expect(view.find(".inbox-arrival-floater").exists()).toBe(false);
  expect(native.workspace).toHaveBeenLastCalledWith({ kind: "flightEnded", id: "b" });
});
it("discards a cancelled flight without replaying it on the next show", async () => {
  hidden = false;
  native.plan({ payload: plan });
  await flushPromises();
  native.plan({ payload: null });
  document.dispatchEvent(new Event("visibilitychange"));
  await flushPromises();
  expect(view.find(".inbox-arrival-floater").exists()).toBe(false);
  expect(native.workspace).toHaveBeenCalledTimes(1);
});
