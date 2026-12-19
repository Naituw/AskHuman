import { shallowRef, type Ref } from "vue";
import type { indexHistorySessions } from "../../lib/history";
import { resolveHistorySessionTitles, resolveHistoryTitleTimelines } from "../../lib/ipc";
import type { SessionTitlePeriod } from "../../lib/types";
import type { TimelineMap } from "./titleMatch";

function unchanged<T>(previous: Readonly<Record<string, T>>, next: Record<string, T>, equal: (a: T, b: T) => boolean) {
  const keys = Object.keys(next);
  return keys.length === Object.keys(previous).length &&
    keys.every(key => key in previous && equal(previous[key], next[key]));
}

function samePeriods(a: readonly SessionTitlePeriod[], b: readonly SessionTitlePeriod[]) {
  return a.length === b.length && a.every((p, i) => {
    const q = b[i];
    return p.title === q.title && p.src === q.src && p.fromMs === q.fromMs && p.toMs === q.toMs && p.requests === q.requests;
  });
}

export function useHistoryTitles(sessions: Readonly<Ref<ReturnType<typeof indexHistorySessions>>>) {
  const sessionTitles = shallowRef<Record<string, string>>({});
  const titleTimelines = shallowRef<TimelineMap>({});
  let lastRefresh = 0;
  let running = false;
  let dirty = false;

  async function refreshTitles(reason: "entries" | "change" | "focus") {
    if (reason === "focus" && Date.now() - lastRefresh < 2000) return;
    if (running) {
      // A rename during a read needs one fresh snapshot, even if several notifications arrived.
      if (reason !== "focus") dirty = true;
      return;
    }
    running = true;
    do {
      dirty = false;
      const { requests, timelineRequests } = sessions.value;
      lastRefresh = Date.now();
      // Each lookup is best effort. Publish the two results together so filtering sees one change.
      const [titles, timelines] = await Promise.all([
        requests.length ? resolveHistorySessionTitles(requests, true).catch(() => null) : [],
        timelineRequests.length ? resolveHistoryTitleTimelines(timelineRequests).catch(() => null) : [],
      ]);
      if (dirty) continue;
      if (titles) {
        const next: Record<string, string> = {};
        for (const { token, title } of titles) if (title.trim()) next[token] = title.trim();
        if (!unchanged(sessionTitles.value, next, Object.is)) sessionTitles.value = next;
      }
      if (timelines) {
        const next: Record<string, SessionTitlePeriod[]> = {};
        for (const { token, periods } of timelines) next[token] = periods;
        if (!unchanged(titleTimelines.value, next, samePeriods)) titleTimelines.value = next;
      }
    } while (dirty);
    running = false;
  }

  return { sessionTitles, titleTimelines, refreshTitles };
}
