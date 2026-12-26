import { mount } from "@vue/test-utils";
import { h } from "vue";
import { expect, it, vi } from "vitest";
import { usePreviewDivider } from "./usePreviewDivider";

function mountDivider() {
  const resize = vi.fn();
  const wrapper = mount({
    setup() {
      const { beginDivider } = usePreviewDivider({ mainWidth: () => 820, resize });
      return () => h("div", { onPointerdown: beginDivider });
    },
  });
  const target = wrapper.element as HTMLElement;
  target.setPointerCapture = vi.fn();
  const pointer = (type: string, clientX: number) =>
    target.dispatchEvent(new PointerEvent(type, { clientX, pointerId: 1 }));
  return { wrapper, resize, pointer };
}

it("ignores a stationary divider click", () => {
  const { wrapper, resize, pointer } = mountDivider();
  pointer("pointerdown", 100);
  pointer("pointermove", 100);
  pointer("lostpointercapture", 100);
  expect(resize).not.toHaveBeenCalled();
  wrapper.unmount();
});

it("commits the latest drag extent when pointer capture ends", () => {
  const { wrapper, resize, pointer } = mountDivider();
  pointer("pointerdown", 100);
  pointer("pointermove", 120);
  pointer("pointermove", 135);
  pointer("lostpointercapture", 135);
  expect(resize).toHaveBeenCalledExactlyOnceWith(855, true);
  wrapper.unmount();
});
