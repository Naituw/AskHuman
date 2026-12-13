import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import InboxFlightView from "./InboxFlightView.vue";
import { arrivalTiming } from "./inboxArrival";

const native = vi.hoisted(() => ({
  workspace: vi.fn(),
  invoke: vi.fn(),
  plan: (_: { payload: unknown }) => {},
}));
vi.mock("../../lib/platform", () => ({ isMac: true }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native.invoke }));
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
  native.invoke.mockReset().mockResolvedValue(false);
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  vi.spyOn(performance, "now").mockReturnValue(0);
  vi.stubGlobal("requestAnimationFrame", (fn: FrameRequestCallback) => { frame = fn; return 1; });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  view = mount(InboxFlightView, { global: { stubs: { BrandBadge: true } } });
  await flushPromises();
});
afterEach(() => { view.unmount(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

it("keeps each badge on its own clock and redirects an active mini flight without restarting it", async () => {
  expect(native.workspace).toHaveBeenCalledWith({ kind: "flightReady" });
  native.plan({ payload: [plan] });
  expect(view.find(".inbox-arrival-floater").exists()).toBe(false);
  hidden = false;
  document.dispatchEvent(new Event("visibilitychange"));
  await flushPromises();
  frame(arrivalTiming.appear);
  const icon = view.get('[data-arrival-id="a"]');
  expect(icon.attributes("style")).toContain("translate3d(376px, 263px, 0)");
  vi.mocked(performance.now).mockReturnValue(400);
  const main = { ...plan, target: { x: 760, y: 431 } };
  const b = { ...plan, id: "b", badge: "claude", origin: { x: 500, y: 307 } };
  const c = { ...plan, id: "c", origin: { x: 340, y: 307 } };
  native.plan({ payload: [main, b, c] });
  await flushPromises();
  frame(400 + arrivalTiming.appear);
  expect(view.findAll(".inbox-arrival-floater")).toHaveLength(3);
  expect(view.get('[data-arrival-id="b"]').attributes("style")).toContain("translate3d(456px, 263px, 0)");
  expect(view.get('[data-arrival-id="c"]').attributes("style")).toContain("translate3d(296px, 263px, 0)");
  expect(icon.attributes("data-arrival-badge")).toBe("codex");
  frame(duration - 1);
  const point = icon.attributes("style")!.match(/translate3d\(([^p]+)px, ([^p]+)px/)!;
  expect(Number(point[1])).toBeCloseTo(716, 1);
  expect(Number(point[2])).toBeCloseTo(387, 1);
  frame(duration);
  await flushPromises();
  expect(native.workspace).toHaveBeenLastCalledWith({ kind: "flightEnded", id: "a", landed: true });
  native.plan({ payload: [main, b, c] });
  await flushPromises();
  expect(view.findAll(".inbox-arrival-floater")).toHaveLength(2);
  native.plan({ payload: [b] });
  await flushPromises();
  expect(view.findAll(".inbox-arrival-floater")).toHaveLength(1);
  frame(duration + 400);
  await flushPromises();
  expect(view.find(".inbox-arrival-floater").exists()).toBe(false);
  expect(native.workspace).toHaveBeenLastCalledWith({ kind: "flightEnded", id: "b", landed: true });
});
it("checks each destination once and shrinks only the covered badge to a transparent point", async () => {
  hidden = false;
  native.invoke.mockImplementation(async (_, { id }) => id === "a");
  native.plan({ payload: [plan, { ...plan, id: "b", target: { x: 32, y: 120 } }] });
  await flushPromises();
  const a = view.get<HTMLElement>('[data-arrival-id="a"]').element;
  const b = view.get<HTMLElement>('[data-arrival-id="b"]').element;
  frame(duration - 300);
  expect(native.invoke).not.toHaveBeenCalled();
  frame(duration - 230);
  await flushPromises();
  frame(duration - 180);
  expect(a.style.opacity).toBe("1");
  frame(duration - 90);
  expect(a.style.opacity).toBe("0.5");
  expect(b.style.opacity).toBe("1");
  frame(duration);
  expect(a.style.opacity).toBe("0");
  expect(a.style.transform).toContain("scale(0.03125)");
  expect(b.style.opacity).toBe("1");
  expect(b.style.transform).toContain("scale(0.34375)");
  expect(native.invoke.mock.calls).toEqual([
    ["popup_flight_covered", { id: "a" }], ["popup_flight_covered", { id: "b" }],
  ]);
});
it("discards a cancelled flight without replaying it on the next show", async () => {
  hidden = false;
  native.plan({ payload: [plan] });
  await flushPromises();
  native.plan({ payload: [] });
  document.dispatchEvent(new Event("visibilitychange"));
  await flushPromises();
  expect(view.find(".inbox-arrival-floater").exists()).toBe(false);
  expect(native.workspace).toHaveBeenCalledTimes(1);
});
