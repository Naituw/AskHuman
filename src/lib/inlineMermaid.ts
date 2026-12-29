import type { MermaidDocument } from "./mermaid";
import {
  MERMAID_MAX_DIAGRAMS,
  MERMAID_MAX_TEXT_SIZE,
  mermaidFitScale,
} from "./mermaidLimits";
import { clearAtomicFindText, setAtomicFindText } from "./findInDom";
import { loadMermaidAdapter } from "./mermaidLoader";
import { effectiveColorScheme } from "./theme";
import {
  copyBlockButton, expandButton, observeStickyBlock, setBlockButtonIcon,
  type ActivateBlock, type Translate,
} from "./inlineWideBlocks";

function diagramFontSize(wrapper: HTMLElement): number {
  const value = Number.parseFloat(window.getComputedStyle(wrapper).fontSize);
  return Number.isFinite(value) && value > 0 ? value : 14;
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

/** Shared by message blocks and sanitized Markdown files. Only the message host can expand a block. */
export function enhanceInlineMermaid(root: HTMLElement, options: {
  t: Translate;
  announceUpdate: (heightDelta: number) => void;
  activateBlock?: ActivateBlock;
  lazy?: boolean;
}): () => void {
  const { t, announceUpdate, activateBlock: activate, lazy } = options;
  const rootHeight = () => root.getBoundingClientRect().height;
  const cleanups: Array<() => void> = [];
  let observer: IntersectionObserver | null = null;
  let disposed = false;

  function statusText(code: "rendering" | "failed" | "tooLarge" | "tooMany"): string {
    return t(`common.mermaid.${code}`);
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
    fontSize: number,
  ): void {
    if (disposed || !root.contains(wrapper)) return;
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
    cleanups.push(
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
    if (activate) {
      actions.append(expandButton(wrapper, t("common.wideBlock.expand"), opener => activate({
        id: wrapper.dataset.blockId!, kind: "mermaid", title: t("common.wideBlock.mermaidTitle"),
        language: "mermaid", text: pre.querySelector("code")!.textContent!,
      }, opener)));
    }
    actions.append(
      copyBlockButton(t, t("common.copyCode"), () => pre.querySelector("code")?.textContent ?? "", cleanups),
    );
    bar.append(caption, actions);
    wrapper.prepend(bar);
    cleanups.push(observeStickyBlock(wrapper));
    cleanups.push(() => {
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
  ): void {
    if (disposed || !root.contains(wrapper)) return;
    const beforeHeight = rootHeight();
    wrapper.querySelector(".mermaid-status")?.remove();
    wrapper.classList.remove("mermaid-loading");
    wrapper.classList.add("mermaid-error");
    wrapper.removeAttribute("data-mermaid-pending");
    makeStatus(wrapper, code);
    announceUpdate(rootHeight() - beforeHeight);
  }

  async function renderBlock(wrapper: HTMLElement): Promise<void> {
    const pre = Array.from(wrapper.children).find(
      (child): child is HTMLElement =>
        child instanceof HTMLElement && child.localName === "pre",
    );
    const code = pre?.querySelector("code");
    if (!pre || !code) {
      markFailure(wrapper, "failed");
      return;
    }
    const source = code.textContent ?? "";
    if (source.length > MERMAID_MAX_TEXT_SIZE) {
      markFailure(wrapper, "tooLarge");
      return;
    }

    wrapper.classList.add("mermaid-loading");
    makeStatus(wrapper, "rendering");
    try {
      const renderer = await loadMermaidAdapter();
      if (disposed || !root.contains(wrapper)) return;
      const fontSize = diagramFontSize(wrapper);
      const document = await renderer.renderMermaid(
        source,
        effectiveColorScheme.value,
        fontSize,
      );
      installDiagram(wrapper, pre, document, fontSize);
    } catch (error) {
      const code =
        typeof error === "object" &&
        error !== null &&
        "code" in error &&
        error.code === "tooLarge"
          ? "tooLarge"
          : "failed";
      markFailure(wrapper, code);
    }
  }

  function scheduleBlock(wrapper: HTMLElement): void {
    if (!lazy || typeof IntersectionObserver === "undefined") {
      void renderBlock(wrapper);
      return;
    }
    if (!observer) {
      observer = new IntersectionObserver(
        (entries) => {
          for (const entry of entries) {
            if (!entry.isIntersecting) continue;
            const target = entry.target as HTMLElement;
            observer?.unobserve(target);
            void renderBlock(target);
          }
        },
        { root: null, rootMargin: "320px 0px" },
      );
    }
    observer.observe(wrapper);
  }

  const blocks = Array.from(
    root.querySelectorAll<HTMLElement>(".mermaid-block[data-mermaid-pending]"),
  );
  blocks.forEach((wrapper, index) => {
    if (index >= MERMAID_MAX_DIAGRAMS) {
      markFailure(wrapper, "tooMany");
    } else {
      scheduleBlock(wrapper);
    }
  });

  return () => {
    disposed = true;
    observer?.disconnect();
    for (const cleanup of cleanups) cleanup();
    root.querySelectorAll("[data-find-atomic]").forEach(clearAtomicFindText);
  };
}
