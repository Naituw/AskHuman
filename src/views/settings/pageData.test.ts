// @vitest-environment node
// What each place of the settings window loads, as one table: which page asks for what, and what a
// window that must not touch the everyday Agent integration (a Dev Instance) leaves out.
import { describe, expect, it } from "vitest";
import { DEFAULT_LIMITS, type NavLimits, type SettingsRoute } from "./nav";
import { mountLoads, pageLoads } from "./pageData";

const place = (page: SettingsRoute["page"], child = ""): SettingsRoute => ({ page, child });
const restricted: NavLimits = { ...DEFAULT_LIMITS, everydayIntegrationsReadOnly: true };
const noTasks: NavLimits = { ...DEFAULT_LIMITS, supportsAgentTasks: false };
const types = (loads: ReturnType<typeof pageLoads>) => loads.map((load) => load.type);

describe("pageLoads", () => {
  it("probes both versions in the background on the Hub and only the displayed one on detail pages", () => {
    expect(pageLoads(place("agents"))).toEqual([
      { type: "integration-status" },
      { type: "pi-version", background: true },
      { type: "codex-version", background: true },
    ]);
    expect(pageLoads(place("agents", "behavior"))).toEqual([{ type: "integration-status" }]);
    expect(pageLoads(place("agents", "claude"))).toEqual([{ type: "integration-status", agent: "claude" }]);
    for (const agent of ["pi", "codex"]) {
      expect(pageLoads(place("agents", agent))).toEqual([
        { type: "integration-status", agent }, { type: agent + "-version" },
      ]);
    }
  });

  it("loads five-Agent readiness only on the Agent tasks page", () => {
    expect(pageLoads(place("remote", "tasks"))).toEqual([{ type: "agent-tasks", force: false }]);
    for (const child of ["", "ios", "feishu", "telegram", "dingding", "slack"]) {
      expect(pageLoads(place("remote", child)), child).toEqual([]);
    }
    expect(types(pageLoads(place("agents")))).not.toContain("agent-tasks");
  });

  it("loads nothing for the Agent tasks page where no supported terminal exists", () => {
    // The page does not exist there, so the place falls back to the remote hub, which needs nothing.
    expect(pageLoads(place("remote", "tasks"), noTasks)).toEqual([]);
  });

  it("loads the general settings for the pages that show them", () => {
    expect(pageLoads(place("general"))).toEqual([{ type: "general" }]);
    expect(pageLoads(place("popup"))).toEqual([{ type: "general" }]);
  });

  it("loads the app information for About, and nothing for the pages that need nothing more", () => {
    expect(pageLoads(place("about"))).toEqual([{ type: "about" }]);
    expect(pageLoads(place("away"))).toEqual([]);
    expect(pageLoads(place("labs"))).toEqual([]);
  });

  it("builds the overview from the Agent status and the app version", () => {
    expect(pageLoads(place("overview"))).toEqual([{ type: "integration-status" }, { type: "about" }]);
  });

  it("falls back from an unknown place to the overview's loads", () => {
    expect(pageLoads({ page: "nowhere" as SettingsRoute["page"], child: "" })).toEqual(pageLoads(place("overview")));
  });

  describe("in a window that must not touch the everyday Agent integration", () => {
    it("has no Agent pages, so asking for one loads what the overview it falls back to loads", () => {
      expect(pageLoads(place("agents"), restricted)).toEqual([{ type: "about" }]);
      expect(pageLoads(place("agents", "claude"), restricted)).toEqual([{ type: "about" }]);
    });

    it("reads no Agent status for the overview either", () => {
      expect(pageLoads(place("overview"), restricted)).toEqual([{ type: "about" }]);
    });

    it("keeps loading what its other pages show", () => {
      expect(pageLoads(place("general"), restricted)).toEqual([{ type: "general" }]);
      expect(pageLoads(place("remote", "tasks"), restricted)).toEqual([{ type: "agent-tasks", force: false }]);
    });
  });
});

describe("mountLoads", () => {
  it("starts the window's own status on any page: the Agent status, then the app information", () => {
    expect(mountLoads(place("general"))).toEqual([
      { type: "integration-status" },
      { type: "about" },
      { type: "general" },
    ]);
    expect(mountLoads(place("remote", "telegram"))).toEqual([{ type: "integration-status" }, { type: "about" }]);
  });

  it("does not ask for the same load twice", () => {
    for (const route of [place("overview"), place("about"), place("agents"), place("agents", "pi")]) {
      const loads = types(mountLoads(route));
      expect(new Set(loads).size, route.page).toBe(loads.length);
    }
    expect(mountLoads(place("overview"))).toEqual([{ type: "integration-status" }, { type: "about" }]);
  });

  it("starts neither the readiness of the five Agents nor the version probes on a page that does not need them", () => {
    for (const route of [place("general"), place("overview"), place("remote"), place("remote", "ios"), place("popup")]) {
      const loads = types(mountLoads(route));
      expect(loads, route.page).not.toContain("agent-tasks");
      expect(loads, route.page).not.toContain("pi-version");
      expect(loads, route.page).not.toContain("codex-version");
    }
  });

  it("adds the page being opened to the window's own status", () => {
    expect(mountLoads(place("agents", "pi"))).toEqual([
      { type: "about" },
      { type: "integration-status", agent: "pi" },
      { type: "pi-version" },
    ]);
    expect(mountLoads(place("remote", "tasks"))).toEqual([
      { type: "integration-status" },
      { type: "about" },
      { type: "agent-tasks", force: false },
    ]);
  });

  it("leaves the Agent status out where the window must not touch the integration", () => {
    for (const route of [place("general"), place("overview"), place("agents"), place("remote", "tasks")]) {
      expect(types(mountLoads(route, restricted)), route.page).not.toContain("integration-status");
    }
    expect(mountLoads(place("overview"), restricted)).toEqual([{ type: "about" }]);
    expect(mountLoads(place("general"), restricted)).toEqual([{ type: "about" }, { type: "general" }]);
  });
});
