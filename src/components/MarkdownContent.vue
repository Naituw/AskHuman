<script setup lang="ts">
import "../styles/markdown-link-icons.css";
import "../styles/agentRefs.css";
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
import { handleMarkdownLinkClick } from "../lib/markdownLinks";
import { attachCodeHighlightUpgrade, handleCodeCopyClick, renderMarkdown } from "../lib/markdown";
import {
  copyBlockButton,
  enhanceWideBlocks,
  expandButton,
  setBlockButtonIcon,
} from "../lib/inlineWideBlocks";
import { htmlSelectionAction } from "../lib/htmlSelection";
import { parseAnnotatorSandboxMessage } from "../lib/htmlAnnotations";
import { targetKey } from "../lib/attachmentAnnotations";
import { hydrateImages, remoteFigure } from "../lib/markdownImages";
import { enhanceInlineMermaid } from "../lib/inlineMermaid";
import {
  htmlSandboxRegister,
  htmlSandboxRelease,
  openConsoleTarget,
  openPath,
} from "../lib/ipc";
import { convertFileSrc } from "@tauri-apps/api/core";
import { effectiveColorScheme } from "../lib/theme";
import { ensureAgentRefLogoVars } from "../lib/agentRefLogos";
import { agentHref, agentKindLabel, bareSessionIdOf, parseAgentRefKey } from "../lib/agentRefs";
import {
  agentRefStates,
  getAgentRefState,
  resolveEffectiveAgentRef,
  watchAgentRefs,
} from "../lib/agentRefStates";
import { todoRefStates, watchTodoRefs } from "../lib/todoRefStates";
import { todoHref } from "../lib/todoRefs";
import type { AgentKind, TodoRefState } from "../lib/types";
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
  recallInlineHeight,
  registerSandboxUrl,
  rememberInlineHeight,
  SEAMLESS_HEIGHT_LIMITS,
  sourceHeightKey,
  utf8ByteLength,
} from "../lib/htmlSandbox";
import { readHostSandboxTokens } from "../lib/htmlSandboxTokens";
import { htmlPreviewOf } from "../lib/wideBlocks";
import { useOptionalAttachmentPanel } from "../views/popup/attachmentPanelContext";
import type { LinkActivation } from "../views/popup/useLinkedFiles";

const props = withDefaults(
  defineProps<{
    source: string;
    baseDirectory?: string;
    enableMermaid?: boolean;
    lazyMermaid?: boolean;
    remote?: boolean;
    hostId?: string | null;
  }>(),
  {
    enableMermaid: true,
    lazyMermaid: false,
    remote: false,
    hostId: null,
  },
);

ensureAgentRefLogoVars();

const { t, locale } = useI18n();
// With a preview panel (Popup, History) a local file named by the text opens there; without one it opens with the system.
const panel = useOptionalAttachmentPanel();
const segment = useId();
const root = ref<HTMLElement | null>(null);
const mounted = ref(false);
let generation = 0;
let embedCleanups: Array<() => void> = [];
let lastAnnouncedHeight = 0;
let imageCleanup: (() => void) | null = null;
let wideBlockCleanup: (() => void) | undefined;

const labels = computed(() => ({
  copyLabel: t("common.copyCode"),
  copiedLabel: t("common.copied"),
}));
const isRemote = computed(() => props.remote || !!panel?.remote?.value || !!panel?.remoteReadOnly?.value);
const agentRefHostId = computed(() => props.hostId?.trim() || panel?.remoteHostId?.value?.trim() || "");
const canOpenTodo = computed(() => !!panel?.activateTodo);
const html = computed(() => renderMarkdown(props.source, {
  ...labels.value,
  localImages: !isRemote.value,
  baseDirectory: isRemote.value ? undefined : props.baseDirectory,
  remoteInlineAssets: isRemote.value ? panel?.remoteInlineAssets?.value ?? new Map() : undefined,
  // Views with a panel resolve todo refs against this Mac's todo store (including synced remote todos); views without one draw non-clickable chips.
  todoRefs: canOpenTodo.value ? true : "readonly",
  agentRefs: true,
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
  return eventElement(event)
    ?.closest("img[data-local-image], button.markdown-remote-image[data-local-image], button.markdown-remote-figure[data-local-image]")
    ?.getAttribute("data-local-image") || null;
}
function localLinkAt(event: Event): string | null {
  return eventElement(event)?.closest("a[data-local-file]")?.getAttribute("data-local-file") || null;
}

function hydrateRemoteInlineElements(element: HTMLElement): void {
  const remoteMap = panel?.remoteInlineAssets?.value;
  const byAssetId = new Map<string, { name: string; thumb?: string | null; size: number }>();
  if (remoteMap) {
    for (const item of remoteMap.values()) {
      if (item.asset) byAssetId.set(item.asset.assetId, item.asset);
    }
  }

  // Unavailable remote links keep their file icon and explain why they cannot be opened.
  for (const link of Array.from(element.querySelectorAll<HTMLElement>("a.md-inline-unavailable[data-remote-inline-status]"))) {
    const status = link.getAttribute("data-remote-inline-status") ?? "";
    const reason = status === "too_large" || status === "tooLarge"
      ? t("popup.preview.tooLarge")
      : status === "missing"
        ? t("popup.preview.missing")
        : "";
    if (reason) link.title = reason;
    link.setAttribute("aria-disabled", "true");
    link.setAttribute("draggable", "false");
  }

  const readonly = panel?.remoteReadOnly?.value;
  const host = panel?.remoteHostName?.value;
  const historyLabel = readonly ? (host ? t("common.remoteHistoryThumb", { host }) : t("common.remoteHistoryThumbPlain")) : undefined;
  function originOnly(img: HTMLImageElement, name: string) {
    const notice = document.createElement("span");
    notice.className = "markdown-remote-origin-only";
    const reason = host ? t("common.remoteImageOriginOnly", { host }) : t("common.remoteImageOriginOnlyPlain");
    notice.textContent = name ? reason + " · " + name : reason;
    img.replaceWith(notice);
  }
  for (const img of element.querySelectorAll<HTMLImageElement>("img[data-remote-inline-status]")) {
    const { remoteInlineName: name, remoteInlineStatus: status } = img.dataset;
    if (readonly && img.dataset.remoteInlineUnmatched) {
      originOnly(img, name || img.alt);
      continue;
    }
    const notice = document.createElement("span");
    notice.className = "markdown-image-error";
    const reason = t(status === "too_large" || status === "tooLarge" ? "common.imageTooLarge" : "common.imageUnavailable");
    notice.textContent = img.alt || name ? reason + " · " + (img.alt || name) : reason;
    img.replaceWith(notice);
  }

  for (const img of element.querySelectorAll<HTMLImageElement>("img[data-remote-inline-asset]")) {
    const source = img.dataset.localImage!;
    const assetId = img.dataset.remoteInlineAsset!;
    const meta = byAssetId.get(assetId);
    const label = img.alt.trim() || meta?.name || source;
    if (readonly && !meta?.thumb) { originOnly(img, meta?.name || label); continue; }
    const ann = panel?.attachmentAnnotations;
    const { node, stop } = remoteFigure({
      label, thumb: meta?.thumb, size: meta?.size ?? 0, t, historyLabel,
      cached: () => readonly ? undefined : panel?.remoteCachedImageUrls?.value[assetId],
      state: () => readonly ? null : panel?.remoteAssetStateById?.(assetId) ?? null,
      count: () => {
        if (!ann) return 0;
        // Explicit remote files carry a host-prefixed path. Linked files use the bare asset ID.
        const set = Object.values(ann.imageSets.value).find(({ target }) =>
          (target.kind === "linkedFile" && target.path === assetId) ||
          (target.kind === "attachment" && (target.assetId === assetId || target.path === assetId ||
            target.path?.replace(/^remote:[^:]+:/, "") === assetId)));
        return set?.marks.length ?? 0;
      },
      changed: () => announceUpdate(rootHeight() - lastAnnouncedHeight),
    });
    embedCleanups.push(stop);
    if (!readonly) node.dataset.localImage = source;
    node.dataset.remoteInlineAsset = assetId;
    node.title = meta?.name || label;
    img.replaceWith(node);
  }
}

// ----- References to todos (docs/message-elements.json, `todo-ref`) -----
const KNOWN_TODO_STATES = new Set<TodoRefState>(["pending", "claimed", "waiting", "done", "gone"]);

function todoRefAnchors(): HTMLAnchorElement[] {
  if (!root.value || !html.value.includes("data-todo-ref=")) return [];
  return Array.from(root.value.querySelectorAll<HTMLAnchorElement>("a[data-todo-ref]"));
}

function setTodoRefClickable(anchor: HTMLAnchorElement, id: string, clickable: boolean): void {
  if (clickable) {
    const href = todoHref(id);
    if (anchor.getAttribute("href") !== href) anchor.setAttribute("href", href);
    anchor.removeAttribute("data-todo-unavailable");
    anchor.classList.remove("is-unavailable");
  } else {
    anchor.removeAttribute("href");
    anchor.setAttribute("data-todo-unavailable", "");
    anchor.classList.add("is-unavailable");
  }
}

/** A click, or Enter, on an available todo reference: the panel shows the todo. Nothing here opens the link itself. */
function activateTodoRef(event: MouseEvent): boolean {
  const anchor = eventElement(event)?.closest<HTMLAnchorElement>("a[data-todo-ref]");
  const id = anchor?.getAttribute("data-todo-ref");
  if (!anchor || !id || !panel?.activateTodo || anchor.hasAttribute("data-todo-unavailable") || !anchor.hasAttribute("href")) {
    return false;
  }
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
  const anchors = todoRefAnchors();
  if (!anchors.length) return;
  if (canOpenTodo.value) {
    const ids = anchors.map((anchor) => anchor.getAttribute("data-todo-ref") ?? "").filter(Boolean);
    if (ids.length) releaseTodoRefs = watchTodoRefs(ids);
  }
  applyTodoRefs(anchors);
}

/** The state is drawn beside the label by CSS from `data-todo-state`; it is never part of the text. */
function applyTodoRefs(anchors = todoRefAnchors()): void {
  const states = todoRefStates.value;
  const remoteRefs = panel?.remoteTodoRefs?.value;
  const open = panel?.activeTodoId?.value ?? null;
  const interactiveHost = canOpenTodo.value;
  const remoteHost = isRemote.value;
  for (const anchor of anchors) {
    const id = anchor.getAttribute("data-todo-ref") ?? "";
    if (!interactiveHost) {
      setTodoRefClickable(anchor, id, false);
      anchor.removeAttribute("data-todo-state");
      anchor.title = t("common.todoRef.unavailable");
      anchor.classList.remove("is-active");
      anchor.removeAttribute("aria-current");
      continue;
    }
    const localState = states.get(id)?.state;
    if (!remoteHost) {
      if (localState === "gone") {
        setTodoRefClickable(anchor, id, false);
        anchor.setAttribute("data-todo-state", "gone");
        anchor.title = t("common.todoRef.gone");
        anchor.classList.remove("is-active");
        anchor.removeAttribute("aria-current");
      } else if (localState) {
        setTodoRefClickable(anchor, id, true);
        anchor.setAttribute("data-todo-state", localState);
        anchor.title = t(`common.todoRef.${localState}`);
        const active = id === open;
        anchor.classList.toggle("is-active", active);
        if (active) anchor.setAttribute("aria-current", "true");
        else anchor.removeAttribute("aria-current");
      } else {
        setTodoRefClickable(anchor, id, true);
        anchor.removeAttribute("data-todo-state");
        anchor.removeAttribute("title");
        const active = id === open;
        anchor.classList.toggle("is-active", active);
        if (active) anchor.setAttribute("aria-current", "true");
        else anchor.removeAttribute("aria-current");
      }
      continue;
    }
    // Remote popup: resolve against synced local todos first; fall back to a non-clickable chip showing the origin state.
    if (localState && localState !== "gone") {
      setTodoRefClickable(anchor, id, true);
      anchor.setAttribute("data-todo-state", localState);
      anchor.title = t(`common.todoRef.${localState}`);
      const active = id === open;
      anchor.classList.toggle("is-active", active);
      if (active) anchor.setAttribute("aria-current", "true");
      else anchor.removeAttribute("aria-current");
      continue;
    }
    const rawOrigin = remoteRefs?.get(id);
    const originState = rawOrigin && KNOWN_TODO_STATES.has(rawOrigin) ? rawOrigin : undefined;
    setTodoRefClickable(anchor, id, false);
    anchor.classList.remove("is-active");
    anchor.removeAttribute("aria-current");
    if (originState === "gone") {
      anchor.setAttribute("data-todo-state", "gone");
      anchor.title = t("common.todoRef.gone");
    } else if (originState) {
      anchor.setAttribute("data-todo-state", originState);
      anchor.title = t("common.todoRef.unsyncedWithState", { state: t(`common.todoRef.${originState}`) });
    } else {
      anchor.removeAttribute("data-todo-state");
      anchor.title = t("common.todoRef.unsynced");
    }
  }
}

// ----- References to Agent sessions (docs/message-elements.json, `agent-ref`) -----
function localizedAgentName(kind: AgentKind): string {
  const key = `agents.kind.${kind}`;
  const translated = t(key);
  return translated === key ? agentKindLabel(kind) : translated;
}

function agentRefAnchors(): HTMLAnchorElement[] {
  if (!root.value || !html.value.includes("data-agent-ref=")) return [];
  return Array.from(root.value.querySelectorAll<HTMLAnchorElement>("a[data-agent-ref]"));
}

function setAgentRefClickable(
  anchor: HTMLAnchorElement,
  hrefValue: string | null,
  resolvedId: string | null,
  clickable: boolean,
): void {
  if (clickable && hrefValue && resolvedId) {
    if (anchor.getAttribute("href") !== hrefValue) anchor.setAttribute("href", hrefValue);
    anchor.setAttribute("data-agent-resolved", resolvedId);
    anchor.removeAttribute("data-agent-unavailable");
    anchor.classList.remove("is-unavailable");
  } else {
    anchor.removeAttribute("href");
    anchor.removeAttribute("data-agent-resolved");
    anchor.setAttribute("data-agent-unavailable", "");
    anchor.classList.add("is-unavailable");
  }
}

/** A click on an inline agent reference jumps to that session in the Agents Console. Never delegates to OS open_path. */
function activateAgentRef(event: MouseEvent): boolean {
  const anchor = eventElement(event)?.closest<HTMLAnchorElement>("a[data-agent-ref]");
  if (!anchor) return false;
  event.preventDefault();
  event.stopPropagation();
  if (anchor.hasAttribute("data-agent-unavailable") || !anchor.hasAttribute("href")) return true;
  const bare = bareSessionIdOf(anchor.getAttribute("data-agent-resolved"));
  if (!bare) return true;
  if (event.detail <= 1) {
    const targetHost = isRemote.value ? (agentRefHostId.value || null) : null;
    if (!isRemote.value || targetHost) {
      void openConsoleTarget(targetHost, bare).catch(() => {});
    }
  }
  return true;
}

let releaseAgentRefs: (() => void) | null = null;

function agentRefQueryKey(key: string): string {
  if (!isRemote.value) return key;
  const pinned = panel?.remoteAgentRefs?.value?.get(key);
  return pinned?.resolvedId ? (parseAgentRefKey(pinned.resolvedId)?.key ?? key) : key;
}

/** Subscribe to live states and titles of all agent session references currently in the DOM. */
function watchAgentRefsInDom(notify = true): void {
  releaseAgentRefs?.();
  releaseAgentRefs = null;
  const anchors = agentRefAnchors();
  if (!anchors.length) return;
  const remoteHost = isRemote.value;
  const host = remoteHost ? agentRefHostId.value : "";
  if (!remoteHost || host) {
    const ids = anchors
      .map((anchor) => anchor.getAttribute("data-agent-ref") ?? "")
      .filter(Boolean)
      .map(agentRefQueryKey);
    if (ids.length) releaseAgentRefs = watchAgentRefs(ids, remoteHost ? host : null);
  }
  applyAgentRefs(anchors, notify);
}

/** Apply live state dot, latest session title (with author/short-ID fallback), tooltip, and clickability. */
function applyAgentRefs(anchors = agentRefAnchors(), notify = true): void {
  void agentRefStates.value;
  void locale.value;
  const beforeHeight = notify ? rootHeight() : 0;
  let textChanged = false;
  const remoteRefs = panel?.remoteAgentRefs?.value;
  const remoteHost = isRemote.value;
  const host = remoteHost ? agentRefHostId.value : "";
  for (const anchor of anchors) {
    const key = anchor.getAttribute("data-agent-ref") ?? "";
    const parsed = parseAgentRefKey(key);
    if (!anchor.hasAttribute("data-agent-author-label")) {
      anchor.setAttribute("data-agent-author-label", anchor.textContent ?? "");
    }
    const authorLabel = anchor.getAttribute("data-agent-author-label") ?? "";
    const pinned = remoteHost ? remoteRefs?.get(key) : undefined;
    const queryKey = pinned?.resolvedId ? (parseAgentRefKey(pinned.resolvedId)?.key ?? key) : key;
    const live =
      !remoteHost || host
        ? (getAgentRefState(remoteHost ? host : null, queryKey) ??
          getAgentRefState(remoteHost ? host : null, key))
        : undefined;
    const effective = resolveEffectiveAgentRef(live, pinned);
    const kind = effective?.agentKind ?? parsed?.kind ?? null;
    const agentName = kind ? localizedAgentName(kind) : "";

    const liveTitle = effective && !effective.ambiguous ? (effective.title?.trim() ?? "") : "";
    const displayText = liveTitle || (authorLabel.trim() ? authorLabel : (parsed?.id ?? key));
    if (anchor.textContent !== displayText) {
      anchor.textContent = displayText;
      textChanged = true;
    }

    if (!effective) {
      anchor.removeAttribute("data-agent-ambiguous");
      anchor.classList.remove("is-ambiguous");
      if (remoteHost && !host) {
        setAgentRefClickable(anchor, null, null, false);
        anchor.setAttribute("data-agent-state", "gone");
        anchor.title = agentName
          ? t("common.agentRef.gone", { agent: agentName })
          : t("common.agentRef.state.gone");
      } else {
        anchor.removeAttribute("href");
        anchor.removeAttribute("data-agent-resolved");
        anchor.removeAttribute("data-agent-unavailable");
        anchor.classList.remove("is-unavailable");
        anchor.removeAttribute("data-agent-state");
        if (agentName) anchor.title = agentName;
        else anchor.removeAttribute("title");
      }
      continue;
    }

    if (effective.ambiguous) {
      setAgentRefClickable(anchor, null, null, false);
      anchor.setAttribute("data-agent-state", "gone");
      anchor.setAttribute("data-agent-ambiguous", "");
      anchor.classList.add("is-ambiguous");
      anchor.title = t("common.agentRef.ambiguous");
      continue;
    }

    anchor.removeAttribute("data-agent-ambiguous");
    anchor.classList.remove("is-ambiguous");
    anchor.setAttribute("data-agent-state", effective.state);
    const bare = bareSessionIdOf(effective.resolvedId);
    const canJump = effective.state !== "gone" && bare !== null && (!remoteHost || host.length > 0);
    const hrefValue = parsed ? agentHref(parsed.kind, parsed.id) : null;
    setAgentRefClickable(anchor, hrefValue, effective.resolvedId, canJump);
    anchor.title = agentName
      ? t(`common.agentRef.${effective.state}`, { agent: agentName })
      : t(`common.agentRef.state.${effective.state}`);
  }
  if (notify && textChanged) {
    announceUpdate(rootHeight() - beforeHeight);
  }
}

function allowInlineFileLink(): boolean {
  if (!panel || panel.remoteReadOnly?.value) return false;
  if (!isRemote.value) return true;
  return (panel.remoteInlineAssets?.value?.size ?? 0) > 0;
}

/**
 * Click or Enter on a local image or on a link to a local file: the panel gets it (docs/specs/popup-file-links.md
 * §3.2). An image comes first, since it may sit inside a link.
 */
function activateLocal(event: Event, activation: LinkActivation, path: string | null): boolean {
  if (!path || !allowInlineFileLink()) return false;
  event.preventDefault();
  event.stopPropagation();
  panel!.activateLink(path, activation);
  return true;
}

function onRootKeydown(event: KeyboardEvent): void {
  if (event.ctrlKey || event.metaKey || event.altKey || (event.key !== "Enter" && event.key !== " ")) return;
  // The image is a button: Enter and Space act as a plain click. A focused link needs nothing, Enter clicks it.
  if (activateLocal(event, { detail: 0, metaKey: false, ctrlKey: false }, localImageAt(event))) return;
  openLocalImage(event);
}

function onRootContextmenu(event: MouseEvent): void {
  const path = allowInlineFileLink() ? localImageAt(event) ?? localLinkAt(event) : null;
  if (!panel || !path) return;
  event.preventDefault();
  panel.showLinkMenu(path);
}

/** Every link or image whose file is on show in the panel is selected; applied again after each DOM replacement. */
function applyActiveLinks(): void {
  const element = root.value;
  if (!panel || !element) return;
  const active = panel.activeLinkPaths.value;
  for (const node of Array.from(element.querySelectorAll<HTMLElement>("a[data-local-file], img[data-local-image], button.markdown-remote-image[data-local-image], button.markdown-remote-figure[data-local-image]"))) {
    const path = node.getAttribute("data-local-file") ?? node.getAttribute("data-local-image") ?? "";
    const on = path !== "" && (active.has(path) || active.has(node.dataset.remoteInlineAsset ?? ""));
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

function clearEmbedEffects(): void {
  for (const cleanup of embedCleanups.splice(0)) cleanup();
}

function inlineTextAction(wrapper: HTMLElement, source: string) {
  const ann = panel?.attachmentAnnotations;
  if (!ann || ann.readonly || !panel?.activateBlock || !wrapper.dataset.blockId) return;
  const blockIndex = Number(wrapper.dataset.htmlBlockIndex ?? 0);
  const key = targetKey({ kind: "inlineHtml", blockIndex });
  const allowed = () => ann.canAddForKey(key);
  const action = htmlSelectionAction(t("popup.annotations.add"), allowed);
  embedCleanups.push(watch(allowed, ok => { if (!ok) action.clear(); }), action.clear);
  return (frame: HTMLIFrameElement, nonce: string, data: unknown) => {
    const htmlSelection = action.receive(frame, nonce, parseAnnotatorSandboxMessage(data, nonce));
    if (!htmlSelection) return;
    ann.activeHtmlTool.value = "browse";
    panel.activateBlock({
      id: wrapper.dataset.blockId!, kind: "html", language: "html", text: source,
      title: t("common.htmlPreview.title"), blockIndex, htmlSelection, htmlPreview: htmlPreviewOf(wrapper),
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
  const heightKey = sourceHeightKey(source);

  const onMessage = (event: MessageEvent): void => {
    if (!iframe || event.source !== iframe.contentWindow) return;
    if (find?.receive(event.data)) return;
    selection?.(iframe, nonce, event.data);
    const parsed = parseSandboxMessage(event.data, nonce, SEAMLESS_HEIGHT_LIMITS);
    if (!parsed) return;
    if (parsed.type === "height") {
      rememberInlineHeight(heightKey, parsed.height);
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
    const theme = effectiveColorScheme.value;
    const doc = () => buildSandboxedHtmlDocument({
      source,
      theme,
      nonce,
      measureHeight: true,
      presentation: "seamless",
      hostTokens: readHostSandboxTokens(wrapper, theme),
      enableFind: searchable,
      enableAnnotator: selection ? "selection" : false,
    });
    const el = window.document.createElement("iframe");
    el.className = "html-preview-frame";
    el.setAttribute("sandbox", "allow-scripts");
    el.setAttribute("referrerpolicy", "no-referrer");
    el.setAttribute("title", t("common.htmlPreview.title"));
    el.style.height = `${recallInlineHeight(heightKey) ?? HTML_INLINE_DEFAULT_HEIGHT}px`;
    iframe = el;
    canvas.appendChild(el);
    if (searchable) find = attachInlineHtmlFind({ iframe: el, canvas, nonce, onReady: () => announceUpdate(0), onKey: announceFindKey });
    window.addEventListener("message", onMessage);
    void registerSandboxUrl(doc, htmlSandboxRegister, convertFileSrc).then(({ url, token }) => {
      if (cleanedUp || iframe !== el) {
        if (token) void htmlSandboxRelease(token).catch(() => {});
        return;
      }
      if (!url) {
        window.removeEventListener("message", onMessage);
        find?.dispose();
        find = null;
        el.remove();
        iframe = null;
        showingSource = true;
        syncMode();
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

  // The page has no frame of its own, so its bar is a quiet line above it, as on the phone: the caption on the left, the
  // actions on the right. It scrolls with the text and never floats or hides.
  const bar = window.document.createElement("div");
  bar.className = "blk-bar";
  bar.setAttribute("data-find-skip", "");
  const caption = window.document.createElement("span");
  caption.className = "blk-caption";
  caption.textContent = t("common.htmlPreview.title");
  const actions = window.document.createElement("span");
  actions.className = "blk-actions";
  actions.setAttribute("role", "toolbar");
  actions.setAttribute("aria-label", t("common.htmlPreview.title"));
  bar.append(caption, actions);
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
    htmlPreview: htmlPreviewOf(wrapper),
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
    embedCleanups.push(stopWatch);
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
    copyBlockButton(t, t("common.copyCode"), () => source, embedCleanups),
  );
  wrapper.prepend(bar);
  embedCleanups.push(() => {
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
    wrapper.classList.remove("html-preview-rendered", "is-seamless", "is-showing-source");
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
    // Source is code and looks like code (a framed block); the page itself has no frame.
    wrapper.classList.toggle("is-showing-source", showingSource);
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

  wrapper.classList.add("html-preview-rendered", "is-seamless");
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
      embedCleanups.push(() => status.remove());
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
      embedCleanups.push(() => status.remove());
      announceUpdate(0);
    }
    return;
  }
  const before = rootHeight();
  const nonce = createSandboxNonce();
  const selection = inlineTextAction(wrapper, source);
  const searchable = findable();
  const theme = effectiveColorScheme.value;
  const doc = () => buildSandboxedHtmlDocument({
    source,
    theme,
    nonce,
    measureHeight: true,
    hostTokens: readHostSandboxTokens(wrapper, theme),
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
    if (!url) {
      const height = rootHeight();
      cleanup();
      syncButton(false);
      announceUpdate(rootHeight() - height);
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
    } else if (parsed.type === "canvas") {
      // The paper of the page (see `bridgeScript`): the frame has no canvas of its own in a transparent window.
      iframe.style.backgroundColor = parsed.color;
    } else if (parsed.type === "openLink" && window.document.visibilityState !== "hidden") {
      const now = Date.now();
      if (now - lastLinkOpenedAt < HTML_LINK_COOLDOWN_MS) return;
      lastLinkOpenedAt = now;
      void openPath(parsed.href).catch(() => {});
    }
  };
  window.addEventListener("message", onMessage);
  const cleanup = () => {
    if (disposed) return;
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
  };
  embedCleanups.push(cleanup);
  announceUpdate(rootHeight() - before);
}

let lastHydratedHtml: string | null = null;
let domMutatedSinceHtml = false;

async function hydrateMermaid(forceReset = false): Promise<void> {
  const token = ++generation;
  wideBlockCleanup?.();
  wideBlockCleanup = undefined;
  imageCleanup?.();
  imageCleanup = null;
  clearEmbedEffects();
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
  if (currentHtml.includes("<pre") || currentHtml.includes("<table")) {
    element.querySelectorAll<HTMLElement>("[data-html-preview]").forEach((node, idx) => {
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
    embedCleanups.push(attachCodeHighlightUpgrade(element));
  }
  if (!isRemote.value) imageCleanup = hydrateImages(element, {
    t, panel: !!panel, changed: () => announceUpdate(rootHeight() - lastAnnouncedHeight),
  });
  else hydrateRemoteInlineElements(element);
  applyActiveLinks();
  watchTodoRefsInDom();
  watchAgentRefsInDom(false);
  if (props.enableMermaid) {
    embedCleanups.push(enhanceInlineMermaid(element, {
      t, announceUpdate, activateBlock: panel?.activateBlock, lazy: props.lazyMermaid,
    }));
  }
  domMutatedSinceHtml = true;
  announceUpdate(rootHeight() - beforeHeight);
}

function onRootClick(event: MouseEvent): void {
  if (eventElement(event)?.closest(".markdown-remote-figure.is-readonly, .markdown-remote-origin-only")) {
    event.preventDefault();
    return;
  }
  if (activateTodoRef(event)) return;
  if (activateAgentRef(event)) return;
  if (activateLocal(event, event, localImageAt(event) ?? localLinkAt(event))) return;
  if (openLocalImage(event)) return;
  if (handleCodeCopyClick(event)) return;
  handleMarkdownLinkClick(event, isRemote.value ? "" : props.baseDirectory, !isRemote.value);
}

onMounted(() => {
  mounted.value = true;
  ensureAgentRefLogoVars();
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
      html.value.includes("data-md-dark=") || html.value.includes("data-md-light=") ||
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
watch(
  [todoRefStates, () => panel?.remoteTodoRefs?.value, () => panel?.activeTodoId?.value, isRemote, locale],
  () => { if (mounted.value) applyTodoRefs(); },
  { flush: "post" },
);
watch(
  [agentRefStates, locale],
  () => { if (mounted.value) applyAgentRefs(); },
  { flush: "post" },
);
watch(
  [agentRefHostId, isRemote, () => panel?.remoteAgentRefs?.value],
  () => { if (mounted.value) watchAgentRefsInDom(); },
  { flush: "post" },
);
watch(
  [() => panel?.activeBlockId?.value, () => panel?.attachmentAnnotations?.activeHtmlTool.value],
  applyActiveBlock,
  { flush: "post" },
);

onBeforeUnmount(() => {
  mounted.value = false;
  releaseTodoRefs?.();
  releaseTodoRefs = null;
  releaseAgentRefs?.();
  releaseAgentRefs = null;
  wideBlockCleanup?.();
  imageCleanup?.();
  imageCleanup = null;
  generation += 1;
  clearEmbedEffects();
});
</script>

<template>
  <div ref="root" class="markdown-body" :data-block-owner="panel?.ownerId?.value" v-html="html" @click="onRootClick" @contextmenu="onRootContextmenu" @keydown="onRootKeydown"></div>
</template>
