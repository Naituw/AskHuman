import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { h, ref, type VNode } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import InboxRowMenu from "./InboxRowMenu.vue";

enableAutoUnmount(afterEach);

function open(props: Record<string, unknown> = {}, items: string | (() => VNode[]) = '<button type="button" role="menuitem" class="irm-item">One</button>') {
  const outside = document.createElement("button");
  document.body.append(outside);
  const wrapper = mount(InboxRowMenu, {
    props: { x: 400, y: 40, rowActions: false, ...props },
    slots: { default: items },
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

  it("skips disabled items in document order with a Safari 13 compatible selector", async () => {
    open({}, `
      <button role="menuitemradio">First</button>
      <button role="menuitem" disabled>Unavailable</button>
      <button role="menuitemradio" disabled aria-checked="true">Unavailable choice</button>
      <button role="menuitem">Last</button>
    `);
    const query = vi.spyOn(menu(), "querySelectorAll");
    await flushPromises();
    expect(document.activeElement?.textContent).toBe("First");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown" }));
    expect(document.activeElement?.textContent).toBe("Last");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp" }));
    expect(document.activeElement?.textContent).toBe("First");
    expect(query).not.toHaveBeenCalledWith(expect.stringContaining(":is("));
  });

  it("fits late menu items and restores focus only when the focused item disappears", async () => {
    const labels = ref(["Filter", "Agents"]);
    const y = window.innerHeight - 120;
    const { outside } = open({ y }, () => labels.value.map(label => h("button", { role: "menuitem", key: label }, label)));
    await flushPromises();
    expect(menu().style.top).toBe(`${y}px`);
    expect(document.activeElement?.textContent).toBe("Filter");

    vi.spyOn(menu(), "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 200, 150));
    labels.value.push("Pause");
    await flushPromises();
    expect(menu().style.top).toBe(`${window.innerHeight - 150 - 8}px`);
    labels.value.shift();
    await flushPromises();
    expect(document.activeElement?.textContent).toBe("Agents");
    outside.focus();
    labels.value.pop();
    await flushPromises();
    expect(document.activeElement).toBe(outside);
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

    it("does not hold back the next click after a secondary-button press", async () => {
      const { wrapper, outside } = open({ modal: true });
      const clicked = vi.fn();
      outside.addEventListener("click", clicked);
      outside.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 2 }));
      expect(wrapper.emitted("close")).toHaveLength(1);
      press(outside, "click");
      expect(clicked).toHaveBeenCalledTimes(1);
    });

    it("leaves a press inside the menu to the menu", async () => {
      const { wrapper } = open({ modal: true });
      press(menu().querySelector("button")!, "pointerdown");
      expect(wrapper.emitted("close")).toBeUndefined();
    });

    it("keeps items unhighlighted on pointer open until arrow keys move focus", async () => {
      const { wrapper } = open({ persistent: true, autoFocusItem: false }, [
        '<button type="button" role="menuitem">First</button>',
        '<button type="button" role="menuitem">Second</button>',
      ].join(""));
      await flushPromises();
      const buttons = [...menu().querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
      expect(document.activeElement).toBe(menu());
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
      expect(document.activeElement).toBe(buttons[0]);
      wrapper.unmount();

      const up = open({ persistent: true, autoFocusItem: false }, [
        '<button type="button" role="menuitem">First</button>',
        '<button type="button" role="menuitem">Second</button>',
      ].join(""));
      await flushPromises();
      const upButtons = [...menu().querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
      expect(document.activeElement).toBe(menu());
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));
      expect(document.activeElement).toBe(upButtons[1]);
      up.wrapper.unmount();
    });
  });
});
