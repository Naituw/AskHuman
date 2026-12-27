import { flushPromises } from "@vue/test-utils";
import { ref } from "vue";
import { afterEach, expect, it, vi } from "vitest";
import { normalizeInlineHref } from "./inlineRef";
import { popupRemoteCachedImage, popupRemoteDocumentImage, localImageCreateScope } from "./ipc";
import { cachedRemoteImageUrl, hydrateImages, remoteFigure } from "./markdownImages";
import { applyTheme } from "./theme";

vi.mock("./ipc", () => ({
  localImageCreateScope: vi.fn(),
  popupRemoteDocumentImage: vi.fn(),
  popupRemoteCachedImage: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => scheme + "://localhost/" + token,
}));

const result = {
  index: 7, assetId: "asset", name: "figure.jpg", size: 1024, readyExportPath: null,
  thumbDataUrl: "data:image/jpeg;base64," + btoa(String.fromCharCode(255, 216, 255, 192, 0, 11, 8, 0, 60, 0, 120, 1, 1, 17, 0)),
};
function setup(html: string) {
  const root = document.createElement("div");
  root.innerHTML = html;
  const cachedUrls = ref<Record<string, string>>({});
  const openImage = vi.fn();
  const dispose = hydrateImages(root, {
    t: key => key, changed: vi.fn(), panel: true,
    remoteFile: { requestId: "request", parentIndex: 2, openImage, cachedUrls },
  });
  return { root, cachedUrls, openImage, dispose };
}
afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetAllMocks();
  applyTheme("light");
});

it("keeps the original download label when the export is ready but no image URL was prepared", () => {
  const { node, stop } = remoteFigure({
    label: result.name, size: result.size, thumb: result.thumbDataUrl, t: key => key,
    cached: () => undefined, state: () => "ready", changed: vi.fn(),
  });
  expect(node.querySelector("img")?.src).toBe(result.thumbDataUrl);
  expect(node.querySelector(".markdown-remote-figure-corner")?.textContent).toBe("common.remoteImageOriginal");
  expect(node.querySelector(".is-cached")).toBeNull();
  stop();
});

it("defers remote reads to the viewport, deduplicates theme fallback and visits the image", async () => {
  applyTheme("dark");
  let notify!: (entries: Partial<IntersectionObserverEntry>[]) => void;
  const observe = vi.fn();
  vi.stubGlobal("IntersectionObserver", class {
    constructor(callback: typeof notify, options: IntersectionObserverInit) {
      notify = callback;
      expect(options.rootMargin).toBe("240px 0px");
    }
    observe = observe;
    disconnect = vi.fn();
    unobserve = vi.fn();
  });
  vi.mocked(popupRemoteDocumentImage).mockRejectedValueOnce("missing").mockResolvedValue(result);
  const { root, cachedUrls, openImage, dispose } = setup('<img data-md-image="figure.jpg" data-md-dark="dark%20figure.jpg">'.repeat(2));
  expect(observe).toHaveBeenCalledTimes(2);
  expect(popupRemoteDocumentImage).not.toHaveBeenCalled();
  notify(Array.from(root.querySelectorAll("img"), target => ({ target, isIntersecting: true })));
  await flushPromises();
  expect(popupRemoteDocumentImage).toHaveBeenCalledTimes(2);
  for (const raw of ["dark%20figure.jpg", "figure.jpg"]) {
    expect(popupRemoteDocumentImage).toHaveBeenCalledWith("request", 2, normalizeInlineHref(raw)!.refKey);
  }
  const button = root.querySelector<HTMLButtonElement>("button.markdown-remote-figure")!;
  expect(button.style.width).toBe("240px");
  const box = button.style.cssText;
  cachedUrls.value.asset = "askhuman-image://localhost/full";
  await flushPromises();
  expect(button.querySelector("img")?.src).toBe(cachedUrls.value.asset);
  expect(button.style.cssText).toBe(box);
  button.click();
  expect(openImage).toHaveBeenCalledExactlyOnceWith(7, { path: "asset", name: "figure.jpg", size: 1024, isImage: true });
  expect(localImageCreateScope).not.toHaveBeenCalled();
  dispose();
});

it("keeps concurrent card thumbnails separate from full document images", async () => {
  vi.mocked(popupRemoteCachedImage)
    .mockResolvedValueOnce({ token: "card", width: 512, height: 256 })
    .mockResolvedValueOnce({ token: "full", width: 1024, height: 512 });
  const card = cachedRemoteImageUrl("request", 7, true);
  const full = cachedRemoteImageUrl("request", 7);
  expect(cachedRemoteImageUrl("request", 7, true)).toBe(card);
  expect(await card).toBe("askhuman-image://localhost/card");
  expect(await full).toBe("askhuman-image://localhost/full");
});

it("uses a cached image token for an already exported document image", async () => {
  vi.mocked(popupRemoteDocumentImage).mockResolvedValue({ ...result, readyExportPath: "/tmp/export.jpg" });
  vi.mocked(popupRemoteCachedImage).mockResolvedValue({ token: "full", width: 800, height: 400 });
  const { root, dispose } = setup('<img data-md-image="figure.jpg">'.repeat(2));
  await flushPromises();
  expect(popupRemoteCachedImage).toHaveBeenCalledExactlyOnceWith("request", 7);
  expect(root.querySelector("img")?.src).toBe("askhuman-image://localhost/full");
  dispose();
});

it.each(["tooLarge", "missing"])("leaves %s images inert without opening a local scope", async error => {
  vi.mocked(popupRemoteDocumentImage).mockRejectedValue(error);
  const { root, dispose } = setup('<img data-md-image="/tmp/figure.jpg">');
  await flushPromises();
  expect(root.querySelector(".markdown-image-error")?.textContent).toBe(error === "tooLarge" ? "common.imageTooLarge" : "common.imageUnavailable");
  expect(localImageCreateScope).not.toHaveBeenCalled();
  dispose();
});
