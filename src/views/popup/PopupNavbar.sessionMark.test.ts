// The mark of the page's session in the title strip of the persistent popup, and the way from the session card to its editor
// (docs/specs/session-marks.md §6).
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { ref, type Ref } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { remoteSessionMarks, resetSessionMarksForTest, sessionMarks } from "../../lib/sessionMarkStore";
import type { StoredSessionMark } from "../../lib/sessionMarks";

/** What the store file holds: the navbar reads it when it starts, so what a test seeds must be there to be read. */
let stored: Record<string, StoredSessionMark> = {};
let storedRemote: Record<string, Record<string, StoredSessionMark>> = {};
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  popupSetSessionTitle: vi.fn(async () => undefined),
  popupAgentInfo: vi.fn(async () => null),
  sessionTitleTimeline: vi.fn(async () => []),
  sessionMarksLoad: vi.fn(async () => stored),
  sessionMarksRemoteLoad: vi.fn(async () => storedRemote),
  sessionTitlePinned: vi.fn(async () => false),
}));
vi.mock("../../lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/platform")>()),
  isMac: false,
}));
import PopupNavbar from "./PopupNavbar.vue";
import { PopupCtxKey, type PopupContext } from "./context";
import { workspaceKey } from "./inboxWorkspace";

interface Page {
  agentKind: string | null;
  agentSessionId: string | null;
  title: string;
  /** The name of the Mac the page's session is on, when it is not this one. */
  remote: string | null;
  /** That Mac's id: a remote page that does not carry it cannot be marked, since no Mac can be asked. */
  remoteHostId: string | null;
}

describe("the mark of the page's session in the navbar", () => {
  const wrappers: VueWrapper[] = [];
  beforeEach(() => {
    stored = {};
    storedRemote = {};
    resetSessionMarksForTest();
  });
  afterEach(() => {
    wrappers.splice(0).forEach((wrapper) => wrapper.unmount());
    document.body.innerHTML = "";
  });
  const seed = (marks: Record<string, StoredSessionMark>) => {
    stored = marks;
    sessionMarks.value = marks;
  };
  /** What another Mac sent: the file holds it too, for the read the navbar makes when it starts. */
  const seedRemote = (marks: Record<string, Record<string, StoredSessionMark>>) => {
    storedRemote = marks;
    remoteSessionMarks.value = marks;
  };
  const frontend: StoredSessionMark = { glyph: "F", color: "blue", label: "前端", updatedAtMs: 1 };

  function navbar(page: Partial<Page> = {}): { wrapper: VueWrapper; context: Record<string, Ref<unknown>> } {
    const { agentKind = "claude", agentSessionId = "s1", title = "Fix the cache", remote = null, remoteHostId = null } = page;
    const context = {
      request: ref(null),
      isRemote: ref(remote !== null),
      remoteHostName: ref(remote),
      remoteHostId: ref(remoteHostId),
      agentKind: ref(agentKind),
      agentLabel: ref("Claude Code"),
      agentSessionId: ref(agentSessionId),
      agentSessionTitle: ref(title),
      popupRequestId: ref("req-1"),
      popupActive: ref(true),
    };
    const wrapper = mount(PopupNavbar, {
      attachTo: document.body,
      props: { grouped: false },
      global: {
        plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
        provide: { [PopupCtxKey as symbol]: context as unknown as PopupContext, [workspaceKey as symbol]: ref(true) },
        stubs: { transition: false },
      },
    });
    wrappers.push(wrapper);
    return { wrapper, context };
  }

  it("draws the chip on the avatar of the session chip and the label after the title", () => {
    seed({ "claude:s1": frontend });
    const { wrapper } = navbar();
    const chip = wrapper.get(".workspace-session");
    expect(chip.get(".session-mark-chip").text()).toBe("F\uFE0E");
    const title = chip.get("strong");
    expect(title.text()).toBe("Fix the cache");
    expect(title.element.nextElementSibling!.classList.contains("mark-pill")).toBe(true);
    expect(title.element.nextElementSibling!.textContent).toBe("前端");
  });

  it("draws nothing for an unmarked session, for one of another Mac that sent no mark, or for one without an id", () => {
    seed({ "claude:s1": frontend });
    for (const page of [{ agentSessionId: "other" }, { remote: "Studio" }, { remote: "Studio", remoteHostId: "mac2" }, { agentSessionId: null }, { agentKind: null }] as Array<Partial<Page>>) {
      const { wrapper } = navbar(page);
      expect(wrapper.find(".workspace-session .session-mark-chip").exists(), JSON.stringify(page)).toBe(false);
      expect(wrapper.find(".workspace-session .mark-pill").exists(), JSON.stringify(page)).toBe(false);
    }
  });

  it("follows a mark put on the session while the page is open", async () => {
    const { wrapper } = navbar();
    await flushPromises();
    expect(wrapper.find(".workspace-session .session-mark-chip").exists()).toBe(false);
    seed({ "claude:s1": frontend });
    await flushPromises();
    expect(wrapper.find(".workspace-session .session-mark-chip").exists()).toBe(true);
  });

  it("opens the editor from the session card, where the card was, with the title the page shows", async () => {
    seed({ "claude:s1": frontend });
    const { wrapper } = navbar();
    await wrapper.get(".workspace-session").trigger("click");
    await flushPromises();
    const edit = document.body.querySelector<HTMLButtonElement>(".workspace-source-edit");
    expect(edit).not.toBeNull();
    edit!.click();
    await flushPromises();
    // The card gives way to the editor.
    expect(document.body.querySelector(".workspace-source-edit")).toBeNull();
    const editor = document.body.querySelector<HTMLElement>("[data-testid='session-mark-editor']");
    expect(editor).not.toBeNull();
    expect(editor!.querySelector<HTMLInputElement>("#sme-title")!.value).toBe("Fix the cache");
    // The mark the session already has is what the editor starts from.
    const fields = Array.from(editor!.querySelectorAll<HTMLInputElement>("input"));
    expect(fields.find((field) => /Label/.test(field.getAttribute("aria-label") ?? ""))!.value).toBe("前端");
    expect(fields.find((field) => /Symbol/.test(field.getAttribute("aria-label") ?? ""))!.value).toBe("F");
  });

  it("gives a session of another Mac whose id the page does not carry a card without the edit button", async () => {
    const { wrapper } = navbar({ remote: "Studio" });
    await wrapper.get(".workspace-session").trigger("click");
    await flushPromises();
    expect(document.body.querySelector(".workspace-source-close")).not.toBeNull();
    expect(document.body.querySelector(".workspace-source-edit")).toBeNull();
  });

  describe("a session of another Mac", () => {
    const studio = { remote: "Studio", remoteHostId: "mac2" };

    it("wears the mark that Mac sent, not this Mac's mark of the same id", () => {
      seed({ "claude:s1": frontend });
      seedRemote({ mac2: { "claude:s1": { glyph: "S", color: "green", label: "Studio", updatedAtMs: 2 } } });
      const { wrapper } = navbar(studio);
      const chip = wrapper.get(".workspace-session");
      expect(chip.get(".session-mark-chip").text()).toBe("S\uFE0E");
      expect(chip.get(".mark-pill").text()).toBe("Studio");
    });

    it("opens the editor from the card for that Mac's session, naming the Mac", async () => {
      seedRemote({ mac2: { "claude:s1": { glyph: "S", color: "green", label: "Studio", updatedAtMs: 2 } } });
      const { wrapper } = navbar(studio);
      await wrapper.get(".workspace-session").trigger("click");
      await flushPromises();
      const edit = document.body.querySelector<HTMLButtonElement>(".workspace-source-edit");
      expect(edit).not.toBeNull();
      edit!.click();
      await flushPromises();
      const editor = document.body.querySelector<HTMLElement>("[data-testid='session-mark-editor']");
      expect(editor).not.toBeNull();
      expect(editor!.textContent).toContain("Studio");
      const fields = Array.from(editor!.querySelectorAll<HTMLInputElement>("input"));
      expect(fields.find((field) => /Symbol/.test(field.getAttribute("aria-label") ?? ""))!.value).toBe("S");
    });
  });
});
