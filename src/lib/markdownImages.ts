import { convertFileSrc } from "@tauri-apps/api/core";
import { ref, watchEffect, type Ref } from "vue";
import { normalizeInlineHref } from "./inlineRef";
import { fitDisplayBox, formatCompactBytes, parseJpegDimensionsFromThumb, remoteThumbDataUrl } from "./inlineImageLayout";
import type { FileAttachment } from "./types";
import {
  localImageCreateScope, localImagePrepare, localImageReleaseScope,
  popupRemoteDocumentImage, popupRemoteCachedImage, type RemoteDocumentImageResult,
} from "./ipc";
import { localFileTarget, resolveMarkdownLink } from "./markdownLinks";
import { effectiveColorScheme } from "./theme";
import type { Translate } from "./inlineWideBlocks";

export interface DocumentImages {
  directory: string;
  project: string;
  requestId: string;
}

export interface RemoteDocumentImages {
  requestId: string;
  parentIndex: number;
  openImage: (index: number, file: FileAttachment) => void;
  cachedUrls?: Readonly<Ref<Readonly<Record<string, string>>>>;
}

// The document and the popup can observe the same export before either receives its token.
const pendingImages = new Map<string, Promise<string>>();
export function cachedRemoteImageUrl(requestId: string, index: number, thumbnail = false) {
  const key = requestId + ":" + index + ":" + thumbnail;
  let pending = pendingImages.get(key);
  if (!pending) {
    pending = (thumbnail ? popupRemoteCachedImage(requestId, index, true) : popupRemoteCachedImage(requestId, index))
      .then(result => result ? convertFileSrc(result.token, "askhuman-image") : "")
      .finally(() => pendingImages.delete(key));
    pendingImages.set(key, pending);
  }
  return pending;
}

const icons = {
  loading: "M10 3a7 7 0 1 1-4.95 2.05",
  ready: "m4 10 4 4 8-9",
  remote: "M6 13H5a3 3 0 0 1 0-6 4.5 4.5 0 0 1 9 0 3 3 0 1 1 0 6M10 10v7m-3-3 3 3 3-3",
  image: "M2 3h16v14H2zM2 15l6-6 4 4 2-2 4 4M13 7h1",
};

export function remoteFigure(opts: {
  label: string; thumb?: string | null; size: number; t: Translate;
  historyLabel?: string; cached: () => string | undefined; state?: () => string | null;
  count?: () => number; changed: () => void;
}) {
  const { label, size, t, historyLabel } = opts;
  const node = document.createElement(historyLabel ? "span" : "button");
  if (node instanceof HTMLButtonElement) node.type = "button";
  node.draggable = false;
  node.setAttribute("aria-label", label);
  const corner = document.createElement("span");
  corner.className = "markdown-remote-figure-corner";
  corner.dataset.findSkip = "";
  const badge = document.createElement("span");
  badge.className = "markdown-remote-figure-badge";
  badge.dataset.findSkip = "";
  const thumb = remoteThumbDataUrl(opts.thumb);
  let image: HTMLImageElement | undefined;
  let latest = "";
  function lock(width: number, height: number) {
    const box = fitDisplayBox(width, height, 240, 200);
    Object.assign(node.style, { width: box.w + "px", maxWidth: "100%", aspectRatio: box.w + " / " + box.h, height: "auto" });
    node.dataset.displayBoxLocked = "1";
  }
  const stop = watchEffect(() => {
    const cached = opts.cached();
    latest = cached || thumb;
    const state = opts.state?.();
    const status = cached || (!thumb && state === "ready") ? "ready" : state === "loading" ? "loading" : "remote";
    const icon = !latest && status === "ready" ? "image" : status;
    corner.innerHTML = historyLabel ? "" : `<svg aria-hidden="true" class="is-${icon}" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="${icons[icon]}"/></svg>`;
    if (!latest) {
      node.classList.add("markdown-remote-image");
      const text = document.createElement("span");
      text.className = "markdown-remote-image-label";
      text.textContent = size > 0 ? label + " · " + formatCompactBytes(size) : label;
      node.replaceChildren(corner.firstChild!, text);
      return;
    }
    if (!image) {
      const upgrading = node.isConnected;
      node.classList.remove("markdown-remote-image");
      node.classList.add("markdown-remote-figure");
      node.classList.toggle("is-readonly", !!historyLabel);
      const img = document.createElement("img");
      image = img;
      img.alt = label;
      img.draggable = false;
      const natural = parseJpegDimensionsFromThumb(thumb);
      if (natural) lock(natural.w, natural.h);
      else img.addEventListener("load", () => {
        lock(img.naturalWidth, img.naturalHeight);
        if (img.getAttribute("src") !== latest) img.src = latest;
        opts.changed();
      }, { once: true });
      node.replaceChildren(img, corner);
      img.src = natural ? latest : thumb || latest;
      if (upgrading) opts.changed();
    } else if (node.dataset.displayBoxLocked && image.getAttribute("src") !== latest) {
      image.src = latest;
    }
    const count = opts.count?.() ?? 0;
    if (count) {
      badge.textContent = String(count);
      node.append(badge);
    } else badge.remove();
    corner.classList.toggle("is-cached", status === "ready");
    corner.append(historyLabel || (status === "ready" ? t("common.remoteImageLoaded")
      : status === "loading" ? t("common.remoteImageLoading")
      : size > 0 ? t("common.remoteImageOriginal", { size: formatCompactBytes(size) }) : t("common.remoteImageOriginalPlain")));
  });
  return { node, stop };
}

// Both renderers leave local destinations inert. Only the owner of a local document
// may resolve them, and its registry checks the project boundary before serving bytes.
export function hydrateImages(element: HTMLElement, options: {
  t: Translate; panel: boolean; changed: () => void; file?: DocumentImages; remoteFile?: RemoteDocumentImages;
}): () => void {
  const { t, panel, file, remoteFile } = options;
  const stops: Array<() => void> = [];
  const remoteReads = new Map<string, Promise<RemoteDocumentImageResult>>();
  const cachedReads = new Map<number, Promise<string>>();
  const reads = new Map<string, ReturnType<typeof localImagePrepare>>();
  let scope: Promise<string> | null = null;
  let released = false;
  let imageObserver: IntersectionObserver | null = null;
  const current = () => !released;
  const release = (id: string) => { void localImageReleaseScope(id).catch(() => {}); };
  const dispose = () => {
    released = true;
    stops.forEach(stop => stop());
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
  async function loadRemote(image: HTMLImageElement, remote: RemoteDocumentImages, candidate?: string) {
    const { requestId, parentIndex, cachedUrls } = remote;
    const fallback = image.dataset.mdImage!;
    function readRemote(raw: string) {
      const key = normalizeInlineHref(raw)?.refKey;
      if (!key) return Promise.reject("missing");
      let read = remoteReads.get(key);
      if (!read) {
        read = popupRemoteDocumentImage(requestId, parentIndex, key);
        remoteReads.set(key, read);
      }
      return read;
    }
    let result: RemoteDocumentImageResult;
    try {
      result = candidate && candidate !== fallback
        ? await readRemote(candidate).catch(() => readRemote(fallback))
        : await readRemote(fallback);
    } catch (error) {
      if (!current()) return;
      const notice = document.createElement("span");
      notice.className = "markdown-image-error";
      notice.textContent = t(String(error).includes("tooLarge") ? "common.imageTooLarge" : "common.imageUnavailable");
      image.replaceWith(notice);
      options.changed();
      return;
    }
    if (!current()) return;
    const { index, assetId, name, size, thumbDataUrl, readyExportPath } = result;
    const url = ref("");
    const cached = () => cachedUrls?.value[assetId] || url.value;
    const { node, stop } = remoteFigure({ label: image.alt || name, thumb: thumbDataUrl, size, t, cached, changed: options.changed });
    stops.push(stop);
    node.dataset.remoteInlineAsset = assetId;
    node.onclick = event => {
      event.preventDefault();
      event.stopPropagation();
      remote.openImage(index, { path: assetId, name, size, isImage: true });
    };
    image.replaceWith(node);
    options.changed();
    if (readyExportPath && !cached()) {
      let read = cachedReads.get(index);
      if (!read) {
        read = cachedRemoteImageUrl(requestId, index);
        cachedReads.set(index, read);
      }
      url.value = await read.catch(() => "");
    }
  }
  const resolve = (path: string) => file
    ? localFileTarget(resolveMarkdownLink(path, file.directory)) ?? "" : path;
  const images = element.querySelectorAll<HTMLImageElement>(file || remoteFile ? "img[data-md-image]" : "img[data-local-image]");
  const load = (image: HTMLImageElement) => {
    const candidate = effectiveColorScheme.value === "dark" ? image.dataset.mdDark : image.dataset.mdLight;
    if (remoteFile) { void loadRemote(image, remoteFile, candidate); return; }
    const fallback = resolve((file ? image.dataset.mdImage : image.dataset.localImage) ?? "");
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
