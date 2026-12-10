// useTip: the window's one floating tip, drawn over whatever carries a `data-tip`.
import { nextTick, ref } from "vue";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useTip } from "./useTip";

/** A box with a position and a size, as the browser would report it. */
function box(left: number, top: number, width: number, height: number): DOMRect {
  return {
    x: left,
    y: top,
    left,
    top,
    width,
    height,
    right: left + width,
    bottom: top + height,
    toJSON: () => ({}),
  };
}

function setup(hostBox = box(0, 0, 800, 600)) {
  const host = document.createElement("div");
  host.getBoundingClientRect = () => hostBox;
  const bubble = document.createElement("div");
  Object.defineProperty(bubble, "offsetWidth", { value: 200 });
  Object.defineProperty(bubble, "offsetHeight", { value: 40 });
  host.appendChild(bubble);
  document.body.appendChild(host);
  const api = useTip(ref(host), ref(bubble));
  host.addEventListener("mouseover", api.onOver);
  host.addEventListener("mouseout", api.onOut);
  return { host, bubble, ...api };
}

/** A control that carries a tip, placed in the host at the given box. */
function carrier(host: HTMLElement, text: string, at: DOMRect) {
  const el = document.createElement("span");
  el.setAttribute("data-tip", text);
  el.getBoundingClientRect = () => at;
  host.appendChild(el);
  return el;
}

const over = (el: Element) => el.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
const out = (el: Element, relatedTarget: Element | null = null) =>
  el.dispatchEvent(new MouseEvent("mouseout", { bubbles: true, relatedTarget }));

beforeEach(() => {
  document.body.innerHTML = "";
});

afterEach(() => {
  document.body.innerHTML = "";
});

describe("useTip", () => {
  it("shows the text above the control, centred on it", async () => {
    const { host, tip } = setup();
    const el = carrier(host, "Why this exists", box(400, 300, 16, 16));
    over(el);
    await nextTick();
    expect(tip.text).toBe("Why this exists");
    expect(tip.on).toBe(true);
    // centre of the control (408) minus half the bubble (100); above it by the bubble's height and the gap
    expect(tip.left).toBe(308);
    expect(tip.top).toBe(252);
  });

  it("measures from the host, not from the page", async () => {
    const { host, tip } = setup(box(200, 50, 800, 600));
    const el = carrier(host, "Placed in the host", box(600, 350, 16, 16));
    over(el);
    await nextTick();
    expect(tip.left).toBe(608 - 100 - 200);
    expect(tip.top).toBe(350 - 40 - 8 - 50);
  });

  it("keeps the bubble inside the window at either edge", async () => {
    const { host, tip } = setup();
    over(carrier(host, "Near the left edge", box(0, 300, 16, 16)));
    await nextTick();
    expect(tip.left).toBe(8);

    out(host.lastElementChild!);
    over(carrier(host, "Near the right edge", box(790, 300, 16, 16)));
    await nextTick();
    expect(tip.left).toBe(800 - 200 - 8);
  });

  it("goes below the control when there is no room above it", async () => {
    const { host, tip } = setup();
    const el = carrier(host, "Close to the top", box(400, 10, 16, 16));
    over(el);
    await nextTick();
    expect(tip.top).toBe(10 + 16 + 8);
  });

  it("is gone when the pointer or the focus leaves the control", async () => {
    const { host, tip } = setup();
    const el = carrier(host, "Briefly", box(400, 300, 16, 16));
    over(el);
    await nextTick();
    expect(tip.on).toBe(true);
    out(el);
    expect(tip.on).toBe(false);
  });

  it("stays while the pointer moves between the parts of the same control", async () => {
    const { host, tip } = setup();
    const el = carrier(host, "A control with parts", box(400, 300, 16, 16));
    const part = document.createElement("i");
    el.appendChild(part);
    over(el);
    await nextTick();
    out(el, part);
    expect(tip.on).toBe(true);
  });

  it("takes the text of whichever control the pointer is over now", async () => {
    const { host, tip } = setup();
    const first = carrier(host, "First", box(100, 300, 16, 16));
    const second = carrier(host, "Second", box(500, 300, 16, 16));
    over(first);
    await nextTick();
    out(first, second);
    over(second);
    await nextTick();
    expect(tip.text).toBe("Second");
    expect(tip.on).toBe(true);
    expect(tip.left).toBe(508 - 100);
  });

  it("says nothing for something that carries no text", async () => {
    const { host, tip } = setup();
    over(carrier(host, "", box(400, 300, 16, 16)));
    const plain = document.createElement("span");
    host.appendChild(plain);
    over(plain);
    await nextTick();
    expect(tip.on).toBe(false);
  });

  it("can be put away by the window, for example when the page scrolls", async () => {
    const { host, tip, hide } = setup();
    over(carrier(host, "Scrolled away", box(400, 300, 16, 16)));
    await nextTick();
    hide();
    expect(tip.on).toBe(false);
  });

  it("does not appear for a control it was moved away from before the bubble was measured", async () => {
    const { host, tip, hide } = setup();
    over(carrier(host, "Too late", box(400, 300, 16, 16)));
    hide();
    await nextTick();
    expect(tip.on).toBe(false);
  });
});
