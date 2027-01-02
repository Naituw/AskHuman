// @vitest-environment node
// The settings search index: what it lists for each window (language, platform, limits, what an Agent
// supports), and that every element it points at is really on the page it names, so a hit never lands
// on nothing.
import { describe, expect, it } from "vitest";
import { i18n } from "../../i18n";
import type { AgentId } from "../../lib/types";
import {
  AGENT_IDS,
  DEFAULT_LIMITS,
  IM_CHANNEL_IDS,
  PAGES,
  routeAddress,
  type NavLimits,
} from "./nav";
import { buildSearchIndex, matchesQuery, type AgentSearchFacts, type SearchEntry } from "./searchIndex";

// The page and component sources, to see that an element the index names exists in them.
const sources = import.meta.glob<string>(["./*.vue", "./pages/*.vue", "./shell/*.vue"], {
  query: "?raw",
  import: "default",
  eager: true,
});
const allSource = Object.values(sources).join("\n");

const ALL_FACTS: AgentSearchFacts = { stop: true, askQuestion: true, permission: true, delegated: true };

function build(
  locale: "en" | "zh" = "en",
  options: {
    limits?: Partial<NavLimits>;
    isMac?: boolean;
    newWindowDesign?: boolean;
    facts?: (agent: AgentId) => AgentSearchFacts | null;
  } = {},
): SearchEntry[] {
  i18n.global.locale.value = locale;
  return buildSearchIndex({
    t: (key, params) => i18n.global.t(key, params ?? {}),
    limits: { ...DEFAULT_LIMITS, ...options.limits },
    isMac: options.isMac ?? true,
    newWindowDesign: options.newWindowDesign ?? true,
    agentFacts: options.facts ?? (() => ALL_FACTS),
  });
}

function find(entries: SearchEntry[], query: string): SearchEntry[] {
  return entries.filter((entry) => matchesQuery(entry, query));
}

describe("the elements the index points at", () => {
  /**
   * Whether a page source sets this id: as an attribute, as a string a component picks its id from, or
   * in a template literal with the Agent / channel id last.
   */
  function onSomePage(element: string): boolean {
    if ([`id="${element}"`, `"${element}"`, `'${element}'`].some((needle) => allSource.includes(needle))) return true;
    const suffix = [...AGENT_IDS, ...IM_CHANNEL_IDS].find((id) => element.endsWith(`-${id}`));
    if (!suffix) return false;
    const prefix = element.slice(0, -suffix.length);
    return allSource.includes(`${prefix}\${`);
  }

  it.each(["en", "zh"] as const)("are all on a page of the window (%s, on a Mac)", (locale) => {
    const missing = build(locale)
      .filter((entry) => entry.element && !onSomePage(entry.element))
      .map((entry) => `${routeAddress(entry.route)}#${entry.element}`);
    expect(missing).toEqual([]);
  });

  it("are all on a page of the window on other platforms too", () => {
    const missing = build("en", { isMac: false })
      .filter((entry) => entry.element && !onSomePage(entry.element))
      .map((entry) => `${routeAddress(entry.route)}#${entry.element}`);
    expect(missing).toEqual([]);
  });
});

describe("the places", () => {
  it("lists every page by its name, opened at the top", () => {
    const places = build()
      .filter((entry) => entry.element === "")
      .map((entry) => routeAddress(entry.route));
    for (const page of PAGES) expect(places, page).toContain(page);
    for (const id of AGENT_IDS) expect(places, id).toContain(`agents/${id}`);
    expect(places).toContain("agents/behavior");
    expect(places).toContain("remote/tasks");
  });

  it("lets every sub-page be found, by its name or by its first group", () => {
    const entries = build();
    for (const address of ["remote/ios", ...IM_CHANNEL_IDS.map((id) => `remote/${id}`)]) {
      expect(
        entries.some((entry) => routeAddress(entry.route) === address),
        address,
      ).toBe(true);
    }
  });

  it("leaves out the Agents pages when this window has none, and the Agent tasks page when it cannot start any", () => {
    const readOnly = build("en", { limits: { everydayIntegrationsReadOnly: true } });
    expect(readOnly.some((entry) => entry.route.page === "agents")).toBe(false);
    // Other pages stay searchable.
    expect(find(readOnly, "sound").some((entry) => entry.route.page === "popup")).toBe(true);

    const noTasks = build("en", { limits: { supportsAgentTasks: false } });
    expect(noTasks.some((entry) => routeAddress(entry.route) === "remote/tasks")).toBe(false);
  });

  it("lists the Mac-only settings only on a Mac", () => {
    for (const element of ["speech", "window-effect", "appear-animation", "away-welcome-back"]) {
      expect(build("en", { isMac: true, newWindowDesign: false }).some((entry) => entry.element === element), `${element} on a Mac`).toBe(true);
      expect(build("en", { isMac: false, newWindowDesign: false }).some((entry) => entry.element === element), `${element} elsewhere`).toBe(false);
    }
  });

  it("only advertises the terminal picker on macOS, while keeping the terminal test searchable", () => {
    const elsewhere = build("en", { isMac: false });
    for (const query of ["Terminal.app", "Rex"]) {
      expect(find(build(), query).some((entry) => entry.element === "task-terminal")).toBe(true);
      expect(find(elsewhere, query).some((entry) => entry.element === "task-terminal")).toBe(false);
    }
    expect(find(elsewhere, "Test terminal").some((entry) => entry.element === "task-terminal")).toBe(true);
  });
});

describe("what an Agent's page offers", () => {
  it.each([
    ["en", "Behavior", "Alert me to notes like questions"],
    ["zh", "行为", "像提问一样提醒留言"],
  ] as const)("finds the shared settings only under Agents › Behavior in %s", (locale, title, alert) => {
    const entries = build(locale);
    const route = { page: "agents", child: "behavior" };
    expect(entries).toContainEqual(expect.objectContaining({ route, element: "", title, extra: ["Agent"] }));
    for (const element of [
      "collaboration-default",
      "agent-notes",
      "session-title",
      "session-title-enabled",
      "session-title-terminal",
      "session-title-native",
      "session-title-history",
      "agent-collaboration",
      "agent-collaboration-autoclose",
    ]) {
      expect(entries.filter((entry) => entry.element === element)).toEqual([
        expect.objectContaining({ route, crumb: `Agents › ${title}` }),
      ]);
    }
    expect(find(entries, alert)).toContainEqual(expect.objectContaining({ route, element: "agent-notes" }));
  });

  it("finds the Pi and Antigravity pages by name", () => {
    const entries = build();
    expect(entries).toContainEqual(
      expect.objectContaining({ route: { page: "agents", child: "pi" }, element: "", title: "Pi", extra: ["Agent"] }),
    );
    expect(entries).toContainEqual(
      expect.objectContaining({
        route: { page: "agents", child: "antigravity" },
        element: "",
        title: "Antigravity",
        extra: ["Agent"],
      }),
    );
  });

  it("lists the rows of an integrated Agent only while its integration is there", () => {
    const withIntegration = build("en", { facts: (agent) => (agent === "codex" ? ALL_FACTS : null) });
    // (The on-demand delivery switch also mentions lifecycle tracking, but it lives on another page.)
    expect(
      find(withIntegration, "lifecycle tracking")
        .filter((entry) => entry.route.page === "agents")
        .map((entry) => entry.element),
    ).toEqual(["lifecycle-codex"]);
    expect(withIntegration.some((entry) => entry.element === "collaboration-codex")).toBe(true);
    expect(withIntegration.some((entry) => entry.element === "collaboration-claude")).toBe(false);
    // The mode switch is on every Agent's page.
    expect(withIntegration.some((entry) => entry.element === "integration-claude")).toBe(true);
  });

  it("lists a row an Agent does not support nowhere", () => {
    const entries = build("en", {
      facts: () => ({ stop: false, askQuestion: false, permission: false, delegated: false }),
    });
    for (const row of ["stop", "ask-question", "permission", "delegated"]) {
      expect(
        entries.some((entry) => AGENT_IDS.some((id) => entry.element === `${row}-${id}`)),
        row,
      ).toBe(false);
    }
    expect(entries.some((entry) => entry.element === "lifecycle-claude")).toBe(true);
  });
});

describe("wording", () => {
  it.each(["zh", "en"] as const)("finds the child auto-close row under Agents › Behavior in %s", locale => {
    const entries = build(locale);
    for (const query of ["auto-close", "自动关闭"]) {
      expect(find(entries, query)).toContainEqual(expect.objectContaining({
        route: { page: "agents", child: "behavior" }, element: "agent-collaboration-autoclose",
      }));
    }
  });

  it("lists Todo storage under General › Todo Sync only when supported", () => {
    const mac = build("en", { isMac: true });
    expect(mac).toContainEqual(expect.objectContaining({
      route: { page: "general", child: "todo-sync" }, element: "todo-sync-card",
    }));
    const nonMac = build("en", { isMac: false });
    expect(nonMac.some((entry) => routeAddress(entry.route) === "general/todo-sync")).toBe(false);
    const dev = build("en", { isMac: true, limits: { everydayIntegrationsReadOnly: true } });
    expect(dev.some((entry) => routeAddress(entry.route) === "general/todo-sync")).toBe(false);
  });

  it.each(["zh", "en"] as const)("finds the window design without Labs in %s", (locale) => {
    const entries = build(locale);
    const inbox = entries.filter(entry => entry.element === "persistent-inbox");
    expect(inbox).toHaveLength(1);
    expect(inbox[0].route).toEqual({ page: "popup", child: "" });
    for (const query of [
      "窗口设计", "使用新窗口设计", "新窗口设计", "常驻", "经典弹窗", "提醒小窗", "自动展开", "系统通知",
      "window design", "use new window design", "new window design", "persistent inbox", "classic popup", "reminder", "notifications",
    ]) {
      expect(find(entries, query), query).toContain(inbox[0]);
    }
  });

  it("takes searches for hidden Classic controls to the design switch", () => {
    const entries = build();
    for (const query of ["Always on top", "Appear animation"]) {
      expect(find(entries, query).map(entry => entry.element)).toEqual(["persistent-inbox"]);
    }
  });

  it.each([
    ["zh", "窗口置顶", ["提问窗口模式", "独立窗口", "合并窗口"]],
    ["en", "Always on top", ["Question window mode", "window mode"]],
  ] as const)("finds the visible Question window row and omits the retired window mode in %s", (locale, title, retired) => {
    const entries = build(locale, { newWindowDesign: false });
    expect(find(entries, title)).toContainEqual(
      expect.objectContaining({ route: { page: "popup", child: "" }, element: "always-on-top", title }),
    );
    for (const query of retired) expect(find(entries, query), query).toEqual([]);
  });

  it.each([
    ["en", ["broker host", "keep this device", "linked devices", "interconnect", "invite", "pause"]],
    ["zh", ["保持本机", "关联设备", "发送测试问题", "多设备", "互联", "邀请", "暂停"]],
  ] as const)("finds the multi-device page by what people call it, in %s", (locale, queries) => {
    const entries = build(locale);
    for (const query of queries) {
      expect(
        find(entries, query).some((entry) => routeAddress(entry.route) === "remote/ios"),
        query,
      ).toBe(true);
    }
    for (const query of ["iPhone", "Android", "Mac", "Multi-Mac"]) {
      const page = find(entries, query).find((entry) => entry.element === "channel-ios");
      expect(page?.title, query).toBe(locale === "en" ? "Multi-Device Interconnect" : "多设备互联");
    }
  });

  it.each([
    ["en", "wizard", "Setup wizard"],
    ["zh", "向导", "设置向导"],
  ] as const)("finds the setup wizard on the overview in %s", (locale, query, title) => {
    expect(find(build(locale), query)).toContainEqual(
      expect.objectContaining({ route: { page: "overview", child: "" }, element: "setup-wizard", title }),
    );
  });

  it("finds a channel by what its form asks for", () => {
    const entries = build("en");
    expect(find(entries, "bot token").some((entry) => routeAddress(entry.route) === "remote/telegram")).toBe(true);
    expect(find(entries, "app secret").some((entry) => routeAddress(entry.route) === "remote/feishu")).toBe(true);
  });

  it.each([
    ["en", ["background service", "on demand", "always running", "daemon", "keepalive"]],
    ["zh", ["后台服务", "按需启动", "常驻", "守护进程", "保活"]],
  ] as const)("finds the background service by its name and by the older names for it, in %s", (locale, queries) => {
    const entries = build(locale);
    for (const query of queries) {
      expect(find(entries, query), query).toContainEqual(
        expect.objectContaining({ route: { page: "general", child: "" }, element: "daemon-lifecycle" }),
      );
    }
  });

  it.each([
    ["en", "window behavior", "popup-behavior"],
    ["en", "pre-warm", "prewarm"],
    ["en", "popup", "popup-behavior"],
    ["en", "popup", "prewarm"],
    ["zh", "窗口行为", "popup-behavior"],
    ["zh", "窗口预热", "prewarm"],
    ["zh", "弹窗", "popup-behavior"],
    ["zh", "弹窗", "prewarm"],
  ] as const)("finds the question window's behaviour rows by name and as a popup, in %s: %s", (locale, query, element) => {
    expect(find(build(locale), query)).toContainEqual(
      expect.objectContaining({ route: { page: "popup", child: "" }, element }),
    );
  });

  it.each([
    ["en", ["open test window", "test window", "test popup"]],
    ["zh", ["弹出测试窗口", "测试窗口", "弹窗"]],
  ] as const)("finds the test window on the overview by its name and as a popup, in %s", (locale, queries) => {
    const entries = build(locale);
    for (const query of queries) {
      expect(find(entries, query), query).toContainEqual(
        expect.objectContaining({ route: { page: "overview", child: "" }, element: "test-popup" }),
      );
    }
  });
});

describe("matchesQuery", () => {
  const entry: SearchEntry = {
    route: { page: "popup", child: "" },
    element: "sound",
    action: "",
    title: "Sound",
    crumb: "Question window",
    extra: ["Notification"],
  };

  it("matches the title and the extra wording, ignoring case and the space around the query", () => {
    expect(matchesQuery(entry, "  SOUND ")).toBe(true);
    expect(matchesQuery(entry, "notif")).toBe(true);
  });

  it("matches nothing for a blank query or a word that is not there", () => {
    expect(matchesQuery(entry, "")).toBe(false);
    expect(matchesQuery(entry, "   ")).toBe(false);
    expect(matchesQuery(entry, "crumb")).toBe(false);
  });
});
