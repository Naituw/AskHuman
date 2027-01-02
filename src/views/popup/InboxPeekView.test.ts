import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import DeviceIcon from "../../components/DeviceIcon.vue";
import en from "../../i18n/en";
import InboxPeekView from "./InboxPeekView.vue";
import type { PeekRow } from "./inboxWorkspace";
import peekCss from "./InboxPeekView.vue?raw";

const native = vi.hoisted(() => ({
  workspace: vi.fn(),
  globalListen: vi.fn(),
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
}));
vi.mock("./inboxWorkspace", () => ({ workspace: native.workspace }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: native.globalListen,
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({
    listen: async (name: string, fn: (event: { payload: unknown }) => void) => {
      native.handlers.set(name, fn);
      return () => native.handlers.delete(name);
    },
  }),
}));

const row: PeekRow = {
  id: "group", title: "Update", summary: "Choose a branch", summaryClipped: false, kind: "ask",
  noteCount: 0, reportCount: 0, arrived: 1, host: "Studio", session: "Editor", agent: "Codex",
  hostIcon: "macbook", showHost: false, agentKind: "codex",
  badge: "codex", mark: { glyph: "F", color: "blue", label: "Frontend" }, draft: true, unread: true,
};
let view: VueWrapper;
async function emit(name: string, payload?: unknown) {
  native.handlers.get("popup-peek-" + name)!({ payload });
  await nextTick();
}
const state = (phase: string, fields: Partial<PeekRow> = {}) => emit("state", { id: "request", phase, row: { ...row, ...fields } });
const advance = async (ms: number) => { vi.advanceTimersByTime(ms); await nextTick(); };
const ended = () => native.workspace.mock.calls.filter(([action]) => action.kind === "peekEnded");
const fading = () => view.get(".inbox-peek").classes().includes("fading");

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  native.workspace.mockClear();
  native.globalListen.mockClear();
  native.handlers.clear();
  history.replaceState(null, "", "?view=popup-peek&slot=2");
  view = mount(InboxPeekView, { global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
  await flushPromises();
});
afterEach(() => {
  view.unmount();
  history.replaceState(null, "", "/");
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it("keeps the workspace and peek gradient static while the classic unread overlay pulses", async () => {
  await state("caught");
  expect(view.find(".inbox-workspace .inbox-dot.unread").exists()).toBe(true);
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  const rowCss = readFileSync("src/views/popup/inboxRow.css", "utf8");
  const workspaceCss = readFileSync("src/views/popup/workspace.css", "utf8");
  expect(workspaceCss).toMatch(/\.inbox-workspace \.inbox-dot\.unread::after\s*\{\s*content:\s*none/);
  expect(rowCss).toMatch(/\.inbox-dot\.unread::after\s*\{[^}]*#006dff[^}]*animation: inbox-unread-dot 2\.8s/);
  const pulse = rowCss.split("@keyframes inbox-unread-dot")[1].split("@media")[0];
  expect(pulse).not.toContain("background");
  expect(pulse).toMatch(/45%\s*\{\s*opacity:\s*1/);
  expect(pulse).toContain("70%");
  expect(rowCss).toMatch(/@media \(prefers-reduced-motion: reduce\)[^@]*\.inbox-dot\.unread::after\s*\{\s*animation: none/);
});

it("prepares a hairline row, opens an empty socket and catches the unread badge", async () => {
  expect(native.workspace).toHaveBeenCalledWith({ kind: "peekReady", slot: 2 });
  await state("hidden");
  expect(view.get(".inbox-peek").classes()).toContain("hidden");
  const seam = peekCss.match(/\.inbox-peek::after\s*\{([^}]+)\}/)?.[1];
  expect(seam).toContain("inset 0 0 0 var(--hairline) var(--ws-rule)");
  expect(seam).toContain("pointer-events: none");
  expect(seam).toContain("z-index: 4");
  expect(peekCss).not.toMatch(/translate|scale\(|container-type/);
  await state("waiting");
  expect(view.get(".waiting .inbox-avatar").classes()).toContain("arriving");
  expect(view.find(".inbox-dot.unread").exists()).toBe(false);
  expect(view.get(".inbox-session-title").text()).toBe("Editor");
  expect(view.get(".inbox-summary.two-lines").text()).toBe("Choose a branch");
  expect(view.get(".mark-pill").text()).toContain("Frontend");
  await advance(2500);
  expect(ended()).toHaveLength(0);
  await state("caught");
  expect(view.find(".inbox-avatar.arriving").exists()).toBe(false);
  expect(view.get(".inbox-row.flash .brand-badge").attributes("data-size")).toBe("list");
  expect(view.find(".inbox-dot.unread").exists()).toBe(true);
  await advance(1100);
  await state("caught", { kind: "note", noteCount: 3, reportCount: 1 });
  expect(view.findAll(".inbox-tag").map(tag => tag.attributes("data-kind"))).toEqual(["report", "note"]);
  await advance(899);
  expect(fading()).toBe(false);
  await advance(1);
  expect(fading()).toBe(true);
  await advance(399);
  expect(ended()).toHaveLength(0);
  await advance(1);
  expect(ended()).toEqual([[{ kind: "peekEnded", id: "request" }]]);
});

it("matches the sidebar's host icon and localized fallback when the session has no title", async () => {
  await state("waiting", { session: "", agentKind: "claude", agent: "Custom source" });
  expect(view.find(".inbox-row-host").exists()).toBe(false);
  expect(view.get(".inbox-session-title").text()).toBe("Claude Code");
  await state("caught", { showHost: true, session: "", agentKind: null, agent: "Custom source" });
  expect(view.get(".inbox-row-host").text()).toBe("Studio");
  expect(view.getComponent(DeviceIcon).props("icon")).toBe("macbook");
  expect(view.get(".inbox-session-title").text()).toBe("Custom source");
});

it("keeps the socket aligned to a partially scrolled row", async () => {
  await emit("state", { id: "a", phase: "waiting", row, clipTop: 10 });
  expect(view.get<HTMLElement>(".inbox-entry").element.style.top).toBe("-10px");
  await emit("state", { id: "a", phase: "waiting", row, clipTop: 0 });
  expect(view.get<HTMLElement>(".inbox-entry").element.style.top).toBe("0px");
});

it("scopes all peek listeners to the current webview window rather than EventTarget::Any", () => {
  expect(native.globalListen).not.toHaveBeenCalled();
  expect([...native.handlers.keys()].sort()).toEqual([
    "popup-peek-clear",
    "popup-peek-pointer",
    "popup-peek-state",
  ]);
});

it("ignores synthetic WebKit DOM pointerenter events so reused peek windows still dismiss", async () => {
  await state("waiting");
  await view.get(".inbox-peek").trigger("pointerenter");
  expect(view.get(".inbox-peek").classes()).not.toContain("hovered");
  await state("caught");
  await advance(1999);
  expect(fading()).toBe(false);
  await advance(1);
  expect(fading()).toBe(true);
  await advance(400);
  expect(ended()).toEqual([[{ kind: "peekEnded", id: "request" }]]);
});

it("pauses the remaining dwell on AppKit hover and rescues a fading row", async () => {
  const hover = (inside: boolean) => emit("pointer", inside);
  await state("waiting");
  await hover(true);
  await state("caught");
  await advance(3000);
  await hover(false);
  await advance(600);
  await hover(true);
  await advance(2000);
  expect(ended()).toHaveLength(0);
  await hover(false);
  await advance(1399);
  expect(fading()).toBe(false);
  await advance(160);
  expect(fading()).toBe(true);
  await hover(true);
  expect(fading()).toBe(false);
  await advance(2000);
  await hover(false);
  await advance(900);
  expect(fading()).toBe(true);
  await advance(160);
  await hover(true);
  await advance(240);
  expect(ended()).toHaveLength(1);
});

it("resumes with zero delay when hover beats an overdue dwell callback", async () => {
  await state("caught");
  vi.spyOn(performance, "now").mockReturnValueOnce(2100);
  await emit("pointer", true);
  const schedule = vi.spyOn(globalThis, "setTimeout");
  await emit("pointer", false);
  expect(schedule).toHaveBeenCalledWith(expect.any(Function), 0);
  await advance(0);
  expect(fading()).toBe(true);
});

it("clears the timer on dismissal and selects the latest folded representative on click", async () => {
  await state("caught");
  await emit("clear");
  expect(view.find(".inbox-row").exists()).toBe(false);
  await advance(2500);
  await state("caught");
  await state("caught", { id: "replacement", unread: false });
  expect(view.find(".inbox-dot.unread").exists()).toBe(false);
  await view.get(".inbox-row").trigger("click");
  expect(native.workspace).toHaveBeenLastCalledWith({ kind: "select", id: "replacement" });
  await advance(2500);
  expect(ended()).toHaveLength(0);
});
