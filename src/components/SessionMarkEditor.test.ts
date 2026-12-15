// The editor of a session's mark and title (docs/specs/session-marks.md §6), through the real component and store.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createI18n } from "vue-i18n";
import en from "../i18n/en";
import zh from "../i18n/zh";
import type { SessionTitleReport } from "../lib/ipc";
import { remoteSessionMarks, resetSessionMarksForTest, sessionMarks } from "../lib/sessionMarkStore";
import * as ipc from "../lib/ipc";
import type { SessionMark } from "../lib/sessionMarks";
import SessionMarkEditor from "./SessionMarkEditor.vue";

const edits: Array<[string, string, SessionMark | null] | [string, string, SessionMark | null, string]> = [];
const titles: Array<[string, string, string] | [string, string, string, string]> = [];
let pinned = false;
let failMark: string | null = null;
let titleReport: SessionTitleReport = { title: "", layers: [] };

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("../lib/ipc", () => ({
  sessionMarksLoad: vi.fn(async () => ({})),
  sessionMarksRemoteLoad: vi.fn(async () => ({})),
  sessionTitlePinned: vi.fn(async () => pinned),
  sessionEditMark: vi.fn(async (agent: string, sessionId: string, mark: SessionMark | null, hostId?: string | null) => {
    if (failMark) throw new Error(failMark);
    edits.push(hostId ? [agent, sessionId, mark, hostId] : [agent, sessionId, mark]);
    return { mark };
  }),
  sessionEditTitle: vi.fn(async (agent: string, sessionId: string, title: string, hostId?: string | null) => {
    titles.push(hostId ? [agent, sessionId, title, hostId] : [agent, sessionId, title]);
    return { ...titleReport, title };
  }),
}));

describe("SessionMarkEditor", () => {
  const wrappers: VueWrapper[] = [];
  beforeEach(() => {
    edits.length = 0;
    titles.length = 0;
    pinned = false;
    failMark = null;
    titleReport = {
      title: "",
      layers: [
        { id: "askhuman", state: "done", detail: "saved" },
        { id: "terminal", state: "done", detail: "window renamed" },
        { id: "native", state: "queued", detail: "the Agent takes it up by itself", level: "later" },
      ],
    };
    resetSessionMarksForTest();
  });
  afterEach(() => {
    wrappers.splice(0).forEach((wrapper) => wrapper.unmount());
    document.body.innerHTML = "";
  });

  function open(props: Partial<InstanceType<typeof SessionMarkEditor>["$props"]> = {}, locale: "en" | "zh" = "en") {
    const wrapper = mount(SessionMarkEditor, {
      attachTo: document.body,
      props: { agentKind: "claude", sessionId: "s1", title: "Fix the cache", x: 20, y: 30, ...props },
      global: { plugins: [createI18n({ legacy: false, locale, messages: { en, zh } })] },
    });
    wrappers.push(wrapper);
    return wrapper;
  }
  const dialog = () => document.body.querySelector<HTMLElement>("[data-testid='session-mark-editor']")!;
  const input = (label: RegExp | string) =>
    Array.from(dialog().querySelectorAll<HTMLInputElement>("input")).find((el) => (typeof label === "string" ? el.id === label : label.test(el.getAttribute("aria-label") ?? "")))!;
  const buttonByText = (text: string) => Array.from(dialog().querySelectorAll<HTMLButtonElement>("button")).find((el) => el.textContent?.trim() === text)!;
  async function type(el: HTMLInputElement, value: string) {
    el.value = value;
    el.dispatchEvent(new Event("input", { bubbles: true }));
    await flushPromises();
  }
  const colorButton = (name: string) => dialog().querySelector<HTMLButtonElement>(`.smf-color[aria-label="${name}"]`)!;

  it("opens at the corner it was asked for, names the session, and focuses the title", async () => {
    open();
    await flushPromises();
    expect(dialog().getAttribute("role")).toBe("dialog");
    expect(dialog().style.left).toBe("20px");
    expect(dialog().style.top).toBe("30px");
    expect(dialog().textContent).toContain("Claude Code · Fix the cache");
    expect(document.activeElement).toBe(input("sme-title"));
    expect((input("sme-title")).value).toBe("Fix the cache");
    // Nothing to take off from a session without a mark.
    expect(buttonByText("Clear mark")).toBeUndefined();
  });

  it("saves a new mark and closes, leaving the title alone", async () => {
    const wrapper = open();
    await flushPromises();
    await type(input(/Symbol/), "f");
    expect((input(/Symbol/)).value).toBe("F");
    await type(input(/Label/), "前端");
    colorButton("Blue").click();
    await flushPromises();
    buttonByText("Save").click();
    await flushPromises();
    expect(edits).toEqual([["claude", "s1", { glyph: "F", color: "blue", label: "前端" }]]);
    expect(titles).toEqual([]);
    expect(wrapper.emitted("close")).toHaveLength(1);
  });

  it("refuses a colour emoji in the symbol field at once and says what is allowed", async () => {
    open();
    await flushPromises();
    await type(input(/Symbol/), "😀");
    expect((input(/Symbol/)).value).toBe("");
    expect(dialog().querySelector("[role='alert']")!.textContent).toContain("Colour emoji are not supported");
    await type(input(/Symbol/), "7");
    expect(dialog().querySelector("[role='alert']")).toBeNull();
    expect((input(/Symbol/)).value).toBe("7");
  });

  it("takes the last character typed when a second one is added to the symbol field", async () => {
    open();
    await flushPromises();
    await type(input(/Symbol/), "a");
    await type(input(/Symbol/), "ab");
    expect((input(/Symbol/)).value).toBe("B");
  });

  it("waits for an input method to finish before it reads the symbol", async () => {
    open();
    await flushPromises();
    const field = input(/Symbol/);
    field.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    field.value = "qian";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    expect(dialog().querySelector("[role='alert']")).toBeNull();
    field.value = "前";
    field.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "前" }));
    await flushPromises();
    expect(field.value).toBe("前");
    buttonByText("Save").click();
    await flushPromises();
    expect(edits[0][2]).toEqual({ glyph: "前", color: expect.any(String), label: "" });
  });

  it("makes a plain dot of a colour picked alone, and takes the first character of a label for a symbol", async () => {
    open();
    await flushPromises();
    colorButton("Teal").click();
    await flushPromises();
    buttonByText("Save").click();
    await flushPromises();
    expect(edits.pop()![2]).toEqual({ glyph: "i:circle", color: "teal", label: "" });

    const second = open({ sessionId: "s2" });
    await flushPromises();
    const label = Array.from(document.body.querySelectorAll<HTMLInputElement>("input")).filter((el) => /Label/.test(el.getAttribute("aria-label") ?? "")).pop()!;
    await type(label, "iOS发版");
    const save = Array.from(document.body.querySelectorAll<HTMLButtonElement>(".sme-btn.primary")).pop()!;
    save.click();
    await flushPromises();
    expect(edits.pop()![2]).toMatchObject({ glyph: "I", label: "iOS发版" });
    second.unmount();
  });

  it("uses a built-in icon as the symbol and shows it in the symbol box", async () => {
    open();
    await flushPromises();
    dialog().querySelector<HTMLButtonElement>(".smf-icons button[aria-label='Rocket']")!.click();
    await flushPromises();
    expect(dialog().querySelector(".smf-gly-icon i.mark-icon")).not.toBeNull();
    expect((input(/Symbol/)).value).toBe("");
    expect(dialog().querySelector(".smf-icons button[aria-pressed='true']")!.getAttribute("aria-label")).toBe("Rocket");
    buttonByText("Save").click();
    await flushPromises();
    expect(edits[0][2]).toMatchObject({ glyph: "i:rocket" });
  });

  it("does not save a label that is too long, and keeps the editor open", async () => {
    const wrapper = open();
    await flushPromises();
    await type(input(/Label/), "123456789");
    buttonByText("Save").click();
    await flushPromises();
    expect(edits).toEqual([]);
    expect(dialog().querySelector("[role='alert']")!.textContent).toContain("up to 8 characters");
    expect(wrapper.emitted("close")).toBeUndefined();
  });

  it("shows why a change was refused and stays open", async () => {
    const wrapper = open();
    await flushPromises();
    failMark = "the mark store is full";
    await type(input(/Symbol/), "x");
    buttonByText("Save").click();
    await flushPromises();
    expect(dialog().querySelector("[role='alert']")!.textContent).toContain("the mark store is full");
    expect(wrapper.emitted("close")).toBeUndefined();
  });

  it("changes the mark of a marked session and can take it off", async () => {
    sessionMarks.value = { "claude:s1": { glyph: "F", color: "blue", label: "前端", updatedAtMs: 1 } };
    const wrapper = open();
    await flushPromises();
    expect((input(/Symbol/)).value).toBe("F");
    expect((input(/Label/)).value).toBe("前端");
    expect(colorButton("Blue").getAttribute("aria-pressed")).toBe("true");
    buttonByText("Clear mark").click();
    await flushPromises();
    expect(edits).toEqual([["claude", "s1", null]]);
    expect(wrapper.emitted("close")).toHaveLength(1);
  });

  it("offers the marks in use for one click, without the one the session has", async () => {
    sessionMarks.value = {
      "claude:s1": { glyph: "F", color: "blue", label: "前端", updatedAtMs: 1 },
      "cursor:a": { glyph: "B", color: "red", label: "后端", updatedAtMs: 2 },
    };
    open();
    await flushPromises();
    const common = Array.from(dialog().querySelectorAll<HTMLButtonElement>(".smf-common button"));
    expect(common.map((button) => button.textContent!.replace(/[\uFE0E\s]+/g, ""))).toEqual(["B后端"]);
    common[0].click();
    await flushPromises();
    expect((input(/Symbol/)).value).toBe("B");
    expect((input(/Label/)).value).toBe("后端");
    expect(colorButton("Red").getAttribute("aria-pressed")).toBe("true");
  });

  it("marks the colours other sessions already wear", async () => {
    sessionMarks.value = {
      "claude:s1": { glyph: "F", color: "blue", label: "", updatedAtMs: 1 },
      "cursor:a": { glyph: "B", color: "red", label: "", updatedAtMs: 2 },
    };
    open();
    await flushPromises();
    expect(colorButton("Red").classList.contains("used")).toBe(true);
    // Its own colour is not another session's.
    expect(colorButton("Blue").classList.contains("used")).toBe(false);
  });

  describe("the title", () => {
    it("says the title follows the Agent until the person changes it, and that a change is pinned", async () => {
      open();
      await flushPromises();
      expect(dialog().querySelector(".sme-pin")!.textContent).toContain("Follows the Agent’s naming");
      await type(input("sme-title"), "Release train");
      expect(dialog().querySelector(".sme-pin")!.textContent).toContain("Pinned once saved");
      expect(buttonByText("Save and sync")).toBeDefined();
      buttonByText("Revert").click();
      await flushPromises();
      expect(input("sme-title").value).toBe("Fix the cache");
      expect(buttonByText("Save")).toBeDefined();
      expect(dialog().querySelector(".sme-pin")!.textContent).not.toContain("Pinned once saved");
    });

    it("says so when the person's own title is already in force", async () => {
      pinned = true;
      open();
      await flushPromises();
      expect(dialog().querySelector(".sme-pin")!.textContent).toContain("the Agent’s later naming is skipped");
      expect(dialog().querySelector(".sme-link")).toBeNull();
    });

    it("treats a blank title as no change", async () => {
      const wrapper = open();
      await flushPromises();
      await type(input("sme-title"), "   ");
      await type(input(/Symbol/), "x");
      buttonByText("Save").click();
      await flushPromises();
      expect(titles).toEqual([]);
      expect(wrapper.emitted("close")).toHaveLength(1);
    });

    it("saves the mark, then the title, and shows how far each place got before it closes", async () => {
      const wrapper = open();
      await flushPromises();
      await type(input(/Symbol/), "r");
      await type(input("sme-title"), "  Release train  ");
      buttonByText("Save and sync").click();
      await flushPromises();
      expect(edits).toHaveLength(1);
      expect(titles).toEqual([["claude", "s1", "Release train"]]);
      // The editor stays up to show the result.
      expect(wrapper.emitted("close")).toBeUndefined();
      const rows = Array.from(dialog().querySelectorAll<HTMLElement>(".sme-sync li")).map((row) => row.textContent!.trim());
      // The mark, the place, and how far it got.
      expect(rows).toEqual(["✓AskHumanUpdated", "✓TerminalUpdated", "…Claude CodeThe Agent shows it later"]);
      expect(dialog().querySelector(".sme-sync-head")!.textContent).toContain("Title synced");
      expect(dialog().querySelector(".sme-pin")!.textContent).toContain("the Agent’s later naming is skipped");
      buttonByText("Done").click();
      expect(wrapper.emitted("close")).toHaveLength(1);
    });

    it("words a layer that has no way in, and one that failed", async () => {
      titleReport = {
        title: "",
        layers: [
          { id: "askhuman", state: "done", detail: "saved" },
          { id: "terminal", state: "failed", detail: "rex: no such window" },
          { id: "native", state: "skipped", detail: "the daemon has no channel into this Agent", level: "none" },
        ],
      };
      open({ agentKind: "antigravity" });
      await flushPromises();
      await type(input("sme-title"), "Plan");
      buttonByText("Save and sync").click();
      await flushPromises();
      const rows = Array.from(dialog().querySelectorAll<HTMLElement>(".sme-sync li"));
      expect(rows.map((row) => row.textContent!.trim())).toEqual(["✓AskHumanUpdated", "✕TerminalFailed", "–AntigravityNo write channel"]);
      // The English reason stays available as a tooltip.
      expect(rows[1].getAttribute("title")).toBe("rex: no such window");
    });
  });

  describe("a session of another Mac", () => {
    const remote = { hostId: "mac2", hostName: "Studio" };

    it("names the Mac, and does not ask this Mac whether the title was pinned", async () => {
      vi.mocked(ipc.sessionTitlePinned).mockClear();
      open(remote);
      await flushPromises();
      expect(dialog().textContent).toContain("Claude Code · Fix the cache · Studio");
      expect(vi.mocked(ipc.sessionTitlePinned)).not.toHaveBeenCalled();
      // Whether that Mac pinned the title is not known here: neither claim is made until the person changes it.
      expect(dialog().querySelector(".sme-pin")).toBeNull();
      expect(dialog().querySelector("label[for='sme-title'] em")).toBeNull();
      await type(input("sme-title"), "Release train");
      expect(dialog().querySelector(".sme-pin")!.textContent).toContain("Pinned once saved");
      expect(dialog().querySelector("label[for='sme-title'] em")!.textContent).toBe("Yours");
    });

    it("starts from the copy of that Mac's mark, and has that Mac save the mark", async () => {
      remoteSessionMarks.value = { mac2: { "claude:s1": { glyph: "S", color: "green", label: "Studio", updatedAtMs: 1 } } };
      const wrapper = open(remote);
      await flushPromises();
      expect(input(/Symbol/).value).toBe("S");
      expect(input(/Label/).value).toBe("Studio");
      colorButton("Red").click();
      await flushPromises();
      buttonByText("Save").click();
      await flushPromises();
      expect(edits).toEqual([["claude", "s1", { glyph: "S", color: "red", label: "Studio" }, "mac2"]]);
      expect(wrapper.emitted("close")).toHaveLength(1);
      expect(remoteSessionMarks.value.mac2["claude:s1"].color).toBe("red");
      expect(sessionMarks.value).toEqual({});
    });

    it("has that Mac save the title, and shows how far each place got there", async () => {
      open(remote);
      await flushPromises();
      await type(input("sme-title"), "Release train");
      buttonByText("Save and sync").click();
      await flushPromises();
      expect(titles).toEqual([["claude", "s1", "Release train", "mac2"]]);
      const rows = Array.from(dialog().querySelectorAll<HTMLElement>(".sme-sync li")).map((row) => row.textContent!.trim());
      expect(rows).toEqual(["✓AskHumanUpdated", "✓TerminalUpdated", "…Claude CodeThe Agent shows it later"]);
      // Now the title is the person's own, so it says so.
      expect(dialog().querySelector(".sme-pin")!.textContent).toContain("the Agent’s later naming is skipped");
    });

    it("takes the mark off through that Mac", async () => {
      remoteSessionMarks.value = { mac2: { "claude:s1": { glyph: "S", color: "green", label: "", updatedAtMs: 1 } } };
      open(remote);
      await flushPromises();
      buttonByText("Clear mark").click();
      await flushPromises();
      expect(edits).toEqual([["claude", "s1", null, "mac2"]]);
    });

    it("marks the colours worn on any Mac, but not the session's own, whatever Mac it is on", async () => {
      sessionMarks.value = { "claude:s1": { glyph: "F", color: "blue", label: "", updatedAtMs: 1 } };
      remoteSessionMarks.value = {
        mac2: { "claude:s1": { glyph: "S", color: "green", label: "", updatedAtMs: 1 } },
        mac3: { "cursor:a": { glyph: "B", color: "red", label: "", updatedAtMs: 2 } },
      };
      open(remote);
      await flushPromises();
      expect(colorButton("Blue").classList.contains("used")).toBe(true);
      expect(colorButton("Red").classList.contains("used")).toBe(true);
      expect(colorButton("Green").classList.contains("used")).toBe(false);
    });

    it("shows the refusal of that Mac and stays open", async () => {
      failMark = "That Mac is offline";
      const wrapper = open(remote);
      await flushPromises();
      await type(input(/Symbol/), "x");
      buttonByText("Save").click();
      await flushPromises();
      expect(dialog().querySelector("[role='alert']")!.textContent).toContain("That Mac is offline");
      expect(wrapper.emitted("close")).toBeUndefined();
    });
  });

  it("goes with Esc, and the page behind does not see that key", async () => {
    const behind = vi.fn();
    window.addEventListener("keydown", behind);
    try {
      const wrapper = open();
      await flushPromises();
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      expect(wrapper.emitted("close")).toHaveLength(1);
      expect(behind).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", behind);
    }
  });

  it("is not closed by a press elsewhere, so that typed edits are not thrown away", async () => {
    const wrapper = open();
    await flushPromises();
    document.body.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
    expect(wrapper.emitted("close")).toBeUndefined();
  });

  it("saves with Enter, but not while an input method is still composing", async () => {
    const wrapper = open();
    await flushPromises();
    await type(input(/Symbol/), "z");
    const label = input(/Label/);
    label.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, isComposing: true }));
    await flushPromises();
    expect(edits).toEqual([]);
    label.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await flushPromises();
    expect(edits).toHaveLength(1);
    expect(wrapper.emitted("close")).toHaveLength(1);
  });

  it("speaks the language of the window", async () => {
    open({}, "zh");
    await flushPromises();
    expect(dialog().textContent).toContain("编辑会话");
    expect(dialog().textContent).toContain("跟随 Agent 的命名");
    expect(dialog().querySelector(".smf-color")!.getAttribute("aria-label")).toBe("红");
  });
});
