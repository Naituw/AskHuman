// @vitest-environment node
import { describe, expect, it } from "vitest";
import rustCommandLine from "../../../src-tauri/src/cli/mod.rs?raw";
import {
  AGENT_IDS,
  childrenOf,
  DEFAULT_LIMITS,
  isValidRoute,
  limitRoute,
  NAV_SECTIONS,
  PAGES,
  parentOf,
  resolveSettingsTarget,
  routeAddress,
  routeEquals,
  type NavLimits,
} from "./nav";

const readOnly: NavLimits = { ...DEFAULT_LIMITS, everydayIntegrationsReadOnly: true };
const noTasks: NavLimits = { ...DEFAULT_LIMITS, supportsAgentTasks: false };

describe("the sidebar map", () => {
  it("lists every page exactly once", () => {
    const listed = NAV_SECTIONS.flatMap((section) => section.pages);
    expect([...listed].sort()).toEqual([...PAGES].sort());
  });

  it("keeps the overview on top and the About page at the bottom", () => {
    expect(NAV_SECTIONS[0].pages).toEqual(["overview"]);
    expect(NAV_SECTIONS[NAV_SECTIONS.length - 1].pages).toEqual(["about"]);
  });
});

describe("childrenOf", () => {
  it("lists Behavior before the seven individual Agents", () => {
    expect(AGENT_IDS).toEqual(["cursor", "claude", "codex", "grok", "antigravity", "pi", "dsh"]);
    expect(childrenOf("agents")).toEqual(["behavior", ...AGENT_IDS]);
  });

  it("gives the remote page the phone app, the IM channels and the Agent tasks", () => {
    expect(childrenOf("remote")).toEqual(["ios", "feishu", "telegram", "dingding", "slack", "tasks"]);
  });

  it("drops the Agent tasks where no supported terminal exists", () => {
    expect(childrenOf("remote", noTasks)).toEqual(["ios", "feishu", "telegram", "dingding", "slack"]);
  });

  it("gives a window that must not touch the everyday integration no Agent pages", () => {
    expect(childrenOf("agents", readOnly)).toEqual([]);
  });

  it("keeps all other sidebar entries flat", () => {
    for (const page of PAGES.filter((p) => p !== "agents" && p !== "remote")) {
      expect(childrenOf(page)).toEqual([]);
    }
  });
});

describe("isValidRoute and limitRoute", () => {
  it("places Behavior under Agents with the same restrictions as the hub", () => {
    const route = { page: "agents", child: "behavior" } as const;
    expect(resolveSettingsTarget("agents/behavior")?.route).toEqual(route);
    expect(isValidRoute(route)).toBe(true);
    expect(limitRoute(route)).toEqual(route);
    expect(parentOf(route)).toEqual({ page: "agents", child: "" });
    expect(isValidRoute(route, readOnly)).toBe(false);
    expect(limitRoute(route, readOnly)).toEqual({ page: "overview", child: "" });
  });

  it("opens preference sync and todo sync under General without adding a sidebar group", () => {
    const syncRoute = { page: "general", child: "preference-sync" } as const;
    expect(resolveSettingsTarget("general/preference-sync")?.route).toEqual(syncRoute);
    expect(limitRoute(syncRoute, readOnly)).toEqual(syncRoute);

    const todoRoute = { page: "general", child: "todo-sync" } as const;
    expect(resolveSettingsTarget("general/todo-sync")?.route).toEqual(todoRoute);
    expect(isValidRoute(todoRoute)).toBe(true);
    expect(limitRoute(todoRoute)).toEqual(todoRoute);
    expect(isValidRoute(todoRoute, { ...DEFAULT_LIMITS, supportsTodoSync: false })).toBe(false);
    expect(limitRoute(todoRoute, { ...DEFAULT_LIMITS, supportsTodoSync: false })).toEqual({ page: "general", child: "" });
    expect(isValidRoute(todoRoute, readOnly)).toBe(false);
    expect(limitRoute(todoRoute, readOnly)).toEqual({ page: "general", child: "" });
    expect(childrenOf("general")).toEqual([]);
  });
  it("accepts a page and a sub-page it has", () => {
    expect(isValidRoute({ page: "general", child: "" })).toBe(true);
    expect(isValidRoute({ page: "agents", child: "claude" })).toBe(true);
    expect(isValidRoute({ page: "remote", child: "tasks" })).toBe(true);
  });

  it("rejects a sub-page a page does not have", () => {
    expect(isValidRoute({ page: "general", child: "claude" })).toBe(false);
    expect(isValidRoute({ page: "agents", child: "tasks" })).toBe(false);
    expect(isValidRoute({ page: "remote", child: "tasks" }, noTasks)).toBe(false);
  });

  it("leaves a place the window may show as it is", () => {
    const route = { page: "agents" as const, child: "codex" };
    expect(limitRoute(route)).toBe(route);
  });

  it("falls back from a missing sub-page to its page", () => {
    expect(limitRoute({ page: "remote", child: "tasks" }, noTasks)).toEqual({ page: "remote", child: "" });
    expect(limitRoute({ page: "remote", child: "nowhere" })).toEqual({ page: "remote", child: "" });
  });

  it("falls back from the Agents pages to the overview in a window that must not change them", () => {
    expect(limitRoute({ page: "agents", child: "" }, readOnly)).toEqual({ page: "overview", child: "" });
    expect(limitRoute({ page: "agents", child: "claude" }, readOnly)).toEqual({ page: "overview", child: "" });
  });

  it("falls back from an unknown page to the overview", () => {
    expect(limitRoute({ page: "nowhere" as never, child: "" })).toEqual({ page: "overview", child: "" });
  });
});

describe("addresses", () => {
  it("writes a page as its name and a sub-page as page/child", () => {
    expect(routeAddress({ page: "away", child: "" })).toBe("away");
    expect(routeAddress({ page: "remote", child: "ios" })).toBe("remote/ios");
  });

  it("names a sub-page's parent and no parent for a page", () => {
    expect(parentOf({ page: "agents", child: "pi" })).toEqual({ page: "agents", child: "" });
    expect(parentOf({ page: "agents", child: "" })).toBeNull();
  });

  it("compares routes by page and child", () => {
    expect(routeEquals({ page: "remote", child: "ios" }, { page: "remote", child: "ios" })).toBe(true);
    expect(routeEquals({ page: "remote", child: "ios" }, { page: "remote", child: "" })).toBe(false);
  });
});

describe("resolveSettingsTarget", () => {
  it.each([
    "agents#collaboration-default",
    "agents#session-title",
    "agents#session-title-history",
    "agents#agent-notes",
    "integration#collaboration-default",
    "integration#session-title",
    "integration#session-title-terminal",
    "labs#agent-notes",
    "experimental#agent-notes",
    "labs#agent-collaboration",
    "labs#agent-collaboration-autoclose",
    "experimental#agent-collaboration",
  ])("keeps the element and action when forwarding %s to Behavior", (address) => {
    expect(resolveSettingsTarget(`${address}#open`)).toEqual({
      route: { page: "agents", child: "behavior" },
      element: address.split("#")[1],
      action: "open",
    });
  });

  it("reads a page and a sub-page with their element and action", () => {
    expect(resolveSettingsTarget("remote/ios#channel-ios#start")).toEqual({
      route: { page: "remote", child: "ios" },
      element: "channel-ios",
      action: "start",
    });
    expect(resolveSettingsTarget("popup#quick-replies")).toEqual({
      route: { page: "popup", child: "" },
      element: "quick-replies",
      action: "",
    });
    expect(resolveSettingsTarget("about")?.route).toEqual({ page: "about", child: "" });
  });

  it("rejects an address that names no place", () => {
    expect(resolveSettingsTarget("")).toBeNull();
    expect(resolveSettingsTarget("nowhere")).toBeNull();
    expect(resolveSettingsTarget("general/ios")).toBeNull();
    expect(resolveSettingsTarget("remote/nowhere")).toBeNull();
    expect(resolveSettingsTarget("nowhere/x")).toBeNull();
  });

  describe("the five tab names of the earlier window", () => {
    it.each([
      ["general", "general", ""],
      ["general#quick-replies", "popup", ""],
      ["general#manual-update", "about", ""],
      ["integration", "agents", ""],
      ["integration#integration-claude", "agents", "claude"],
      ["integration#lifecycle-cursor", "agents", "cursor"],
      ["integration#collaboration-choice-pi", "agents", "pi"],
      ["integration#agent-details-antigravity", "agents", "antigravity"],
      ["channel", "remote", ""],
      ["channel#popup", "popup", ""],
      ["channel#channel-ios", "remote", "ios"],
      ["channel#channel-telegram", "remote", "telegram"],
      ["channel#channel-dingding", "remote", "dingding"],
      ["channel#channel-feishu", "remote", "feishu"],
      ["channel#channel-slack", "remote", "slack"],
      ["advanced", "remote", "tasks"],
      ["experimental", "general", ""],
      ["labs", "general", ""],
      ["experimental#todo-sync-card", "general", "todo-sync"],
      ["labs#todo-sync-card", "general", "todo-sync"],
    ])("maps %s to %s/%s", (raw, page, child) => {
      expect(resolveSettingsTarget(raw)?.route).toEqual({ page, child });
    });

    it.each(["labs", "experimental"])("redirects the old %s inbox link and keeps its action", (page) => {
      for (const action of ["", "open"]) {
        const suffix = action ? "#" + action : "";
        expect(resolveSettingsTarget(page + "#persistent-inbox" + suffix)).toEqual({
          route: { page: "popup", child: "" },
          element: "persistent-inbox",
          action,
        });
      }
    });

    it("keeps the element and the action of an old address", () => {
      expect(resolveSettingsTarget("channel#channel-ios#start")).toEqual({
        route: { page: "remote", child: "ios" },
        element: "channel-ios",
        action: "start",
      });
      expect(resolveSettingsTarget("integration#lifecycle-claude")).toEqual({
        route: { page: "agents", child: "claude" },
        element: "lifecycle-claude",
        action: "",
      });
    });
  });
});

// `AskHuman --settings <place>` is checked in Rust before any window opens (`is_settings_place`), so
// its lists have to say what this map says.
describe("the places the command line accepts", () => {
  /** The strings of one `const NAME: &[&str] = &[...];` in the Rust command line. */
  function rustList(name: string): string[] {
    const found = new RegExp(`const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\];`).exec(rustCommandLine);
    expect(found, `${name} in src-tauri/src/cli/mod.rs`).not.toBeNull();
    return [...found![1].matchAll(/"([^"]*)"/g)].map((match) => match[1]);
  }
  const sorted = (names: readonly string[]) => [...names].sort();

  it("names every page of the sidebar, and no other", () => {
    expect(sorted(rustList("SETTINGS_PAGES"))).toEqual(sorted(PAGES));
  });

  it("names every sub-page of Agents", () => {
    expect(sorted(rustList("SETTINGS_AGENT_PAGES"))).toEqual(sorted(childrenOf("agents")));
  });

  it("names every sub-page of Remote control", () => {
    expect(sorted(rustList("SETTINGS_REMOTE_PAGES"))).toEqual(sorted(childrenOf("remote")));
  });

  it("still takes the old tab names that the window can place", () => {
    const accepted = rustList("SETTINGS_OLD_TABS");
    for (const tab of ["integration", "channel", "advanced", "experimental", "labs"]) {
      expect(accepted, tab).toContain(tab);
      expect(resolveSettingsTarget(tab), tab).not.toBeNull();
    }
  });
});
