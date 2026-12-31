// Live state and title store for inline Agent session references (`agent-ref`, docs/specs/agent-refs.md).
// Keyed by `(hostId, id)` so local and paired remote Mac Multiplex popups share one ref-counted store.
// Refresh is strictly event-driven (zero polling): listens to daemon/file-watch and popup lifecycle events.
import { shallowRef } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { connectDesktopV7, type ConsoleHost, type RemoteAgentView } from "./desktopV7";
import { agentRefStates as fetchAgentRefStates } from "./ipc";
import type { AgentRefStateEntry, RemoteAgentRef } from "./types";

const REFRESH_EVENTS = [
  "agent-refs-updated",
  "agents-updated",
  "history-titles-updated",
  "popup-inbox-show",
  "popup-inbox-terminal",
] as const;

/** Coalescing window for bursts of filesystem / daemon update events. */
const BURST_MS = 120;

/** Normalize a host id to `"local"` for local sessions or trimmed paired Mac `hostId` for remote sessions. */
export function normalizeAgentRefHost(hostId?: string | null): string {
  const trimmed = hostId?.trim() ?? "";
  if (!trimmed || trimmed.toLowerCase() === "local") return "local";
  return trimmed;
}

/** Composite store key separating local and per-Mac remote agent reference entries. */
export function agentRefStoreKey(hostId: string | null | undefined, id: string): string {
  return `${normalizeAgentRefHost(hostId)}\0${id}`;
}

/** Latest resolved state and title per `(hostId, id)`; entries absent from the map have not been fetched yet. */
export const agentRefStates = shallowRef<ReadonlyMap<string, AgentRefStateEntry>>(new Map());

/** Read the latest live entry for `(hostId, id)` from the shared store. */
export function getAgentRefState(
  hostId: string | null | undefined,
  id: string,
): AgentRefStateEntry | undefined {
  return agentRefStates.value.get(agentRefStoreKey(hostId, id));
}

/**
 * Merge live `agent_ref_states(ids, hostId)` over an origin's pinned `RemoteAgentRef` (`RequestView.refs`).
 * Preserves origin ambiguity. Otherwise prefers the live entry when `state !== "gone"`; falls back to the pinned remote sidecar when the live
 * lookup reports `"gone"` (evicted or peer offline) or has not landed yet.
 */
export function resolveEffectiveAgentRef(
  live: AgentRefStateEntry | undefined,
  pinned: RemoteAgentRef | undefined,
): AgentRefStateEntry | null {
  if (!pinned?.ambiguous && live && live.state !== "gone") return live;
  if (pinned) {
    return {
      id: pinned.id,
      resolvedId: pinned.resolvedId ?? null,
      agentKind: pinned.agentKind ?? null,
      title: pinned.title ?? null,
      state: pinned.state,
      ambiguous: pinned.ambiguous === true,
    };
  }
  return live ?? null;
}

/** Ref-counted watched ids grouped by normalized host id. */
const watchedByHost = new Map<string, Map<string, number>>();
const burstByHost = new Map<string, ReturnType<typeof setTimeout>>();
const lookupByHost = new Map<string, number>();

let unlisteners: UnlistenFn[] = [];
let listenToken = 0;
let listeningActive = false;

function same(a: AgentRefStateEntry | undefined, b: AgentRefStateEntry): boolean {
  return (
    !!a &&
    a.resolvedId === b.resolvedId &&
    a.agentKind === b.agentKind &&
    a.title === b.title &&
    a.state === b.state &&
    a.ambiguous === b.ambiguous
  );
}

async function refreshHost(host: string): Promise<void> {
  const hostMap = watchedByHost.get(host);
  if (!hostMap || hostMap.size === 0) return;
  const ids = [...hostMap.keys()];
  const token = (lookupByHost.get(host) ?? 0) + 1;
  lookupByHost.set(host, token);
  let entries: AgentRefStateEntry[];
  try {
    entries = await fetchAgentRefStates(ids, host === "local" ? null : host);
  } catch {
    // Keep whatever chips showed last when the IPC lookup fails.
    return;
  }
  if (lookupByHost.get(host) !== token || !watchedByHost.has(host) || !Array.isArray(entries)) {
    return;
  }
  let changed = false;
  const next = new Map(agentRefStates.value);
  for (const entry of entries) {
    const key = agentRefStoreKey(host, entry.id);
    if (same(next.get(key), entry)) continue;
    next.set(key, entry);
    changed = true;
  }
  if (changed) agentRefStates.value = next;
}

function scheduleHost(host: string, delayMs: number): void {
  const existing = burstByHost.get(host);
  if (existing !== undefined) clearTimeout(existing);
  burstByHost.set(
    host,
    setTimeout(() => {
      burstByHost.delete(host);
      void refreshHost(host);
    }, delayMs),
  );
}

const remoteSignatures = new Map<string, string | undefined>();
let latestHosts: ConsoleHost[] | undefined;
let stopRemote: (() => void) | undefined;

function remoteSignature(host: ConsoleHost | undefined): string {
  if (!host) return "";
  const agents: RemoteAgentView[] = Array.isArray(host.agents) ? host.agents : [];
  const refs = agents.map(({ key, kind, sessionId, title, spawnLabel, state, waitingRequestId }) =>
    [key, kind, sessionId, title, spawnLabel, state, waitingRequestId] as const,
  );
  refs.sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
  return JSON.stringify([host.online, refs]);
}

function inTauriRuntime(): boolean {
  return Boolean((globalThis as { isTauri?: unknown }).isTauri);
}

function listenRemote(): () => void {
  let disposed = false;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let delay = 1000;
  let disconnect: (() => void) | undefined;

  function scheduleRetry() {
    retry = setTimeout(() => void connect(true), delay);
    delay = Math.min(delay * 2, 5000);
  }

  async function connect(recovering = false) {
    const client = await connectDesktopV7();
    if (disposed) return client?.close();
    if (!client) {
      if (recovering || inTauriRuntime()) scheduleRetry();
      return;
    }

    function reconnect() {
      if (disconnect !== close) return;
      close();
      latestHosts = undefined;
      for (const host of remoteSignatures.keys()) remoteSignatures.set(host, undefined);
      scheduleRetry();
    }

    const unsubscribe = client.onEvent(event => {
      if (event.event === "consoleState") {
        latestHosts = event.hosts;
        for (const [host, previous] of remoteSignatures) {
          const signature = remoteSignature(event.hosts.find(h => h.hostId === host));
          // Reconcile the first snapshot as well as recovery so transitions racing the initial lookup are not missed.
          if (recovering || previous !== signature) {
            scheduleHost(host, BURST_MS);
          }
          remoteSignatures.set(host, signature);
        }
        recovering = false;
        delay = 1000;
      } else if (event.event === "operationError" && event.hostId === "__daemon__" && event.opId === "__disconnected__") {
        reconnect();
      }
    });
    const close = () => {
      disconnect = undefined;
      unsubscribe();
      client.close();
    };
    disconnect = close;
    try {
      await client.send({ op: "consoleSubscribeV7" });
    } catch {
      reconnect();
    }
  }

  void connect();
  return () => {
    disposed = true;
    latestHosts = undefined;
    clearTimeout(retry);
    disconnect?.();
  };
}

function scheduleAllHosts(delayMs: number): void {
  for (const host of watchedByHost.keys()) scheduleHost(host, delayMs);
}

function startListening(): void {
  if (listeningActive) return;
  listeningActive = true;
  const mine = ++listenToken;
  for (const eventName of REFRESH_EVENTS) {
    void listen(eventName, () => scheduleAllHosts(BURST_MS))
      .then((off) => {
        if (!listeningActive || listenToken !== mine || watchedByHost.size === 0) {
          off();
        } else {
          unlisteners.push(off);
        }
      })
      .catch(() => {
        // Running outside Tauri (e.g. standalone browser preview) without an event bus.
      });
  }
}

function stopListening(): void {
  listeningActive = false;
  listenToken += 1;
  for (const timer of burstByHost.values()) clearTimeout(timer);
  burstByHost.clear();
  for (const off of unlisteners.splice(0)) off();
}

/**
 * Watch the live state and latest title of these normalized `"<kind>:<id_or_prefix>"` keys on `hostId`
 * (null/undefined/`"local"` for this Mac, or paired Mac `hostId` for remote popups) until released.
 */
export function watchAgentRefs(ids: Iterable<string>, hostId?: string | null): () => void {
  const mine = [...new Set(ids)].filter(Boolean);
  if (!mine.length) return () => {};
  const host = normalizeAgentRefHost(hostId);
  let hostMap = watchedByHost.get(host);
  if (!hostMap) {
    hostMap = new Map();
    watchedByHost.set(host, hostMap);
    if (host !== "local") {
      remoteSignatures.set(host, latestHosts && remoteSignature(latestHosts.find(h => h.hostId === host)));
      stopRemote ??= listenRemote();
    }
  }
  for (const id of mine) hostMap.set(id, (hostMap.get(id) ?? 0) + 1);
  startListening();
  scheduleHost(host, 0);

  let released = false;
  return () => {
    if (released) return;
    released = true;
    const map = watchedByHost.get(host);
    if (map) {
      for (const id of mine) {
        const left = (map.get(id) ?? 1) - 1;
        if (left > 0) map.set(id, left);
        else map.delete(id);
      }
      if (map.size === 0) {
        watchedByHost.delete(host);
        if (remoteSignatures.delete(host) && !remoteSignatures.size) {
          stopRemote?.();
          stopRemote = undefined;
        }
        const timer = burstByHost.get(host);
        if (timer !== undefined) {
          clearTimeout(timer);
          burstByHost.delete(host);
        }
        lookupByHost.set(host, (lookupByHost.get(host) ?? 0) + 1);
      }
    }
    if (watchedByHost.size === 0) stopListening();
  };
}
