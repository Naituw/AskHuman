import { convertFileSrc } from "@tauri-apps/api/core";
import { localImageCreateScope, localImagePrepare, localImageReleaseScope } from "./ipc";
import { localFileTarget, resolveMarkdownLink } from "./markdownLinks";
import { effectiveColorScheme } from "./theme";
import type { Translate } from "./inlineWideBlocks";

export interface DocumentImages {
  directory: string;
  project: string;
  requestId: string;
}

// Both renderers leave local destinations inert. Only the owner of a local document
// may resolve them, and its registry checks the project boundary before serving bytes.
export function hydrateImages(element: HTMLElement, options: {
  t: Translate; panel: boolean; changed: () => void; file?: DocumentImages;
}): () => void {
  const { t, panel, file } = options;
  const reads = new Map<string, ReturnType<typeof localImagePrepare>>();
  let scope: Promise<string> | null = null;
  let released = false;
  let imageObserver: IntersectionObserver | null = null;
  const current = () => !released;
  const release = (id: string) => { void localImageReleaseScope(id).catch(() => {}); };
  const dispose = () => {
    released = true;
    imageObserver?.disconnect();
    if (scope) void scope.then(release, () => {});
    for (const image of Array.from(element.querySelectorAll<HTMLImageElement>("img[data-local-image]"))) image.removeAttribute("src");
  };
  const read = (path: string) => {
    let result = reads.get(path);
    if (!result) {
      scope ??= localImageCreateScope();
      result = scope.then(id => {
        if (!current()) throw new Error("stale");
        return file ? localImagePrepare(id, path, file.requestId, file.project) : localImagePrepare(id, path);
      });
      reads.set(path, result);
    }
    return result;
  };
  const start = (image: HTMLImageElement, fallbackPath?: string) => {
    if (!current() || !element.contains(image)) return;
    const path = image.dataset.localImage ?? "";
    const valid = () => current() && element.contains(image);
    const changed = () => { if (valid()) options.changed(); };
    const failed = (reason: unknown) => {
      if (!valid()) return;
      if (fallbackPath && fallbackPath !== path) {
        image.dataset.localImage = fallbackPath;
        image.title = fallbackPath;
        start(image);
        return;
      }
      const fallback = document.createElement(path && !file ? "button" : "span");
      fallback.className = "markdown-image-error";
      const label = t(reason === "limit" ? "common.imageTooLarge" : "common.imageUnavailable");
      fallback.textContent = image.alt ? `${label} · ${image.alt}` : label;
      if (path && !file) {
        fallback.setAttribute("type", "button");
        fallback.setAttribute("data-local-image", path);
        fallback.append(` · ${t("common.imageOpenOriginal")}`);
      }
      image.replaceWith(fallback);
      options.changed();
    };
    if (!path) { failed("readFailed"); return; }
    void read(path).then(result => {
      if (!valid()) return;
      image.addEventListener("load", changed, { once: true });
      image.addEventListener("error", () => failed("imageFailed"), { once: true });
      image.width = result.width;
      image.height = result.height;
      image.src = convertFileSrc(result.token, "askhuman-image");
    }, failed);
  };
  const resolve = (path: string) => file
    ? localFileTarget(resolveMarkdownLink(path, file.directory)) ?? "" : path;
  const images = element.querySelectorAll<HTMLImageElement>(file ? "img[data-md-image]" : "img[data-local-image]");
  const load = (image: HTMLImageElement) => {
    const fallback = resolve((file ? image.dataset.mdImage : image.dataset.localImage) ?? "");
    const candidate = effectiveColorScheme.value === "dark" ? image.dataset.mdDark : image.dataset.mdLight;
    const path = (candidate && resolve(candidate)) || fallback;
    image.dataset.localImage = path;
    if (path) {
      image.classList.add("markdown-local-image");
      image.setAttribute("role", "button");
      image.tabIndex = 0;
      image.title = panel ? path : t("common.imageOpenOriginal");
      image.setAttribute("aria-label", image.alt ? `${image.alt} · ${image.title}` : image.title);
    }
    start(image, fallback);
  };
  if (!images.length) return dispose;
  if (typeof IntersectionObserver !== "undefined") {
    imageObserver = new IntersectionObserver(entries => {
      for (const entry of entries) {
        if (!entry.isIntersecting || !current()) continue;
        imageObserver?.unobserve(entry.target);
        load(entry.target as HTMLImageElement);
      }
    }, { root: null, rootMargin: "240px 0px" });
  }
  for (const image of images) {
    image.setAttribute("loading", "lazy");
    image.setAttribute("decoding", "async");
    if (imageObserver) imageObserver.observe(image);
    else load(image);
  }
  return dispose;
}
