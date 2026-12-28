// @vitest-environment node
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  channels: [] as Array<{ onmessage: (message: unknown) => void }>,
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => mocks.invoke(...args),
  Channel: class {
    onmessage: (message: unknown) => void;
    constructor(onmessage: (message: unknown) => void) {
      this.onmessage = onmessage;
      mocks.channels.push(this);
    }
  },
}));

import {
  connectDesktopV7,
  extractLocalAgents,
  extractRemoteAgents,
  type ConsoleHost,
  type DesktopV7Event,
} from "./desktopV7";

const consoleState = { type: "desktopV7", event: "consoleState", hosts: [] };

/** The backend hands out one connection id per `desktop_v7_connect`, starting at 1. */
function backendWithConnectionIds() {
  let lastId = 0;
  mocks.invoke.mockImplementation(async (command: string) =>
    command === "desktop_v7_connect" ? ++lastId : undefined,
  );
}

describe("desktop v7 connections", () => {
  beforeEach(() => {
    mocks.invoke.mockReset();
    mocks.channels.length = 0;
    backendWithConnectionIds();
  });

  // The Agents window and the new-task form it embeds each open a stream in the same window. Operations
  // used to be routed by window, so the stream opened last carried everything and ended the other.
  it("addresses every operation to the stream that sends it", async () => {
    const agents = await connectDesktopV7();
    const form = await connectDesktopV7();

    await agents!.send({ op: "consoleSubscribeV7" });
    await form!.send({ op: "targetTask" });

    expect(mocks.invoke).toHaveBeenCalledWith("desktop_v7_send", {
      connection: 1,
      operation: { op: "consoleSubscribeV7" },
    });
    expect(mocks.invoke).toHaveBeenCalledWith("desktop_v7_send", {
      connection: 2,
      operation: { op: "targetTask" },
    });
  });

  it("delivers the events of a stream to that stream's handlers only", async () => {
    const agents = await connectDesktopV7();
    const form = await connectDesktopV7();
    const agentsEvents: DesktopV7Event[] = [];
    const formEvents: DesktopV7Event[] = [];
    agents!.onEvent((event) => agentsEvents.push(event));
    form!.onEvent((event) => formEvents.push(event));

    mocks.channels[1].onmessage(consoleState);

    expect(agentsEvents).toHaveLength(0);
    expect(formEvents).toHaveLength(1);
  });

  it("ends only its own stream when it is closed", async () => {
    const agents = await connectDesktopV7();
    const form = await connectDesktopV7();
    const agentsEvents: DesktopV7Event[] = [];
    const formEvents: DesktopV7Event[] = [];
    agents!.onEvent((event) => agentsEvents.push(event));
    form!.onEvent((event) => formEvents.push(event));

    agents!.close();

    expect(mocks.invoke).toHaveBeenCalledWith("desktop_v7_disconnect", { connection: 1 });
    expect(mocks.invoke).not.toHaveBeenCalledWith("desktop_v7_disconnect", { connection: 2 });
    mocks.channels[0].onmessage(consoleState);
    mocks.channels[1].onmessage(consoleState);
    expect(agentsEvents).toHaveLength(0);
    expect(formEvents).toHaveLength(1);
    await form!.send({ op: "targetTask" });
    expect(mocks.invoke).toHaveBeenCalledWith("desktop_v7_send", {
      connection: 2,
      operation: { op: "targetTask" },
    });
  });

  it("disconnects a stream once however often it is closed", async () => {
    const client = await connectDesktopV7();

    client!.close();
    client!.close();

    const disconnects = mocks.invoke.mock.calls.filter(([command]) => command === "desktop_v7_disconnect");
    expect(disconnects).toHaveLength(1);
  });

  it("closes without failing when the backend no longer knows the stream", async () => {
    const client = await connectDesktopV7();
    mocks.invoke.mockRejectedValueOnce(new Error("window is disconnected"));

    expect(() => client!.close()).not.toThrow();
    await Promise.resolve();
  });

  it("uploads through the stream that carries them", async () => {
    await connectDesktopV7();
    const form = await connectDesktopV7();

    await form!.uploadFiles("mac-a", { taskId: "task-1" }, ["/tmp/a.png"], []);

    expect(mocks.invoke).toHaveBeenCalledWith("desktop_v7_upload_files", {
      connection: 2,
      targetHost: "mac-a",
      agentKey: null,
      taskId: "task-1",
      filePaths: ["/tmp/a.png"],
      pastedImages: [],
    });
  });

  it("gives up without a client when the daemon cannot be reached", async () => {
    mocks.invoke.mockRejectedValueOnce(new Error("daemon unavailable"));

    expect(await connectDesktopV7()).toBeNull();
  });

  it("extracts local agents with host metadata and preserves D13 lineage fields on remote agents", () => {
    const localHost: ConsoleHost = {
      hostId: "local",
      hostName: "This Mac",
      hostIcon: "macbook",
      online: true,
      receivePaused: false,
      brokerConnected: false,
      recentProjects: [],
      agents: [
        {
          kind: "codex",
          sessionId: "s-local",
          title: "Local work",
          cwd: "/Users/me/sample-app",
          startedAt: 100,
          lastActivity: 120,
          state: "working",
        },
      ],
    };
    expect(extractLocalAgents(localHost)).toEqual([
      expect.objectContaining({
        kind: "codex",
        sessionId: "s-local",
        hostId: "local",
        hostName: "This Mac",
        hostIcon: "macbook",
      }),
    ]);

    const remoteHost = {
      hostId: "mac-studio",
      hostName: "Mac Studio",
      hostIcon: "macstudio",
      online: true,
      receivePaused: false,
      brokerConnected: true,
      recentProjects: [],
      agents: [
        {
          key: "claude:child-1",
          kind: "claude",
          kindLabel: "Claude Code",
          sessionId: "child-1",
          title: "Child task",
          project: { key: "/Users/me/sample-app", name: "sample-app" },
          state: "working",
          startedAt: 100,
          lastActivityAt: 130,
          activeElapsedSecs: 30,
          turnSteps: 2,
          parentSessionId: "parent-1",
          supervisorSessionId: "parent-1",
          spawnedByCollab: true,
          spawnLabel: "tests",
          silent: false,
          quiescence: "waitingSupervisor",
          pendingRequest: { reqId: "req-1", summary: "Keep legacy path?" },
        },
      ],
    } satisfies ConsoleHost;
    expect(extractRemoteAgents(remoteHost)).toEqual([
      expect.objectContaining({
        sessionId: "child-1",
        hostId: "mac-studio",
        parentSessionId: "parent-1",
        supervisorSessionId: "parent-1",
        spawnedByCollab: true,
        spawnLabel: "tests",
        silent: false,
        quiescence: "waitingSupervisor",
        pendingRequest: { reqId: "req-1", summary: "Keep legacy path?" },
      }),
    ]);

    const [ended] = extractRemoteAgents({
      ...remoteHost,
      agents: [{ ...remoteHost.agents[0], state: "ended", supervisorSessionId: null, pendingRequest: null, quiescence: null }],
    });
    expect(ended).toMatchObject({
      state: "ended",
      parentSessionId: "parent-1",
      supervisorSessionId: null,
      spawnedByCollab: true,
    });
  });
});
