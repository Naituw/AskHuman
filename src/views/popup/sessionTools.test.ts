// Which general actions a list row's menu offers for the request it shows (sessionTools.ts).
import { describe, expect, it } from "vitest";
import { UNKNOWN_PROJECT_KEY } from "../console/model";
import { agentPopoverSessionTools, consoleSessionTools, historySessionTools, rowSessionTools, SESSION_TOOL_GROUPS, type SessionTool } from "./sessionTools";

const local = { project: "/work/app", agentSessionId: "s1", agentConsoleSessionId: "console-1" };

describe("the tools of a list row", () => {
  it("offers all of them for a session of this Mac that the daemon matched", () => {
    expect(rowSessionTools(local, null)).toEqual(["console", "history", "todos", "folder", "terminal", "copyId"]);
  });

  it("offers them in the order the menu draws its groups, so that the menu never reorders them", () => {
    const order = SESSION_TOOL_GROUPS.flat();
    for (const request of [local, { ...local, agentConsoleSessionId: null }, { ...local, project: "" }, { ...local, agentSessionId: null }]) {
      const tools = rowSessionTools(request, null);
      expect(tools).toEqual(order.filter((tool) => tools.includes(tool)));
    }
  });

  it("holds back the Agent window until the daemon has matched the session, and still copies the id", () => {
    for (const agentConsoleSessionId of [null, undefined, "", "  "]) {
      expect(rowSessionTools({ ...local, agentConsoleSessionId }, null), String(agentConsoleSessionId)).toEqual(["history", "todos", "folder", "terminal", "copyId"]);
    }
  });

  it("copies no id of a request that carries none", () => {
    for (const agentSessionId of [null, undefined, "", "  "]) {
      expect(rowSessionTools({ ...local, agentSessionId }, null), String(agentSessionId)).toEqual(["console", "history", "todos", "folder", "terminal"]);
    }
  });

  it("offers a request of no project only what needs none", () => {
    expect(rowSessionTools({ ...local, project: " " }, null)).toEqual(["console", "history", "copyId"]);
  });

  describe("a request from another Mac", () => {
    const studio = { project: "mac:mac2:/work/app", agentSessionId: "s9", agentConsoleSessionId: null };

    it("opens its Agent window on that Mac and copies its id, but leaves its project to that Mac", () => {
      expect(rowSessionTools(studio, "mac2")).toEqual(["console", "history", "copyId"]);
    });

    it("needs the id that Mac named for the Agent window, since the daemon matches none for it", () => {
      expect(rowSessionTools({ ...studio, agentSessionId: null }, "mac2")).toEqual(["history"]);
    });

    it("does not take this Mac's matched session for the one on that Mac", () => {
      const tools: SessionTool[] = rowSessionTools({ ...studio, agentConsoleSessionId: "console-1", agentSessionId: null }, "mac2");
      expect(tools).not.toContain("console");
    });
  });

  describe("consoleSessionTools", () => {
    it("offers history, local project tools, and copyId for a local Agent session", () => {
      expect(consoleSessionTools({ sessionId: "s1", cwd: "/work/app", isRemote: false, unknownProjectKey: "__unknown__" })).toEqual([
        "history", "todos", "folder", "terminal", "copyId",
      ]);
    });

    it("omits local project tools for a remote session and keeps history and copyId", () => {
      expect(consoleSessionTools({ sessionId: "s1", cwd: "/work/app", isRemote: true })).toEqual([
        "history", "copyId",
      ]);
    });

    it("omits history and copyId when a session has not reported its id yet", () => {
      expect(consoleSessionTools({ sessionId: "", cwd: "/work/app", isRemote: false })).toEqual([
        "todos", "folder", "terminal",
      ]);
    });

    it("ignores the synthetic unknown-project key", () => {
      expect(consoleSessionTools({ sessionId: "s1", cwd: "__unknown__", isRemote: false, unknownProjectKey: "__unknown__" })).toEqual([
        "history", "copyId",
      ]);
    });
  });

  describe("historySessionTools", () => {
    it("offers console, local project tools, and copyId for a local Agent entry", () => {
      expect(historySessionTools({ sessionId: "s1", project: "/work/app", isRemote: false })).toEqual([
        "console", "todos", "folder", "terminal", "copyId",
      ]);
    });

    it("omits local project tools for a remote entry and keeps console and copyId", () => {
      expect(historySessionTools({ sessionId: "s1", project: "/work/app", isRemote: true })).toEqual([
        "console", "copyId",
      ]);
    });

    it("omits console and copyId for MCP-only entries with no Agent session id", () => {
      expect(historySessionTools({ sessionId: "", project: "/work/app", isRemote: false })).toEqual([
        "todos", "folder", "terminal",
      ]);
      expect(historySessionTools({ sessionId: null, project: "/work/app", isRemote: true })).toEqual([]);
    });
  });
});

describe("Agent popover tools", () => {
  const opts = { sessionId: " s1 ", cwd: "/Users/me/sample-app", isRemote: false, unknownProjectKey: UNKNOWN_PROJECT_KEY };
  it("offers local tools in menu order", () => {
    expect(agentPopoverSessionTools(opts)).toEqual(SESSION_TOOL_GROUPS.flat());
  });
  it("limits remote and unknown projects to session actions", () => {
    const actions = ["console", "history", "copyId"];
    expect(agentPopoverSessionTools({ ...opts, isRemote: true })).toEqual(actions);
    expect(agentPopoverSessionTools({ ...opts, cwd: UNKNOWN_PROJECT_KEY })).toEqual(actions);
  });
  it("offers only available project actions without a session", () => {
    expect(agentPopoverSessionTools({ ...opts, sessionId: " " })).toEqual(["todos", "folder", "terminal"]);
    expect(agentPopoverSessionTools({ isRemote: true })).toEqual([]);
  });
});
