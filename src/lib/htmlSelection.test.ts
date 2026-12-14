// @vitest-environment jsdom
import { expect, it } from "vitest";
import runtime from "./htmlAnnotatorScript.js?raw";

// Each document owns its selection and the capture listeners that outlive it.
function preview(ios: boolean) {
  const frame = document.createElement("iframe");
  document.body.append(frame);
  const win = frame.contentWindow!;
  const doc = win.document;
  doc.body.innerHTML = '<p id="caption">Choose <strong>this line</strong> here</p><input value="private">';
  const messages: { type: string; [key: string]: unknown }[] = [];
  const config = { isIos: ios, nonce: "page", post: (m: typeof messages[number]) => messages.push(m) };
  const api = new Function("window", "document", "config", runtime + "\nreturn initAskHumanHtmlAnnotator(config);")(win, doc, config);
  let left = 93;
  const range = doc.createRange();
  Object.getPrototypeOf(range).getBoundingClientRect = () => new DOMRect(left, 35, 60, 16);
  const select = () => {
    range.selectNodeContents(doc.querySelector("strong")!);
    win.getSelection()!.removeAllRanges();
    win.getSelection()!.addRange(range);
    doc.dispatchEvent(new Event("selectionchange"));
  };
  const command = (type: string, extra = {}) => api.handleCommand({ type: "ah-html-" + type, nonce: "page", ...extra });
  return { frame, win, doc, messages, select, command, reflow: () => { left = 12; } };
}

it.each([false, true])("offers browse annotations, captures on demand and relocates the quote after reflow (iOS %s)", ios => {
  const { frame, win, doc, messages, select, command, reflow } = preview(ios);
  try {
    select();
    expect(messages[messages.length - 1]).toMatchObject({ type: "ah-html-selection-state", hasSelection: true });
    expect(messages.some(m => m.type === "ah-html-pick-text")).toBe(false);
    expect(win.getSelection()?.toString()).toBe("this line");
    command("capture-selection");
    const pick = messages.find(m => m.type === "ah-html-pick-text");
    expect(pick).toMatchObject({ quote: "this line", bbox: { x: 93 } });
    expect(messages[messages.length - 1]).toMatchObject({ hasSelection: false });
    reflow();
    command("open-selection", { pick: { ...pick } });
    expect(messages[messages.length - 1]).toMatchObject({ quote: "this line", bbox: { x: 12 } });
    doc.querySelector("input")!.focus();
    messages.length = 0;
    select();
    command("capture-selection");
    expect(messages).toEqual([]);
    doc.querySelector("input")!.blur();
    command("set-tool", { tool: "browse", readonly: true });
    select();
    command("capture-selection");
    expect(messages).toEqual([]);
  } finally {
    frame.remove();
  }
});
