import { ref, watch } from "vue";
import { sessionTitleTimeline } from "./ipc";
import type { SessionTitlePeriod } from "./types";

/**
 * The titles one session has had, loaded again whenever its title changes. The daemon files a title in the history before it
 * announces it, so a title that has just arrived is already in the list. A session that is unknown, or a read that fails,
 * leaves the list empty: the title history is an extra, never a requirement.
 */
export function useSessionTitleTimeline(source: {
  agentKind: () => string | null | undefined;
  sessionId: () => string | null | undefined;
  /** The title now showing; a change means the history grew. */
  title: () => string | null | undefined;
  enabled?: () => boolean;
}) {
  const periods = ref<SessionTitlePeriod[]>([]);
  let sequence = 0;

  async function load() {
    const mine = ++sequence;
    const kind = source.agentKind()?.trim();
    const sessionId = source.sessionId()?.trim();
    if (!kind || !sessionId || source.enabled?.() === false) {
      periods.value = [];
      return;
    }
    try {
      const next = await sessionTitleTimeline(kind, sessionId);
      if (mine === sequence) periods.value = Array.isArray(next) ? next : [];
    } catch {
      if (mine === sequence) periods.value = [];
    }
  }

  watch(
    () => [source.agentKind(), source.sessionId(), source.title(), source.enabled?.() ?? true],
    () => void load(),
    { immediate: true },
  );
  return { periods, reload: load };
}
