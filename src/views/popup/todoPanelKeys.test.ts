import { afterEach, describe, expect, it } from "vitest";
import { todoPanelOwnsKey } from "./todoPanelKeys";

function typeInto(selector: string, init: KeyboardEventInit): { event: KeyboardEvent; owned: boolean } {
  const target = document.querySelector(selector)!;
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  Object.defineProperty(event, "target", { value: target });
  return { event, owned: todoPanelOwnsKey(event) };
}

describe("todoPanelOwnsKey", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  function mount() {
    document.body.innerHTML = `
      <div class="todo-ref-panel"><textarea id="note"></textarea><button id="send">Send</button></div>
      <textarea id="reply"></textarea>`;
  }

  it("keeps Enter typed into the note box away from the popup", () => {
    mount();
    expect(typeInto("#note", { key: "Enter", metaKey: true }).owned).toBe(true);
    expect(typeInto("#note", { key: "Enter" }).owned).toBe(true);
    expect(typeInto("#note", { key: "1", metaKey: true }).owned).toBe(true);
  });

  it("leaves keys elsewhere alone", () => {
    mount();
    expect(typeInto("#reply", { key: "Enter", metaKey: true }).owned).toBe(false);
    // A button of the panel is not a field: the popup's own rules for buttons apply.
    expect(typeInto("#send", { key: "Enter" }).owned).toBe(false);
  });

  it("lets the window-wide close and find shortcuts through", () => {
    mount();
    const mod = /Mac/i.test(navigator.platform) ? { metaKey: true } : { ctrlKey: true };
    expect(typeInto("#note", { key: "w", ...mod }).owned).toBe(false);
    expect(typeInto("#note", { key: "f", ...mod }).owned).toBe(false);
  });

  it("makes Esc leave the field instead of closing anything", () => {
    mount();
    const note = document.querySelector<HTMLTextAreaElement>("#note")!;
    note.focus();
    expect(document.activeElement).toBe(note);
    const { event, owned } = typeInto("#note", { key: "Escape" });
    expect(owned).toBe(true);
    expect(event.defaultPrevented).toBe(true);
    expect(document.activeElement).not.toBe(note);
  });

  it("does not touch a key while an input method is composing", () => {
    mount();
    const { event, owned } = typeInto("#note", { key: "Escape", isComposing: true });
    expect(owned).toBe(true);
    expect(event.defaultPrevented).toBe(false);
  });
});
