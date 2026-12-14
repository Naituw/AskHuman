<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  useId,
  watch,
} from "vue";
import { useI18n } from "vue-i18n";
import type { MermaidDocument } from "../lib/mermaid";
import {
  MERMAID_MAX_DIAGRAMS,
  MERMAID_MAX_TEXT_SIZE,
  mermaidFitScale,
} from "../lib/mermaidLimits";
import { clearAtomicFindText, setAtomicFindText } from "../lib/findInDom";
import { handleMarkdownLinkClick } from "../lib/markdownLinks";
import { handleCodeCopyClick, renderMarkdown } from "../lib/markdown";
import {
  copyBlockButton,
  enhanceWideBlocks,
  expandButton,
  observeStickyBlock,
  setBlockButtonIcon,
} from "../lib/inlineWideBlocks";
import { htmlSelectionAction } from "../lib/htmlSelection";
import { parseAnnotatorSandboxMessage } from "../lib/htmlAnnotations";
import { targetKey } from "../lib/attachmentAnnotations";
import { loadMermaidAdapter } from "../lib/mermaidLoader";
import {
  htmlSandboxRegister,
  htmlSandboxRelease,
  localImageCreateScope,
  localImagePrepare,
  localImageReleaseScope,
  openPath,
} from "../lib/ipc";
import { convertFileSrc } from "@tauri-apps/api/core";
import { effectiveColorScheme } from "../lib/theme";
import { todoRefStates, watchTodoRefs } from "../lib/todoRefStates";
import type { HtmlFindKey } from "../lib/htmlFind";
import { attachInlineHtmlFind, type InlineHtmlFind } from "../lib/inlineHtmlFind";
import {
  buildSandboxedHtmlDocument,
  createSandboxNonce,
  HTML_INLINE_DEFAULT_HEIGHT,
  HTML_LINK_COOLDOWN_MS,
  HTML_PREVIEW_MAX_AUTO_BLOCKS,
  HTML_PREVIEW_MAX_BYTES,
  parseSandboxMessage,
  registerSandboxUrl,
  utf8ByteLength,
} from "../lib/htmlSandbox";
import { useOptionalAttachmentPanel } from "../views/popup/attachmentPanelContext";
import type { LinkActivation } from "../views/popup/useLinkedFiles";

const props = withDefaults(
  defineProps<{
    source: string;
    baseDirectory?: string;
    enableMermaid?: boolean;
    lazyMermaid?: boolean;
    remote?: boolean;
  }>(),
  {
    enableMermaid: true,
    lazyMermaid: false,
    remote: false,
  },
);

const { t, locale } = useI18n();
// With a preview panel (Popup, History) a local file named by the text opens there; without one it opens with the system.
const panel = useOptionalAttachmentPanel();
const segment = useId();
const root = ref<HTMLElement | null>(null);
const mounted = ref(false);
let generation = 0;
let observer: IntersectionObserver | null = null;
let diagramCleanups: Array<() => void> = [];
let lastAnnouncedHeight = 0;
let imageCleanup: (() => void) | null = null;
let wideBlockCleanup: (() => void) | undefined;

const labels = computed(() => ({
  copyLabel: t("common.copyCode"),
  copiedLabel: t("common.copied"),
}));
const isRemote = computed(() => props.remote || !!panel?.remote?.value);
const html = computed(() => renderMarkdown(props.source, {
  ...labels.value,
  localImages: !isRemote.value,
  baseDirectory: isRemote.value ? undefined : props.baseDirectory,
  remoteInlineAssets: isRemote.value ? panel?.remoteInlineAssets?.value : undefined,
  // A todo is read from this Mac and opened in the panel: a text without a panel, or one another Mac asked, shows plain links.
  todoRefs: !isRemote.value && !!panel?.activateTodo,
}));

function rootHeight(): number {
  return root.value?.getBoundingClientRect().height ?? 0;
}

function announceUpdate(heightDelta = 0): void {
  lastAnnouncedHeight = rootHeight();
  root.value?.dispatchEvent(
    new CustomEvent("markdown-content-updated", {
      bubbles: true,
      detail: { heightDelta },
    }),
  );
}

// A preview carries the find runtime only where the page's find can reach it: the page marks the text it searches
// with `data-find-seg`, on the Markdown itself (the question area) or on the block it sits in (the History window).
function findable(): boolean {
  return root.value?.closest("[data-find-seg]") != null;
}

// A find shortcut typed inside a preview never reaches the window's key handler, so the page that owns the find
// hears of it here.
function announceFindKey(key: HtmlFindKey, selection: string): void {
  root.value?.dispatchEvent(new CustomEvent("find-frame-key", { bubbles: true, detail: { key, selection } }));
}

function hydrateImages(element: HTMLElement, token: number): void {
  if (isRemote.value) return;
  const reads = new Map<string, ReturnType<typeof localImagePrepare>>();
  let scope: Promise<string> | null = null;
  let released = false;
  let imageObserver: IntersectionObserver | null = null;
  const current = () => !released && mounted.value && token === generation;
  const release = (id: string) => { void localImageReleaseScope(id).catch(() => {}); };
  imageCleanup = () => {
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
        return localImagePrepare(id, path);
      });
      reads.set(path, result);
    }
    return result;
  };
  const start = (image: HTMLImageElement) => {
    if (!current() || !element.contains(image)) return;
    const path = image.getAttribute("data-local-image") ?? "";
    const valid = () => current() && root.value?.contains(image);
    const changed = () => { if (valid()) announceUpdate(rootHeight() - lastAnnouncedHeight); };
    const failed = (reason: unknown) => {
      if (!valid()) return;
      const fallback = document.createElement(path ? "button" : "span");
      fallback.className = "markdown-image-error";
      const label = t(reason === "limit" ? "common.imageTooLarge" : "common.imageUnavailable");
      fallback.textContent = image.alt ? `${label} · ${image.alt}` : label;
      if (path) {
        fallback.setAttribute("type", "button");
        fallback.setAttribute("data-local-image", path);
        fallback.append(` · ${t("common.imageOpenOriginal")}`);
      }
      image.replaceWith(fallback);
      announceUpdate(rootHeight() - lastAnnouncedHeight);
    };
    image.addEventListener("load", changed, { once: true });
    image.addEventListener("error", () => failed("imageFailed"), { once: true });
    if (!path) { failed("readFailed"); return; }
    void read(path).then(result => {
      if (!valid()) return;
      image.width = result.width;
      image.height = result.height;
      image.src = convertFileSrc(result.token, "askhuman-image");
    }, failed);
  };
  const images = Array.from(element.querySelectorAll<HTMLImageElement>("img[data-local-image]"));
  if (images.length === 0) return;
  if (typeof IntersectionObserver !== "undefined") {
    imageObserver = new IntersectionObserver(entries => {
      for (const entry of entries) {
        if (!entry.isIntersecting || !current()) continue;
        imageObserver?.unobserve(entry.target);
        start(entry.target as HTMLImageElement);
      }
    }, { root: null, rootMargin: "240px 0px" });
  }
  for (const image of images) {
    const path = image.getAttribute("data-local-image");
    image.setAttribute("loading", "lazy");
    image.setAttribute("decoding", "async");
    if (path) {
      image.classList.add("markdown-local-image");
      image.setAttribute("role", "button");
      image.tabIndex = 0;
      // A click reads the file in the panel, so the hover names it; without a panel a click opens the original.
      image.title = panel ? path : t("common.imageOpenOriginal");
      image.setAttribute("aria-label", image.alt ? `${image.alt} · ${image.title}` : image.title);
    }
    if (!path || !imageObserver) start(image);
    else imageObserver.observe(image);
  }
}

// The system opens the original: what an image whose load failed offers, and what every local file did before the panel.
function openLocalImage(event: MouseEvent | KeyboardEvent): boolean {
  const target = event.target instanceof Element ? event.target.closest<HTMLElement>("[data-local-image]") : null;
  const path = target?.getAttribute("data-local-image");
  if (!path) return false;
  event.preventDefault();
  event.stopPropagation();
  if (isRemote.value) return true;
  void openPath(path).catch(() => {});
  return true;
}

function eventElement(event: Event): Element | null {
  return event.target instanceof Element ? event.target : (event.target as Node | null)?.parentElement ?? null;
}
/** The file of a local image under the event (the failed-image button is not one: it opens the original). */
function localImageAt(event: Event): string | null {
  return eventElement(event)?.closest("img[data-local-image]")?.getAttribute("data-local-image") || null;
}
function localLinkAt(event: Event): string | null {
  return eventElement(event)?.closest("a[data-local-file]")?.getAttribute("data-local-file") || null;
}

// ----- References to todos (docs/message-elements.json, `todo-ref`) -----
function todoRefAnchors(): HTMLAnchorElement[] {
  return root.value ? Array.from(root.value.querySelectorAll<HTMLAnchorElement>("a[data-todo-ref]")) : [];
}

/** A click, or Enter, on a reference to a todo: the panel shows the todo. Nothing here opens the link itself. */
function activateTodoRef(event: MouseEvent): boolean {
  const anchor = eventElement(event)?.closest<HTMLAnchorElement>("a[data-todo-ref]");
  const id = anchor?.getAttribute("data-todo-ref");
  if (!anchor || !id || !panel?.activateTodo || isRemote.value) return false;
  event.preventDefault();
  event.stopPropagation();
  // Like the links to files: only the first click of a gesture counts.
  if (event.detail <= 1) panel.activateTodo(id, anchor);
  return true;
}

let releaseTodoRefs: (() => void) | null = null;

/** The chips ask for the live state of their todos; asked again after every replacement of the DOM. */
function watchTodoRefsInDom(): void {
  releaseTodoRefs?.();
  releaseTodoRefs = null;
  const ids = todoRefAnchors().map((anchor) => anchor.getAttribute("data-todo-ref") ?? "").filter(Boolean);
  if (ids.length) releaseTodoRefs = watchTodoRefs(ids);
  applyTodoRefs();
}

/** The state is drawn beside the label by CSS from `data-todo-state`; it is never part of the text. */
function applyTodoRefs(): void {
  const states = todoRefStates.value;
  const open = panel?.activeTodoId?.value ?? null;
  for (const anchor of todoRefAnchors()) {
    const id = anchor.getAttribute("data-todo-ref") ?? "";
    const state = states.get(id)?.state;
    if (state) {
      anchor.setAttribute("data-todo-state", state);
      anchor.title = t(`common.todoRef.${state}`);
    } else {
      anchor.removeAttribute("data-todo-state");
      anchor.removeAttribute("title");
    }
    anchor.classList.toggle("is-active", id === open);
    if (id === open) anchor.setAttribute("aria-current", "true");
    else anchor.removeAttribute("aria-current");
  }
}

/**
 * Click or Enter on a local image or on a link to a local file: the panel gets it (docs/specs/popup-file-links.md
 * §3.2). An image comes first, since it may sit inside a link.
 */
function activateLocal(event: Event, activation: LinkActivation, path: string | null): boolean {
  if (!panel || !path || isRemote.value) return false;
  event.preventDefault();
  event.stopPropagation();
  panel.activateLink(path, activation);
  return true;
}

function onRootKeydown(event: KeyboardEvent): void {
  if (event.ctrlKey || event.metaKey || event.altKey || (event.key !== "Enter" && event.key !== " ")) return;
  // The image is a button: Enter and Space act as a plain click. A focused link needs nothing, Enter clicks it.
  if (activateLocal(event, { detail: 0, metaKey: false, ctrlKey: false }, localImageAt(event))) return;
  openLocalImage(event);
}

function onRootContextmenu(event: MouseEvent): void {
  const path = panel && !isRemote.value ? localImageAt(event) ?? localLinkAt(event) : null;
  if (!panel || !path) return;
  event.preventDefault();
  panel.showLinkMenu(path);
}

/** Every link or image whose file is on show in the panel is selected; applied again after each DOM replacement. */
function applyActiveLinks(): void {
  const element = root.value;
  if (!panel || !element) return;
  const active = panel.activeLinkPaths.value;
  for (const node of Array.from(element.querySelectorAll<HTMLElement>("a[data-local-file], img[data-local-image]"))) {
    const path = node.getAttribute("data-local-file") ?? node.getAttribute("data-local-image") ?? "";
    const on = path !== "" && active.has(path);
    node.classList.toggle("is-active", on);
    if (on) node.setAttribute("aria-current", "true");
    else node.removeAttribute("aria-current");
  }
}

function applyActiveBlock(): void {
  if (!panel?.activeBlockId || !root.value) return;
  const ann = panel.attachmentAnnotations;
  const htmlTool = ann?.activeHtmlTool.value ?? "browse";
  for (const block of root.value.querySelectorAll<HTMLElement>("[data-block-id]")) {
    const active = block.dataset.blockId === panel.activeBlockId.value;
    const isHtmlBlock = block.hasAttribute("data-html-preview");
    const annotating = active && isHtmlBlock && htmlTool !== "browse";
    block.classList.toggle("is-active", active);
    block.classList.toggle("is-annotating", annotating);
    const expandEl = block.querySelector(".blk-expand");
    if (expandEl) {
      expandEl.setAttribute("aria-expanded", String(active));
      if (active && !annotating) expandEl.setAttribute("aria-pressed", "true");
      else expandEl.removeAttribute("aria-pressed");
    }
    const annEl = block.querySelector(".html-annotate-btn");
    if (annEl) {
      annEl.setAttribute("aria-pressed", String(annotating));
    }
  }
}

function statusText(code: "rendering" | "failed" | "tooLarge" | "tooMany"): string {
  return t(`common.mermaid.${code}`);
}

function diagramFontSize(wrapper: HTMLElement): number {
  const value = Number.parseFloat(window.getComputedStyle(wrapper).fontSize);
  return Number.isFinite(value) && value > 0 ? value : 14;
}

function clearDiagramEffects(): void {
  for (const cleanup of diagramCleanups.splice(0)) cleanup();
}

function makeResponsiveDiagram(
  canvas: HTMLElement,
  shell: HTMLElement,
  iframe: HTMLIFrameElement,
  document: MermaidDocument,
  fontSize: number,
): () => void {
  let animationFrame = 0;
  const update = (): void => {
    const availableWidth = canvas.clientWidth;
    if (availableWidth <= 0) return;
    const scale = mermaidFitScale(document.width, availableWidth, fontSize);
    shell.style.width = `${Math.ceil(document.width * scale)}px`;
    shell.style.height = `${Math.ceil(document.height * scale)}px`;
    iframe.style.transform = scale === 1 ? "" : `scale(${scale})`;
  };
  const scheduleUpdate = (): void => {
    cancelAnimationFrame(animationFrame);
    animationFrame = requestAnimationFrame(update);
  };

  shell.style.width = `${Math.ceil(document.width)}px`;
  shell.style.height = `${Math.ceil(document.height)}px`;
  let resizeObserver: ResizeObserver | null = null;
  if (typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(scheduleUpdate);
    resizeObserver.observe(canvas);
  }
  window.addEventListener("resize", scheduleUpdate);
  scheduleUpdate();

  return () => {
    cancelAnimationFrame(animationFrame);
    resizeObserver?.disconnect();
    window.removeEventListener("resize", scheduleUpdate);
  };
}

function makeStatus(
  wrapper: HTMLElement,
  code: "rendering" | "failed" | "tooLarge" | "tooMany",
): HTMLElement {
  const status = document.createElement("div");
  status.className = `mermaid-status mermaid-status-${code}`;
  status.setAttribute("data-find-skip", "");
  status.setAttribute("role", code === "rendering" ? "status" : "alert");
  status.textContent = statusText(code);
  wrapper.appendChild(status);
  return status;
}

function makeToggle(wrapper: HTMLElement): HTMLButtonElement {
  const button = document.createElement("button");
  button.className = "blk-btn mermaid-source-toggle";
  button.type = "button";
  button.setAttribute("data-find-skip", "");
  wrapper.appendChild(button);
  return button;
}

function diagramLabel(document: MermaidDocument): string {
  return (
    document.accTitle ||
    document.accDescription ||
    t("common.mermaid.diagram")
  );
}

function installDiagram(
  wrapper: HTMLElement,
  pre: HTMLElement,
  document: MermaidDocument,
  token: number,
  fontSize: number,
): void {
  if (token !== generation || !root.value?.contains(wrapper)) return;
  const beforeHeight = rootHeight();

  wrapper.querySelector(".mermaid-status")?.remove();
  const canvas = window.document.createElement("div");
  canvas.className = "mermaid-canvas";
  const shell = window.document.createElement("div");
  shell.className = "mermaid-frame-shell";
  const iframe = window.document.createElement("iframe");
  iframe.className = "mermaid-frame";
  iframe.setAttribute("sandbox", "");
  iframe.setAttribute("referrerpolicy", "no-referrer");
  iframe.setAttribute("scrolling", "no");
  iframe.setAttribute("title", diagramLabel(document));
  iframe.style.width = `${Math.ceil(document.width)}px`;
  iframe.style.height = `${Math.ceil(document.height)}px`;
  iframe.src = document.documentUrl;
  shell.appendChild(iframe);
  canvas.appendChild(shell);
  wrapper.insertBefore(canvas, pre);
  diagramCleanups.push(
    makeResponsiveDiagram(canvas, shell, iframe, document, fontSize),
  );

  const bar = window.document.createElement("div");
  bar.className = "blk-bar";
  bar.setAttribute("data-find-skip", "");
  const caption = window.document.createElement("span");
  caption.className = "blk-caption";
  caption.textContent = t("common.wideBlock.mermaidTitle");
  const actions = window.document.createElement("span");
  actions.className = "blk-actions";
  const toggle = makeToggle(actions);
  const activate = panel?.activateBlock;
  if (activate) {
    actions.append(expandButton(wrapper, t("common.wideBlock.expand"), opener => activate({
      id: wrapper.dataset.blockId!, kind: "mermaid", title: t("common.wideBlock.mermaidTitle"),
      language: "mermaid", text: pre.querySelector("code")!.textContent!,
    }, opener)));
  }
  actions.append(
    copyBlockButton(t, t("common.copyCode"), () => pre.querySelector("code")?.textContent ?? "", diagramCleanups),
  );
  bar.append(caption, actions);
  wrapper.prepend(bar);
  diagramCleanups.push(observeStickyBlock(wrapper));
  diagramCleanups.push(() => {
    bar.remove();
    wrapper.classList.remove("has-bar");
  });
  let showingSource = false;
  const syncMode = (notify = true): void => {
    const modeBeforeHeight = rootHeight();
    pre.hidden = !showingSource;
    canvas.hidden = showingSource;
    const toggleText = showingSource
      ? t("common.mermaid.showDiagram")
      : t("common.mermaid.showSource");
    // Keep the source icon constant so aria-pressed="true" unambiguously highlights Source mode.
    setBlockButtonIcon(toggle, "source", toggleText);
    toggle.setAttribute("aria-pressed", String(showingSource));
    if (showingSource) {
      wrapper.removeAttribute("data-find-atomic");
      clearAtomicFindText(wrapper);
      pre.removeAttribute("data-find-skip");
    } else {
      wrapper.setAttribute("data-find-atomic", "");
      setAtomicFindText(wrapper, document.findText);
      pre.setAttribute("data-find-skip", "");
    }
    if (notify) announceUpdate(rootHeight() - modeBeforeHeight);
  };
  toggle.addEventListener("click", (event) => {
    event.preventDefault();
    event.stopPropagation();
    showingSource = !showingSource;
    syncMode();
  });

  wrapper.classList.remove("mermaid-loading", "mermaid-error");
  wrapper.classList.add("mermaid-rendered", "has-bar");
  wrapper.removeAttribute("data-mermaid-pending");
  wrapper.setAttribute("role", "group");
  wrapper.setAttribute("aria-label", diagramLabel(document));
  syncMode(false);
  announceUpdate(rootHeight() - beforeHeight);
}

function markFailure(
  wrapper: HTMLElement,
  code: "failed" | "tooLarge" | "tooMany",
  token: number,
): void {
  if (token !== generation || !root.value?.contains(wrapper)) return;
  const beforeHeight = rootHeight();
  wrapper.querySelector(".mermaid-status")?.remove();
  wrapper.classList.remove("mermaid-loading");
  wrapper.classList.add("mermaid-error");
  wrapper.removeAttribute("data-mermaid-pending");
  makeStatus(wrapper, code);
  announceUpdate(rootHeight() - beforeHeight);
}

async function renderBlock(wrapper: HTMLElement, token: number): Promise<void> {
  const pre = Array.from(wrapper.children).find(
    (child): child is HTMLElement =>
      child instanceof HTMLElement && child.localName === "pre",
  );
  const code = pre?.querySelector("code");
  if (!pre || !code) {
    markFailure(wrapper, "failed", token);
    return;
  }
  const source = code.textContent ?? "";
  if (source.length > MERMAID_MAX_TEXT_SIZE) {
    markFailure(wrapper, "tooLarge", token);
    return;
  }

  wrapper.classList.add("mermaid-loading");
  makeStatus(wrapper, "rendering");
  try {
    const renderer = await loadMermaidAdapter();
    const fontSize = diagramFontSize(wrapper);
    const document = await renderer.renderMermaid(
      source,
      effectiveColorScheme.value,
      fontSize,
    );
    installDiagram(wrapper, pre, document, token, fontSize);
  } catch (error) {
    const code =
      typeof error === "object" &&
      error !== null &&
      "code" in error &&
      error.code === "tooLarge"
        ? "tooLarge"
        : "failed";
    markFailure(wrapper, code, token);
  }
}

function inlineTextAction(wrapper: HTMLElement, source: string) {
  const ann = panel?.attachmentAnnotations;
  if (!ann || ann.readonly || !panel?.activateBlock || !wrapper.dataset.blockId) return;
  const blockIndex = Number(wrapper.dataset.htmlBlockIndex ?? 0);
  const key = targetKey({ kind: "inlineHtml", blockIndex });
  const allowed = () => ann.canAddForKey(key);
  const action = htmlSelectionAction(t("popup.annotations.add"), allowed);
  diagramCleanups.push(watch(allowed, ok => { if (!ok) action.clear(); }), action.clear);
  return (frame: HTMLIFrameElement, nonce: string, data: unknown) => {
    const htmlSelection = action.receive(frame, nonce, parseAnnotatorSandboxMessage(data, nonce));
    if (!htmlSelection) return;
    ann.activeHtmlTool.value = "browse";
    panel.activateBlock({
      id: wrapper.dataset.blockId!, kind: "html", language: "html", text: source,
      title: t("common.htmlPreview.title"), blockIndex, htmlSelection,
    }, wrapper.querySelector<HTMLButtonElement>(".blk-expand") ?? undefined);
  };
}

function installHtmlPreview(
  wrapper: HTMLElement,
  pre: HTMLElement,
  source: string,
  initialShowSource: boolean,
  statusNotice?: "tooMany",
): void {
  const beforeHeight = rootHeight();
  const selection = inlineTextAction(wrapper, source);
  const canvas = window.document.createElement("div");
  canvas.className = "html-preview-canvas";
  let iframe: HTMLIFrameElement | null = null;
  let registeredToken: string | null = null;
  let cleanedUp = false;
  let nonce = "";
  let lastLinkOpenedAt = 0;
  let find: InlineHtmlFind | null = null;

  const onMessage = (event: MessageEvent): void => {
    if (!iframe || event.source !== iframe.contentWindow) return;
    if (find?.receive(event.data)) return;
    selection?.(iframe, nonce, event.data);
    const parsed = parseSandboxMessage(event.data, nonce);
    if (!parsed) return;
    if (parsed.type === "height") {
      const next = `${parsed.height}px`;
      if (iframe.style.height !== next) {
        const before = rootHeight();
        iframe.style.height = next;
        announceUpdate(rootHeight() - before);
      }
      return;
    }
    if (parsed.type === "openLink") {
      if (window.document.visibilityState === "hidden") return;
      const now = Date.now();
      if (now - lastLinkOpenedAt < HTML_LINK_COOLDOWN_MS) return;
      lastLinkOpenedAt = now;
      void openPath(parsed.href).catch(() => {});
    }
  };

  const ensureIframe = (): void => {
    if (iframe) return;
    nonce = createSandboxNonce();
    const searchable = findable();
    const doc = buildSandboxedHtmlDocument({
      source,
      theme: effectiveColorScheme.value,
      nonce,
      measureHeight: true,
      enableFind: searchable,
      enableAnnotator: selection ? "selection" : false,
    });
    const el = window.document.createElement("iframe");
    el.className = "html-preview-frame";
    el.setAttribute("sandbox", "allow-scripts");
    el.setAttribute("referrerpolicy", "no-referrer");
    el.setAttribute("title", t("common.htmlPreview.title"));
    el.style.height = `${HTML_INLINE_DEFAULT_HEIGHT}px`;
    iframe = el;
    canvas.appendChild(el);
    if (searchable) find = attachInlineHtmlFind({ iframe: el, canvas, nonce, onReady: () => announceUpdate(0), onKey: announceFindKey });
    window.addEventListener("message", onMessage);
    void registerSandboxUrl(doc, htmlSandboxRegister, convertFileSrc).then(({ url, token }) => {
      if (cleanedUp || iframe !== el) {
        if (token) void htmlSandboxRelease(token).catch(() => {});
        return;
      }
      registeredToken = token;
      el.src = url;
    });
  };

  wrapper.insertBefore(canvas, pre);

  let noticeEl: HTMLElement | null = null;
  if (statusNotice === "tooMany") {
    noticeEl = window.document.createElement("div");
    noticeEl.className = "html-preview-status";
    noticeEl.setAttribute("data-find-skip", "");
    noticeEl.setAttribute("role", "status");
    noticeEl.textContent = t("common.htmlPreview.tooMany");
    wrapper.appendChild(noticeEl);
  }

  const bar = window.document.createElement("div");
  bar.className = "blk-bar";
  bar.setAttribute("data-find-skip", "");
  const caption = window.document.createElement("span");
  caption.className = "blk-caption";
  caption.textContent = t("common.htmlPreview.title");
  const actions = window.document.createElement("span");
  actions.className = "blk-actions";
  const toggle = window.document.createElement("button");
  toggle.className = "blk-btn html-source-toggle";
  toggle.type = "button";
  toggle.setAttribute("data-find-skip", "");
  actions.append(toggle);
  const activate = panel?.activateBlock;
  const htmlBlockIndex = Number(wrapper.dataset.htmlBlockIndex ?? 0);
  const blockPayload = () => ({
    id: wrapper.dataset.blockId!,
    kind: "html" as const,
    title: t("common.htmlPreview.title"),
    language: "html",
    text: source,
    blockIndex: Number.isInteger(htmlBlockIndex) ? htmlBlockIndex : 0,
  });
  const ann = panel?.attachmentAnnotations;
  if (activate && ann && (!ann.readonly || ann.countForInlineHtml(htmlBlockIndex) > 0)) {
    const annBtn = window.document.createElement("button");
    annBtn.className = "blk-btn html-annotate-btn";
    annBtn.type = "button";
    annBtn.setAttribute("data-find-skip", "");
    const badgeEl = window.document.createElement("span");
    badgeEl.className = "blk-btn-badge";
    const updateAnnLabel = () => {
      const n = ann.countForInlineHtml(htmlBlockIndex);
      const label = n > 0 ? `${t("popup.htmlAnnotate.annotate")} (${n})` : t("popup.htmlAnnotate.annotate");
      setBlockButtonIcon(annBtn, "annotate", label);
      if (n > 0) {
        badgeEl.textContent = String(n);
        annBtn.appendChild(badgeEl);
      }
      annBtn.classList.toggle("has-count", n > 0);
      annBtn.hidden = ann.readonly && n === 0;
    };
    updateAnnLabel();
    const stopWatch = watch(() => ann.countForInlineHtml(htmlBlockIndex), updateAnnLabel);
    diagramCleanups.push(stopWatch);
    annBtn.addEventListener("click", (event) => {
      event.preventDefault();
      event.stopPropagation();
      const blockId = wrapper.dataset.blockId;
      const isCurrentlyActive = !!blockId && panel?.activeBlockId?.value === blockId;
      if (isCurrentlyActive) {
        if (!ann.readonly && ann.enabled.value && ann.activeHtmlTool.value === "browse") {
          ann.activeHtmlTool.value = "element";
          return;
        }
        activate(blockPayload(), annBtn);
        return;
      }
      activate(blockPayload(), annBtn);
      if (!ann.readonly && ann.enabled.value) {
        ann.activeHtmlTool.value = "element";
      }
    });
    actions.append(annBtn);
  }
  if (activate) {
    actions.append(expandButton(wrapper, t("common.wideBlock.expand"), opener => {
      const blockId = wrapper.dataset.blockId;
      const isCurrentlyActive = !!blockId && panel?.activeBlockId?.value === blockId;
      if (isCurrentlyActive && ann && ann.activeHtmlTool.value !== "browse") {
        ann.activeHtmlTool.value = "browse";
        return;
      }
      activate(blockPayload(), opener);
      if (ann) ann.activeHtmlTool.value = "browse";
    }));
  }
  actions.append(
    copyBlockButton(t, t("common.copyCode"), () => source, diagramCleanups),
  );
  bar.append(caption, actions);
  wrapper.prepend(bar);
  diagramCleanups.push(observeStickyBlock(wrapper));
  diagramCleanups.push(() => {
    cleanedUp = true;
    window.removeEventListener("message", onMessage);
    if (registeredToken) {
      const token = registeredToken;
      registeredToken = null;
      void htmlSandboxRelease(token).catch(() => {});
    }
    find?.dispose();
    find = null;
    iframe = null;
    canvas.remove();
    noticeEl?.remove();
    bar.remove();
    wrapper.classList.remove("has-bar", "html-preview-rendered");
  });

  let showingSource = initialShowSource;
  const syncMode = (notify = true): void => {
    const modeBefore = rootHeight();
    if (!showingSource) {
      ensureIframe();
      noticeEl?.remove();
      noticeEl = null;
    }
    pre.hidden = !showingSource;
    canvas.hidden = showingSource;
    const toggleText = showingSource
      ? t("common.htmlPreview.showPreview")
      : t("common.htmlPreview.showSource");
    // Keep the source icon constant so aria-pressed="true" unambiguously highlights Source mode.
    setBlockButtonIcon(toggle, "source", toggleText);
    toggle.setAttribute("aria-pressed", String(showingSource));
    if (showingSource) {
      pre.removeAttribute("data-find-skip");
    } else {
      pre.setAttribute("data-find-skip", "");
    }
    if (notify) announceUpdate(rootHeight() - modeBefore);
  };

  toggle.addEventListener("click", (event) => {
    event.preventDefault();
    event.stopPropagation();
    showingSource = !showingSource;
    syncMode();
  });

  wrapper.classList.add("html-preview-rendered", "has-bar");
  syncMode(false);
  announceUpdate(rootHeight() - beforeHeight);
}

function hydrateHtmlPreviews(element: HTMLElement): void {
  const blocks = Array.from(
    element.querySelectorAll<HTMLElement>('.html-preview-block[data-html-preview="auto"]'),
  );
  blocks.forEach((wrapper, index) => {
    const pre = Array.from(wrapper.children).find(
      (child): child is HTMLElement =>
        child instanceof HTMLElement && child.localName === "pre",
    );
    if (!pre) return;
    const source = pre.querySelector("code")?.textContent ?? pre.textContent ?? "";
    if (!source.trim()) return;
    if (utf8ByteLength(source) > HTML_PREVIEW_MAX_BYTES) {
      const status = window.document.createElement("div");
      status.className = "html-preview-status html-preview-status-error";
      status.setAttribute("data-find-skip", "");
      status.setAttribute("role", "alert");
      status.textContent = t("common.htmlPreview.tooLarge");
      wrapper.appendChild(status);
      diagramCleanups.push(() => status.remove());
      return;
    }
    const overLimit = index >= HTML_PREVIEW_MAX_AUTO_BLOCKS;
    installHtmlPreview(wrapper, pre, source, overLimit, overLimit ? "tooMany" : undefined);
  });
}

function toggleStandaloneManualHtmlPreview(
  wrapper: HTMLElement,
  button?: HTMLButtonElement,
): void {
  const existing = wrapper.querySelector<HTMLElement>(".html-preview-canvas");
  const pre = Array.from(wrapper.children).find(
    (child): child is HTMLElement =>
      child instanceof HTMLElement && child.localName === "pre",
  );
  if (!pre) return;
  const syncButton = (previewing: boolean): void => {
    wrapper.classList.toggle("is-html-previewing", previewing);
    if (previewing) {
      pre.setAttribute("data-find-skip", "");
    } else {
      pre.removeAttribute("data-find-skip");
    }
    if (button) {
      // Keep the preview icon constant so aria-pressed="true" unambiguously highlights Preview mode.
      setBlockButtonIcon(
        button,
        "preview",
        t(previewing ? "common.htmlPreview.showSource" : "common.htmlPreview.preview"),
      );
      button.setAttribute("aria-pressed", String(previewing));
    }
  };
  if (existing) {
    const before = rootHeight();
    const previewing = existing.hidden;
    existing.hidden = !previewing;
    pre.hidden = previewing;
    syncButton(previewing);
    announceUpdate(rootHeight() - before);
    return;
  }
  const source = pre.querySelector("code")?.textContent ?? pre.textContent ?? "";
  if (!source.trim()) return;
  if (utf8ByteLength(source) > HTML_PREVIEW_MAX_BYTES) {
    if (!wrapper.querySelector(".html-preview-status")) {
      const status = window.document.createElement("div");
      status.className = "html-preview-status html-preview-status-error";
      status.setAttribute("data-find-skip", "");
      status.setAttribute("role", "alert");
      status.textContent = t("common.htmlPreview.tooLarge");
      wrapper.appendChild(status);
      diagramCleanups.push(() => status.remove());
      announceUpdate(0);
    }
    return;
  }
  const before = rootHeight();
  const nonce = createSandboxNonce();
  const selection = inlineTextAction(wrapper, source);
  const searchable = findable();
  const doc = buildSandboxedHtmlDocument({
    source,
    theme: effectiveColorScheme.value,
    nonce,
    measureHeight: true,
    enableFind: searchable,
    enableAnnotator: selection ? "selection" : false,
  });
  const canvas = window.document.createElement("div");
  canvas.className = "html-preview-canvas";
  const iframe = window.document.createElement("iframe");
  iframe.className = "html-preview-frame";
  iframe.setAttribute("sandbox", "allow-scripts");
  iframe.setAttribute("referrerpolicy", "no-referrer");
  iframe.setAttribute("title", t("common.htmlPreview.title"));
  iframe.style.height = `${HTML_INLINE_DEFAULT_HEIGHT}px`;
  canvas.appendChild(iframe);
  wrapper.insertBefore(canvas, pre);
  pre.hidden = true;
  syncButton(true);
  const find = searchable
    ? attachInlineHtmlFind({ iframe, canvas, nonce, onReady: () => announceUpdate(0), onKey: announceFindKey })
    : null;
  let lastLinkOpenedAt = 0;
  let registeredToken: string | null = null;
  let disposed = false;
  void registerSandboxUrl(doc, htmlSandboxRegister, convertFileSrc).then(({ url, token }) => {
    if (disposed) {
      if (token) void htmlSandboxRelease(token).catch(() => {});
      return;
    }
    registeredToken = token;
    iframe.src = url;
  });
  const onMessage = (event: MessageEvent): void => {
    if (event.source !== iframe.contentWindow) return;
    if (find?.receive(event.data)) return;
    selection?.(iframe, nonce, event.data);
    const parsed = parseSandboxMessage(event.data, nonce);
    if (!parsed) return;
    if (parsed.type === "height") {
      const msgBefore = rootHeight();
      iframe.style.height = `${parsed.height}px`;
      announceUpdate(rootHeight() - msgBefore);
    } else if (parsed.type === "openLink" && window.document.visibilityState !== "hidden") {
      const now = Date.now();
      if (now - lastLinkOpenedAt < HTML_LINK_COOLDOWN_MS) return;
      lastLinkOpenedAt = now;
      void openPath(parsed.href).catch(() => {});
    }
  };
  window.addEventListener("message", onMessage);
  diagramCleanups.push(() => {
    disposed = true;
    window.removeEventListener("message", onMessage);
    if (registeredToken) {
      const token = registeredToken;
      registeredToken = null;
      void htmlSandboxRelease(token).catch(() => {});
    }
    find?.dispose();
    canvas.remove();
    pre.hidden = false;
    pre.removeAttribute("data-find-skip");
    wrapper.classList.remove("is-html-previewing");
  });
  announceUpdate(rootHeight() - before);
}

function scheduleBlock(wrapper: HTMLElement, token: number): void {
  if (!props.lazyMermaid || typeof IntersectionObserver === "undefined") {
    void renderBlock(wrapper, token);
    return;
  }
  if (!observer) {
    observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          const target = entry.target as HTMLElement;
          observer?.unobserve(target);
          void renderBlock(target, generation);
        }
      },
      { root: null, rootMargin: "320px 0px" },
    );
  }
  observer.observe(wrapper);
}

let lastHydratedHtml: string | null = null;
let domMutatedSinceHtml = false;

async function hydrateMermaid(forceReset = false): Promise<void> {
  const token = ++generation;
  wideBlockCleanup?.();
  imageCleanup?.();
  imageCleanup = null;
  observer?.disconnect();
  observer = null;
  clearDiagramEffects();
  await nextTick();
  const element = root.value;
  if (!mounted.value || !element || token !== generation) return;

  // Vue's v-html already populated `element` on mount and whenever `html` changed.
  // Only re-assign innerHTML when re-hydrating the same HTML after DOM mutations (e.g. theme/mermaid toggle).
  const beforeHeight = rootHeight();
  const currentHtml = html.value;
  if (forceReset || (lastHydratedHtml === currentHtml && domMutatedSinceHtml)) {
    element.innerHTML = currentHtml;
  }
  lastHydratedHtml = currentHtml;
  Array.from(element.querySelectorAll<HTMLElement>("[data-html-preview]")).forEach((node, idx) => {
    node.dataset.htmlBlockIndex = String(idx);
  });
  wideBlockCleanup = enhanceWideBlocks(element, {
    t,
    segment,
    activateBlock: panel?.activateBlock,
    announceUpdate,
    onPreviewHtml: toggleStandaloneManualHtmlPreview,
  });
  hydrateHtmlPreviews(element);
  applyActiveBlock();
  hydrateImages(element, token);
  applyActiveLinks();
  watchTodoRefsInDom();
  if (!props.enableMermaid) {
    domMutatedSinceHtml = true;
    announceUpdate(rootHeight() - beforeHeight);
    return;
  }

  const blocks = Array.from(
    element.querySelectorAll<HTMLElement>(".mermaid-block[data-mermaid-pending]"),
  );
  blocks.forEach((wrapper, index) => {
    if (index >= MERMAID_MAX_DIAGRAMS) {
      markFailure(wrapper, "tooMany", token);
    } else {
      scheduleBlock(wrapper, token);
    }
  });
  domMutatedSinceHtml = true;
  announceUpdate(rootHeight() - beforeHeight);
}

function onRootClick(event: MouseEvent): void {
  if (activateTodoRef(event)) return;
  if (activateLocal(event, event, localImageAt(event) ?? localLinkAt(event))) return;
  if (openLocalImage(event)) return;
  if (handleCodeCopyClick(event)) return;
  handleMarkdownLinkClick(event, isRemote.value ? "" : props.baseDirectory, !isRemote.value);
}

onMounted(() => {
  mounted.value = true;
  void hydrateMermaid();
});

watch(
  [html, effectiveColorScheme, locale, () => props.enableMermaid, () => props.lazyMermaid],
  (next, prev) => {
    if (!mounted.value) return;
    const htmlChanged = next[0] !== prev[0];
    const themeChangedOnly =
      !htmlChanged &&
      next[1] !== prev[1] &&
      next[2] === prev[2] &&
      next[3] === prev[3] &&
      next[4] === prev[4];
    // Plain Markdown without Mermaid diagrams or HTML previews does not need a full DOM reset on theme change.
    const hasThemedEmbeds =
      (props.enableMermaid && html.value.includes("mermaid-block")) ||
      html.value.includes("html-preview-block") ||
      Boolean(root.value?.querySelector(".html-code-block.is-html-previewing"));
    if (themeChangedOnly && !hasThemedEmbeds) {
      return;
    }
    void hydrateMermaid(!htmlChanged);
  },
  { flush: "post" },
);
watch(() => panel?.activeLinkPaths.value, () => { if (mounted.value) applyActiveLinks(); }, { flush: "post" });
watch([todoRefStates, () => panel?.activeTodoId?.value, locale], () => { if (mounted.value) applyTodoRefs(); }, { flush: "post" });
watch(
  [() => panel?.activeBlockId?.value, () => panel?.attachmentAnnotations?.activeHtmlTool.value],
  applyActiveBlock,
  { flush: "post" },
);

onBeforeUnmount(() => {
  mounted.value = false;
  releaseTodoRefs?.();
  releaseTodoRefs = null;
  wideBlockCleanup?.();
  imageCleanup?.();
  imageCleanup = null;
  generation += 1;
  observer?.disconnect();
  observer = null;
  clearDiagramEffects();
  if (root.value) {
    for (const element of Array.from(root.value.querySelectorAll("[data-find-atomic]"))) {
      clearAtomicFindText(element);
    }
  }
});
</script>

<template>
  <div ref="root" class="markdown-body" :data-block-owner="panel?.ownerId?.value" v-html="html" @click="onRootClick" @contextmenu="onRootContextmenu" @keydown="onRootKeydown"></div>
</template>
