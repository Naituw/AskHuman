import type { HtmlSandboxAnnotatorMessage, HtmlTextPick } from "./htmlAnnotations";
import { blockIconSvg } from "./inlineWideBlocks";

/** One host-owned action per sandbox. The iframe keeps its live selection until the click. */
export function htmlSelectionAction(label: string, allowed: () => boolean) {
  let button: HTMLButtonElement | undefined;
  let requested = false;
  function clear() {
    button?.remove();
    button = undefined;
  }
  function receive(frame: HTMLIFrameElement, nonce: string, event: HtmlSandboxAnnotatorMessage | null): HtmlTextPick | undefined {
    if (event?.type === "pickText" && requested) {
      requested = false;
      if (allowed()) return event;
    }
    if (event?.type !== "selection") return;
    clear();
    const rect = event.anchorRect;
    const stage = frame.parentElement;
    if (!stage || !rect || !allowed() || rect.top + rect.height <= 0 || rect.top >= frame.clientHeight) return;
    const action = document.createElement("button");
    action.type = "button";
    action.className = "an-fab html-selection-action";
    action.setAttribute("data-find-skip", "");
    action.append(blockIconSvg("annotate"), label);
    action.addEventListener("mousedown", e => e.preventDefault());
    action.addEventListener("click", e => {
      e.stopPropagation();
      clear();
      if (!allowed()) return;
      requested = true;
      frame.contentWindow?.postMessage({ type: "ah-html-capture-selection", nonce }, "*");
    });
    stage.append(action);
    button = action;
    const x = rect.left + (rect.width - action.offsetWidth) / 2;
    const above = rect.top - action.offsetHeight - 6;
    const y = above >= 4 ? above : rect.top + rect.height + 6;
    action.style.left = Math.max(4, Math.min(x, frame.clientWidth - action.offsetWidth - 4)) + "px";
    action.style.top = Math.max(4, Math.min(y, frame.clientHeight - action.offsetHeight - 4)) + "px";
  }
  return { receive, clear };
}
