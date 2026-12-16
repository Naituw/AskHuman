import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import InboxRowMenu from "./InboxRowMenu.vue";

enableAutoUnmount(afterEach);

function open(props: Record<string, unknown> = {}) {
  const outside = document.createElement("button");
  document.body.append(outside);
  const wrapper = mount(InboxRowMenu, {
    props: { x: 400, y: 40, rowActions: false, ...props },
    slots: { default: '<button type="button" role="menuitem" class="irm-item">One</button>' },
    global: { plugins: [i18n] },
    attachTo: document.body,
  });
  return { wrapper, outside };
}
const menu = () => document.body.querySelector<HTMLElement>(".inbox-row-menu")!;
const press = (target: Element, type: string) => target.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true }));

describe("InboxRowMenu", () => {
  beforeEach(() => {
    // jsdom lays nothing out: the menu is 200 by 100 wherever it is.
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      const size = this.classList.contains("inbox-row-menu") ? { width: 200, height: 100 } : { width: 0, height: 0 };
      return { x: 0, y: 0, left: 0, top: 0, right: size.width, bottom: size.height, ...size, toJSON() {} } as DOMRect;
    });
  });
  afterEach(() => {
    vi.restoreAllMocks();
    document.body.replaceChildren();
  });

  describe("placement from an anchor", () => {
    it("ends at the point by default, for a button at the right edge of a toolbar", async () => {
      open({ anchor: document.body });
      await flushPromises();
      expect(menu().style.left).toBe("200px");
    });

    it("starts at the point with alignStart, for a name whose list hangs from its left edge", async () => {
      open({ anchor: document.body, alignStart: true });
      await flushPromises();
      expect(menu().style.left).toBe("400px");
    });

    it("slides back inside a narrow window either way", async () => {
      window.innerWidth = 500;
      open({ anchor: document.body, alignStart: true });
      await flushPromises();
      expect(menu().style.left).toBe("292px");
      window.innerWidth = 1024;
    });
  });

  describe("the press that dismisses it", () => {
    it("closes on a press outside and passes the click on by default", async () => {
      const { wrapper, outside } = open();
      const clicked = vi.fn();
      outside.addEventListener("click", clicked);
      press(outside, "pointerdown");
      press(outside, "pointerup");
      press(outside, "click");
      expect(wrapper.emitted("close")).toHaveLength(1);
      expect(clicked).toHaveBeenCalledTimes(1);
    });

    it("keeps the click it ends in from the page below when modal, and only that one", async () => {
      const { wrapper, outside } = open({ modal: true });
      const clicked = vi.fn();
      outside.addEventListener("click", clicked);
      press(outside, "pointerdown");
      press(outside, "pointerup");
      press(outside, "click");
      expect(wrapper.emitted("close")).toHaveLength(1);
      expect(clicked).not.toHaveBeenCalled();
      press(outside, "click");
      expect(clicked).toHaveBeenCalledTimes(1);
    });

    it("does not leave the guard behind when the press ends without a click", async () => {
      const { outside } = open({ modal: true });
      const clicked = vi.fn();
      outside.addEventListener("click", clicked);
      press(outside, "pointerdown");
      // A drag that ends elsewhere: no click follows the release.
      press(outside, "pointerup");
      await new Promise(resolve => setTimeout(resolve, 0));
      press(outside, "click");
      expect(clicked).toHaveBeenCalledTimes(1);
    });

    it("leaves a press inside the menu to the menu", async () => {
      const { wrapper } = open({ modal: true });
      press(menu().querySelector("button")!, "pointerdown");
      expect(wrapper.emitted("close")).toBeUndefined();
    });
  });
});
