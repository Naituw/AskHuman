import { computed, onBeforeUnmount, ref, shallowRef, watch, type Ref } from "vue";
import { connectDesktopV7, recordSelectionKey, type ConsoleHost } from "../../lib/desktopV7";
import { extractOnlineAgents, isBackgroundRunning, isWaitingHuman, summarizePopupAgents } from "./agentStatusModel";

export interface AgentDurationAnchors {
  elapsedAtMs: ReadonlyMap<string, number>;
  waitingSinceSecs: ReadonlyMap<string, number>;
}

export function usePopupAgentStatus(active: Ref<boolean>) {
  const hosts = shallowRef<ConsoleHost[]>([]);
  const summary = computed(() => summarizePopupAgents(hosts.value));
  const nowMs = ref(Date.now());
  const elapsedState = new Map<string, { elapsed: number; observedAtMs: number }>();
  const waitingState = new Map<string, { reqId: string; sinceSecs: number }>();
  const anchors = shallowRef<AgentDurationAnchors>({ elapsedAtMs: new Map(), waitingSinceSecs: new Map() });
  let clock: number | undefined;
  let everConnected = false;

  function clearSnapshot() {
    hosts.value = [];
    anchors.value = { elapsedAtMs: new Map(), waitingSinceSecs: new Map() };
  }

  function updateSnapshot(nextHosts: ConsoleHost[]) {
    const now = Date.now();
    const online = extractOnlineAgents(nextHosts);
    const liveKeys = new Set<string>();
    const elapsedAtMs = new Map<string, number>();
    const waitingSinceSecs = new Map<string, number>();

    for (const a of online) {
      const key = recordSelectionKey(a);
      liveKeys.add(key);
      if (isBackgroundRunning(a) && a.activeElapsedSecs != null && a.activeElapsedSecs >= 0) {
        const prev = elapsedState.get(key);
        const observedAtMs = prev && prev.elapsed === a.activeElapsedSecs ? prev.observedAtMs : now;
        elapsedState.set(key, { elapsed: a.activeElapsedSecs, observedAtMs });
        elapsedAtMs.set(key, observedAtMs);
      } else {
        elapsedState.delete(key);
      }
      if (isWaitingHuman(a)) {
        const reqId = a.waitingRequestId || a.pendingRequest?.reqId || "";
        const raw = a.pendingRequest?.createdAt ?? a.lastActivity;
        const incomingSecs = raw > 1e12 ? Math.floor(raw / 1000) : raw;
        const prev = waitingState.get(key);
        const sinceSecs = prev && prev.reqId === reqId ? Math.min(prev.sinceSecs, incomingSecs) : incomingSecs;
        waitingState.set(key, { reqId, sinceSecs });
        waitingSinceSecs.set(key, sinceSecs);
      } else {
        waitingState.delete(key);
      }
    }
    for (const key of elapsedState.keys()) if (!liveKeys.has(key)) elapsedState.delete(key);
    for (const key of waitingState.keys()) if (!liveKeys.has(key)) waitingState.delete(key);

    hosts.value = nextHosts;
    anchors.value = { elapsedAtMs, waitingSinceSecs };
    nowMs.value = now;
  }

  function setClockRunning(running: boolean) {
    window.clearInterval(clock);
    if (running) {
      nowMs.value = Date.now();
      clock = window.setInterval(() => { nowMs.value = Date.now(); }, 15000);
    }
  }

  const stop = watch(active, (enabled, _, onCleanup) => {
    if (!enabled) return;
    let disposed = false;
    let retry: number | undefined;
    let delay = 1000;
    let disconnect: (() => void) | undefined;

    function scheduleRetry() {
      if (disposed) return;
      window.clearTimeout(retry);
      retry = window.setTimeout(() => void connect(true), delay);
      delay = Math.min(delay * 2, 5000);
    }

    async function connect(reconnecting = false) {
      const client = await connectDesktopV7();
      if (!client) {
        if (reconnecting || everConnected) scheduleRetry();
        return;
      }
      if (disposed) return client.close();
      everConnected = true;

      function reconnect() {
        if (disconnect !== close) return;
        close();
        clearSnapshot();
        scheduleRetry();
      }
      const unsubscribe = client.onEvent(event => {
        if (event.event === "consoleState") {
          updateSnapshot(event.hosts);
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
      } catch (error) {
        if (disposed) return;
        console.warn("Agent status subscription failed", error);
        reconnect();
      }
    }
    onCleanup(() => {
      disposed = true;
      window.clearTimeout(retry);
      disconnect?.();
      clearSnapshot();
      setClockRunning(false);
    });
    void connect(false);
  }, { immediate: true, flush: "sync" });

  onBeforeUnmount(() => {
    stop();
    elapsedState.clear();
    waitingState.clear();
    setClockRunning(false);
  });
  return { hosts, summary, anchors, nowMs, setClockRunning };
}
