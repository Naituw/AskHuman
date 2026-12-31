import { ref, type Ref } from "vue";
import {
  connectDesktopV7,
  type ConsoleHost,
  type DesktopV7Client,
  type RemoteTaskOptions,
} from "../../lib/desktopV7";
import type { AgentKind, ImageAttachment } from "../../lib/types";

/**
 * No answer came back, from the other Mac or from the daemon waiting for it. The request may well
 * have reached that Mac, so what became of it is not known; a refusal is a different error.
 */
export class RemoteOutcomeUnknown extends Error {}

export type RemoteOptionsRequest = { forceReload?: boolean; agentKind?: AgentKind };

export interface RemoteTaskOpOptions {
  onStage?: (body: Record<string, unknown>) => void;
  waitForSessionMatch?: boolean;
  trackActiveCreate?: boolean;
}

export function useNewTaskRemoteWaiters(deps: {
  targetHost: Ref<string>;
  getHostGeneration: () => number;
  isDisposed: () => boolean;
}) {
  const discoveredHosts = ref<ConsoleHost[]>([]);
  let rpcWireGeneration = 0;
  let connection: Promise<void> = Promise.resolve();
  let v7Client: DesktopV7Client | null = null;
  let v7Off: (() => void) | null = null;

  interface TaskWaiter {
    wireGen: number;
    isCurrent: () => boolean;
    onStage?: (body: Record<string, unknown>) => void;
    waitForSessionMatch?: boolean;
    extendTimeout?: (ms: number) => void;
    cancel: () => void;
    settle: (res: { ok: boolean; body?: Record<string, unknown>; error?: string }) => void;
  }
  const taskWaiters = new Map<string, TaskWaiter>();
  let activeCreateWaiterOpId: string | null = null;

  function cancelAllTaskWaiters(): void {
    for (const waiter of [...taskWaiters.values()]) {
      waiter.cancel();
    }
    taskWaiters.clear();
    activeCreateWaiterOpId = null;
  }

  function cancelTaskWaiter(opId: string | null): void {
    if (!opId) return;
    const waiter = taskWaiters.get(opId);
    if (waiter) waiter.cancel();
    if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
  }

  function cancelActiveCreateWaiter(): void {
    cancelTaskWaiter(activeCreateWaiterOpId);
  }

  /** Coalesces concurrent remote `options` requests per host so rapid Mac tab toggles cannot race waiters. */
  const inflightRemoteOptions = new Map<string, Promise<RemoteTaskOptions>>();

  function sendRemoteTaskOpForHost(
    host: string,
    operation: Record<string, unknown>,
    isCurrent: () => boolean,
    timeoutMs = 20_000,
    options?: RemoteTaskOpOptions,
  ): Promise<Record<string, unknown>> {
    if (!v7Client || host === "local") {
      return Promise.reject(new Error("Remote host connection unavailable"));
    }
    const opId = crypto.randomUUID();
    if (options?.trackActiveCreate) activeCreateWaiterOpId = opId;
    const wireGen = ++rpcWireGeneration;
    return new Promise((resolve, reject) => {
      let settled = false;
      let timer = window.setTimeout(() => {
        if (settled) return;
        settled = true;
        taskWaiters.delete(opId);
        if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
        reject(new RemoteOutcomeUnknown("Remote task request timed out"));
      }, timeoutMs);
      const extendTimeout = (nextMs: number) => {
        if (settled) return;
        window.clearTimeout(timer);
        timer = window.setTimeout(() => {
          if (settled) return;
          settled = true;
          taskWaiters.delete(opId);
          if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
          reject(new RemoteOutcomeUnknown("Remote task request timed out"));
        }, nextMs);
      };
      const cancel = () => {
        if (settled) return;
        settled = true;
        window.clearTimeout(timer);
        taskWaiters.delete(opId);
        if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
        resolve({ stage: "cancelled" });
      };
      taskWaiters.set(opId, {
        wireGen,
        isCurrent,
        onStage: options?.onStage,
        waitForSessionMatch: options?.waitForSessionMatch,
        extendTimeout,
        cancel,
        settle: (res) => {
          if (settled) return;
          settled = true;
          window.clearTimeout(timer);
          if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
          if (res.ok && res.body) resolve(res.body);
          else if (res.error === "timeout") reject(new RemoteOutcomeUnknown(res.error));
          else reject(new Error(res.error || "Remote task operation failed"));
        },
      });
      v7Client!
        .send({ op: "targetTask", targetHost: host, opId, generation: wireGen, operation })
        .catch((err) => {
          if (settled) return;
          settled = true;
          window.clearTimeout(timer);
          taskWaiters.delete(opId);
          if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
          reject(err);
        });
    });
  }

  function sendRemoteTaskOp(
    operation: Record<string, unknown>,
    gen: number,
    timeoutMs = 20_000,
    options?: RemoteTaskOpOptions,
  ): Promise<Record<string, unknown>> {
    return sendRemoteTaskOpForHost(
      deps.targetHost.value,
      operation,
      () => gen === deps.getHostGeneration(),
      timeoutMs,
      options,
    );
  }

  function fetchRemoteOptions(
    hostId: string,
    opts?: RemoteOptionsRequest,
  ): Promise<RemoteTaskOptions> {
    if (opts?.forceReload) {
      const operation = {
        kind: "options",
        reqId: crypto.randomUUID(),
        forceReload: true,
        ...(opts.agentKind ? { agentKind: opts.agentKind } : {}),
      };
      return connection.then(() =>
        sendRemoteTaskOpForHost(hostId, operation, () => !deps.isDisposed(), 25_000),
      ) as unknown as Promise<RemoteTaskOptions>;
    }
    const existing = inflightRemoteOptions.get(hostId);
    if (existing) return existing;
    const promise = (async () => {
      await connection;
      return (await sendRemoteTaskOpForHost(
        hostId,
        { kind: "options", reqId: crypto.randomUUID() },
        () => !deps.isDisposed(),
      )) as unknown as RemoteTaskOptions;
    })().finally(() => {
      if (inflightRemoteOptions.get(hostId) === promise) {
        inflightRemoteOptions.delete(hostId);
      }
    });
    inflightRemoteOptions.set(hostId, promise);
    return promise;
  }

  function hasV7Client(): boolean {
    return Boolean(v7Client);
  }

  function uploadRemoteFiles(
    host: string,
    scope: { taskId: string },
    filePaths: string[],
    pastedImages: ImageAttachment[],
  ): Promise<string[]> {
    if (!v7Client) throw new Error("Remote host connection unavailable");
    return v7Client.uploadFiles(host, scope, filePaths, pastedImages);
  }

  function connectV7(): Promise<void> {
    connection = (async () => {
      const client = await connectDesktopV7();
      if (deps.isDisposed()) {
        client?.close();
        return;
      }
      if (client) {
        v7Client = client;
        v7Off = client.onEvent((ev) => {
          if (ev.event === "consoleState") {
            discoveredHosts.value = ev.hosts;
          } else if (ev.event === "targetTaskResult") {
            const waiter = taskWaiters.get(ev.opId);
            if (!waiter || ev.generation !== waiter.wireGen || !waiter.isCurrent()) return;
            const stage = typeof ev.body.stage === "string" ? ev.body.stage : null;
            if (stage && waiter.onStage) {
              waiter.onStage(ev.body);
            }
            if (stage === "accepted" || stage === "launching") {
              waiter.extendTimeout?.(45_000);
              return;
            }
            if (stage === "launched" && !ev.body.agentKey) {
              if (waiter.waitForSessionMatch) {
                waiter.extendTimeout?.(65_000);
                return;
              }
              // Launched on Origin; wait briefly for matching watching/unmatched event carrying agentKey.
              window.setTimeout(() => {
                const still = taskWaiters.get(ev.opId);
                if (still && still.isCurrent()) {
                  taskWaiters.delete(ev.opId);
                  still.settle({ ok: true, body: ev.body });
                }
              }, 2500);
              return;
            }
            taskWaiters.delete(ev.opId);
            waiter.settle({ ok: true, body: ev.body });
          } else if (ev.event === "operationError") {
            const waiter = taskWaiters.get(ev.opId);
            if (waiter) {
              taskWaiters.delete(ev.opId);
              waiter.settle({ ok: false, error: ev.error });
            }
          }
        });
        client.send({ op: "consoleSubscribeV7" }).catch(() => {});
      }
    })();
    return connection;
  }

  function disposeRemoteWaiters(): void {
    cancelAllTaskWaiters();
    v7Off?.();
    v7Off = null;
    v7Client?.close();
    v7Client = null;
    inflightRemoteOptions.clear();
  }

  return {
    discoveredHosts,
    connectV7,
    sendRemoteTaskOp,
    fetchRemoteOptions,
    hasV7Client,
    uploadRemoteFiles,
    cancelActiveCreateWaiter,
    disposeRemoteWaiters,
  };
}
