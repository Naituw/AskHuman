import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { nextTick, shallowRef } from "vue";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n";
import { markdownReady } from "../lib/markdown";
import { openConsoleTarget, openPath } from "../lib/ipc";
import { agentHref } from "../lib/agentRefs";
import type { AgentRefStateEntry, RemoteAgentRef } from "../lib/types";
import { AttachmentPanelKey, type AttachmentPanelContext } from "../views/popup/attachmentPanelContext";
import MarkdownContent from "./MarkdownContent.vue";

const refs = vi.hoisted(() => ({
  states: null as unknown as { value: ReadonlyMap<string, AgentRefStateEntry> },
  release: vi.fn(),
  watch: vi.fn(),
}));

vi.mock("../lib/agentRefStates", async () => {
  const { shallowRef: ref } = await import("vue");
  const actual = await vi.importActual<typeof import("../lib/agentRefStates")>("../lib/agentRefStates");
  refs.states = ref(new Map());
  refs.watch.mockImplementation(() => refs.release);
  return {
    ...actual,
    agentRefStates: refs.states,
    getAgentRefState: (hostId: string | null | undefined, id: string) =>
      refs.states.value.get(actual.agentRefStoreKey(hostId, id)),
    watchAgentRefs: refs.watch,
  };
});

vi.mock("../lib/todoRefStates", async () => {
  const { shallowRef: ref } = await import("vue");
  return { todoRefStates: ref(new Map()), watchTodoRefs: vi.fn(() => () => {}) };
});

vi.mock("../lib/ipc", () => ({
  openPath: vi.fn(async () => {}),
  openConsoleTarget: vi.fn(async () => {}),
  localImageCreateScope: vi.fn(async () => "scope"),
  localImagePrepare: vi.fn(async () => ({ token: "image", width: 320, height: 180 })),
  localImageReleaseScope: vi.fn(async () => {}),
}));

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));

enableAutoUnmount(afterEach);

const SOURCE =
  "Check [Old label](askhuman://agent/antigravity:0195a1b2-3c4d-7e8f) and [Fix test](askhuman://agent/codex:abcd1234).";

function storeKey(hostId: string | null | undefined, id: string): string {
  const normalized = !hostId || hostId.toLowerCase() === "local" ? "local" : hostId.trim();
  return `${normalized}\0${id}`;
}

function stateEntry(
  id: string,
  state: AgentRefStateEntry["state"],
  overrides: Partial<AgentRefStateEntry> = {},
): AgentRefStateEntry {
  const kind = id.split(":", 1)[0] as AgentRefStateEntry["agentKind"];
  return {
    id,
    resolvedId: state === "gone" ? null : `${id}-full-id`,
    agentKind: kind,
    title: null,
    state,
    ambiguous: false,
    ...overrides,
  };
}

function panel(extra: Record<string, unknown> = {}): AttachmentPanelContext {
  return {
    activateTodo: vi.fn(),
    activeTodoId: shallowRef<string | null>(null),
    activateLink: vi.fn(),
    showLinkMenu: vi.fn(),
    activeLinkPaths: shallowRef<ReadonlySet<string>>(new Set()),
    ...extra,
  } as unknown as AttachmentPanelContext;
}

async function render(
  source: string,
  opts: { context?: AttachmentPanelContext; remote?: boolean; hostId?: string | null } = {},
) {
  const wrapper = mount(MarkdownContent, {
    props: {
      source,
      remote: opts.remote ?? false,
      hostId: opts.hostId ?? null,
    },
    global: {
      plugins: [i18n],
      provide: opts.context ? { [AttachmentPanelKey as symbol]: opts.context } : {},
    },
    attachTo: document.body,
  });
  await flushPromises();
  return wrapper;
}

describe("MarkdownContent inline agent session references", () => {
  beforeAll(() => markdownReady);

  beforeEach(() => {
    vi.mocked(openPath).mockClear();
    vi.mocked(openConsoleTarget).mockClear();
    refs.release.mockClear();
    refs.watch.mockClear();
    refs.states.value = new Map();
    i18n.global.locale.value = "en";
  });

  it("renders agent-ref chips with kind logo vars, watches live states, and keeps decoration out of DOM text", async () => {
    const wrapper = await render(SOURCE);
    const chips = wrapper.findAll("a.md-agent-ref");
    expect(chips).toHaveLength(2);
    expect(chips.map((c) => c.attributes("data-agent-ref"))).toEqual([
      "antigravity:0195a1b2-3c4d-7e8f",
      "codex:abcd1234",
    ]);
    expect(chips.map((c) => c.attributes("data-agent-kind"))).toEqual(["antigravity", "codex"]);
    expect(chips[0].text()).toBe("Old label");
    expect(chips[0].attributes("data-agent-author-label")).toBe("Old label");
    // All 7 brand logo CSS variables are published onto :root.
    for (const kind of ["claude", "codex", "cursor", "grok", "pi", "antigravity", "dsh"]) {
      expect(document.documentElement.style.getPropertyValue(`--agent-logo-${kind}`)).toContain(
        'url("data:image/svg+xml,',
      );
    }
    expect(refs.watch).toHaveBeenLastCalledWith(
      ["antigravity:0195a1b2-3c4d-7e8f", "codex:abcd1234"],
      null,
    );
  });

  it("updates displayed text to live latest session title and reverts cleanly if title clears or becomes ambiguous", async () => {
    const wrapper = await render(SOURCE);
    const [first, second] = wrapper.findAll("a.md-agent-ref");

    refs.states.value = new Map([
      [
        storeKey(null, "antigravity:0195a1b2-3c4d-7e8f"),
        stateEntry("antigravity:0195a1b2-3c4d-7e8f", "working", {
          resolvedId: "antigravity:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
          title: "Fix iOS tree lines",
        }),
      ],
      [
        storeKey(null, "codex:abcd1234"),
        stateEntry("codex:abcd1234", "ended", {
          resolvedId: "codex:abcd1234-full",
          title: "Run smoke tests",
        }),
      ],
    ]);
    await nextTick();
    await flushPromises();

    expect(first.text()).toBe("Fix iOS tree lines");
    expect(first.attributes("data-agent-state")).toBe("working");
    expect(first.attributes("title")).toBe("Antigravity · Working");
    expect(first.attributes("href")).toBe(agentHref("antigravity", "0195a1b2-3c4d-7e8f"));
    expect(first.classes()).not.toContain("is-unavailable");

    // Ended session shows live title, muted state, and remains clickable!
    expect(second.text()).toBe("Run smoke tests");
    expect(second.attributes("data-agent-state")).toBe("ended");
    expect(second.attributes("title")).toBe("Codex · Ended");
    expect(second.attributes("href")).toBe(agentHref("codex", "abcd1234"));
    expect(second.classes()).not.toContain("is-unavailable");

    // If title clears, chip reverts to preserved author label.
    refs.states.value = new Map([
      [
        storeKey(null, "antigravity:0195a1b2-3c4d-7e8f"),
        stateEntry("antigravity:0195a1b2-3c4d-7e8f", "idle", {
          resolvedId: "antigravity:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
          title: null,
        }),
      ],
      [
        storeKey(null, "codex:abcd1234"),
        stateEntry("codex:abcd1234", "gone", {
          resolvedId: null,
          title: "Should not display when ambiguous",
          ambiguous: true,
        }),
      ],
    ]);
    await flushPromises();

    expect(first.text()).toBe("Old label");
    expect(first.attributes("data-agent-state")).toBe("idle");
    expect(second.text()).toBe("Fix test");
    expect(second.attributes("data-agent-state")).toBe("gone");
    expect(second.attributes("data-agent-ambiguous")).toBe("");
    expect(second.classes()).toContain("is-ambiguous");
    expect(second.classes()).toContain("is-unavailable");
    expect(second.attributes("href")).toBeUndefined();
    expect(second.attributes("title")).toBe("Matches multiple sessions — provide a longer prefix");
  });

  it("falls back to short ID when both live title and author label are empty", async () => {
    const wrapper = await render("See [](askhuman://agent/claude:a1b2c3d4) now.");
    const chip = wrapper.get("a.md-agent-ref");
    expect(chip.text()).toBe("a1b2c3d4");
  });

  it("localizes tooltips in Chinese and English reactively", async () => {
    refs.states.value = new Map([
      [
        storeKey(null, "antigravity:0195a1b2-3c4d-7e8f"),
        stateEntry("antigravity:0195a1b2-3c4d-7e8f", "working", { title: "修复树形视图" }),
      ],
      [
        storeKey(null, "codex:abcd1234"),
        stateEntry("codex:abcd1234", "gone", { ambiguous: true }),
      ],
    ]);
    i18n.global.locale.value = "zh";
    const wrapper = await render(SOURCE);
    const [first, second] = wrapper.findAll("a.md-agent-ref");
    expect(first.attributes("title")).toBe("Antigravity · 工作中");
    expect(second.attributes("title")).toBe("匹配到多个会话，请提供更长前缀");

    i18n.global.locale.value = "en";
    await flushPromises();
    expect(first.attributes("title")).toBe("Antigravity · Working");
    expect(second.attributes("title")).toBe("Matches multiple sessions — provide a longer prefix");
  });

  it("opens Agents Console with bare sessionId on click for active and ended chips, and never invokes openPath", async () => {
    refs.states.value = new Map([
      [
        storeKey(null, "antigravity:0195a1b2-3c4d-7e8f"),
        stateEntry("antigravity:0195a1b2-3c4d-7e8f", "waiting", {
          resolvedId: "antigravity:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
          title: "Waiting session",
        }),
      ],
      [
        storeKey(null, "codex:abcd1234"),
        stateEntry("codex:abcd1234", "ended", {
          resolvedId: "codex:ns:sess:42",
          title: "Ended session",
        }),
      ],
    ]);
    const wrapper = await render(SOURCE);
    const [waiting, ended] = wrapper.findAll("a.md-agent-ref");

    const click1 = new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 });
    waiting.element.dispatchEvent(click1);
    expect(click1.defaultPrevented).toBe(true);
    expect(openConsoleTarget).toHaveBeenCalledExactlyOnceWith(
      null,
      "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
    );
    expect(openPath).not.toHaveBeenCalled();

    // Double-click ignores the second click of the same gesture.
    waiting.element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 2 }));
    expect(openConsoleTarget).toHaveBeenCalledTimes(1);

    // Ended session remains clickable and preserves colons inside the bare sessionId.
    ended.element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
    expect(openConsoleTarget).toHaveBeenLastCalledWith(null, "ns:sess:42");
    expect(openPath).not.toHaveBeenCalled();
  });

  it("blocks clicks on gone and ambiguous chips and still never delegates to openPath", async () => {
    refs.states.value = new Map([
      [
        storeKey(null, "antigravity:0195a1b2-3c4d-7e8f"),
        stateEntry("antigravity:0195a1b2-3c4d-7e8f", "gone", {
          resolvedId: "antigravity:evicted-full",
          title: "Evicted historical title",
        }),
      ],
      [
        storeKey(null, "codex:abcd1234"),
        stateEntry("codex:abcd1234", "gone", { ambiguous: true }),
      ],
    ]);
    const wrapper = await render(SOURCE);
    const [gone, ambiguous] = wrapper.findAll("a.md-agent-ref");

    // Evicted historical session shows its known title while staying non-clickable.
    expect(gone.text()).toBe("Evicted historical title");
    expect(gone.classes()).toContain("is-unavailable");
    expect(gone.attributes("href")).toBeUndefined();

    for (const chip of [gone, ambiguous]) {
      const click = new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 });
      chip.element.dispatchEvent(click);
      expect(click.defaultPrevented).toBe(true);
    }
    expect(openConsoleTarget).not.toHaveBeenCalled();
    expect(openPath).not.toHaveBeenCalled();
  });

  it("merges live agentRefStates over remote Mac Multiplex pinned refs and opens target host in Agents Console", async () => {
    const pinnedWorking: RemoteAgentRef = {
      kind: "agent",
      id: "antigravity:0195a1b2-3c4d-7e8f",
      state: "working",
      resolvedId: "antigravity:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
      agentKind: "antigravity",
      title: "Origin pinned title",
    };
    const pinnedEvicted: RemoteAgentRef = {
      kind: "agent",
      id: "codex:abcd1234",
      state: "gone",
      resolvedId: "codex:abcd1234-old",
      agentKind: "codex",
      title: "Historical origin title",
    };
    const remoteAgentRefs = shallowRef<ReadonlyMap<string, RemoteAgentRef>>(
      new Map([
        [pinnedWorking.id, pinnedWorking],
        [pinnedEvicted.id, pinnedEvicted],
      ]),
    );
    const ctx = panel({
      remote: shallowRef(true),
      remoteHostId: shallowRef("mac-studio"),
      remoteAgentRefs,
    });

    // Live returns gone for both (e.g. peer briefly offline): falls back to pinned remote sidecar!
    refs.states.value = new Map([
      [storeKey("mac-studio", pinnedWorking.resolvedId!), stateEntry(pinnedWorking.resolvedId!, "gone")],
      [storeKey("mac-studio", pinnedEvicted.resolvedId!), stateEntry(pinnedEvicted.resolvedId!, "gone")],
    ]);
    const wrapper = await render(SOURCE, { context: ctx });
    expect(refs.watch).toHaveBeenLastCalledWith(
      [pinnedWorking.resolvedId, pinnedEvicted.resolvedId],
      "mac-studio",
    );

    const [first, second] = wrapper.findAll("a.md-agent-ref");
    expect(first.text()).toBe("Origin pinned title");
    expect(first.attributes("data-agent-state")).toBe("working");
    expect(first.attributes("href")).toBe(agentHref("antigravity", "0195a1b2-3c4d-7e8f"));
    expect(second.text()).toBe("Historical origin title");
    expect(second.classes()).toContain("is-unavailable");

    // Clicking remote chip targets the origin hostId!
    first.element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
    expect(openConsoleTarget).toHaveBeenCalledExactlyOnceWith(
      "mac-studio",
      "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
    );

    // When live updates with fresher state & renamed title, live takes precedence over pinned sidecar.
    refs.states.value = new Map([
      [
        storeKey("mac-studio", pinnedWorking.resolvedId!),
        stateEntry(pinnedWorking.resolvedId!, "waiting", {
          resolvedId: pinnedWorking.resolvedId!,
          title: "Live renamed on studio",
        }),
      ],
    ]);
    await flushPromises();
    expect(first.text()).toBe("Live renamed on studio");
    expect(first.attributes("data-agent-state")).toBe("waiting");
    expect(first.attributes("title")).toBe("Antigravity · Waiting for your reply");
  });

  it("releases agent ref watch on unmount", async () => {
    const wrapper = await render(SOURCE);
    refs.release.mockClear();
    wrapper.unmount();
    expect(refs.release).toHaveBeenCalledTimes(1);
  });

  it("emits markdown-content-updated when async live title changes, and preserves marks on state-only updates", async () => {
    const wrapper = await render(SOURCE);
    const onUpdated = vi.fn();
    wrapper.element.addEventListener("markdown-content-updated", onUpdated);

    // 1) Async live title arrives -> text changes -> dispatches markdown-content-updated.
    refs.states.value = new Map([
      [
        storeKey(null, "antigravity:0195a1b2-3c4d-7e8f"),
        stateEntry("antigravity:0195a1b2-3c4d-7e8f", "working", {
          resolvedId: "antigravity:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
          title: "Live title v1",
        }),
      ],
    ]);
    await flushPromises();
    expect(onUpdated).toHaveBeenCalledTimes(1);

    // Simulate an active Find highlight inside the chip while text remains "Live title v1".
    const first = wrapper.findAll("a.md-agent-ref")[0];
    first.element.innerHTML = '<mark class="popup-find-hit">Live</mark> title v1';

    // 2) Only state/tooltip changes while displayed text is unchanged -> no event & <mark> stays intact!
    refs.states.value = new Map([
      [
        storeKey(null, "antigravity:0195a1b2-3c4d-7e8f"),
        stateEntry("antigravity:0195a1b2-3c4d-7e8f", "waiting", {
          resolvedId: "antigravity:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
          title: "Live title v1",
        }),
      ],
    ]);
    await flushPromises();
    expect(onUpdated).toHaveBeenCalledTimes(1);
    expect(first.element.querySelector("mark.popup-find-hit")?.textContent).toBe("Live");
    expect(first.attributes("data-agent-state")).toBe("waiting");

    // 3) Live title renames -> text changes again -> dispatches markdown-content-updated!
    refs.states.value = new Map([
      [
        storeKey(null, "antigravity:0195a1b2-3c4d-7e8f"),
        stateEntry("antigravity:0195a1b2-3c4d-7e8f", "waiting", {
          resolvedId: "antigravity:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
          title: "Live title v2",
        }),
      ],
    ]);
    await flushPromises();
    expect(onUpdated).toHaveBeenCalledTimes(2);
    expect(first.text()).toBe("Live title v2");
  });

  it("normalizes mixed-case pinned resolvedId when watching and looking up remote agent refs", async () => {
    const pinnedMixedCase: RemoteAgentRef = {
      kind: "agent",
      id: "codex:abcd1234",
      state: "working",
      resolvedId: "Codex:AbCd1234-Full",
      agentKind: "codex",
      title: "Pinned title",
    };
    const ctx = panel({
      remote: shallowRef(true),
      remoteHostId: shallowRef("mac-studio"),
      remoteAgentRefs: shallowRef<ReadonlyMap<string, RemoteAgentRef>>(
        new Map([[pinnedMixedCase.id, pinnedMixedCase]]),
      ),
    });
    refs.states.value = new Map([
      [
        storeKey("mac-studio", "codex:AbCd1234-Full"),
        stateEntry("codex:AbCd1234-Full", "waiting", {
          resolvedId: "codex:AbCd1234-Full",
          title: "Normalized live hit",
        }),
      ],
    ]);

    const wrapper = await render("See [Worker](askhuman://agent/codex:abcd1234).", { context: ctx });
    expect(refs.watch).toHaveBeenLastCalledWith(["codex:AbCd1234-Full"], "mac-studio");
    const chip = wrapper.get("a.md-agent-ref");
    expect(chip.text()).toBe("Normalized live hit");
    expect(chip.attributes("data-agent-state")).toBe("waiting");
  });
});
