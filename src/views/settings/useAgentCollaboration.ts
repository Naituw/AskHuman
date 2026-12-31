import { computed, ref } from "vue";
import { saveAgentCollaborationSettings } from "../../lib/ipc";
import type { AgentCollaborationConfig, AgentId, CollabPolicy } from "../../lib/types";
import { useSettingsContext } from "./context";

export function useAgentCollaboration() {
  const { config, rebaseDedicated } = useSettingsContext();
  const pending = ref<AgentCollaborationConfig>();
  const error = ref("");
  const settings = computed(() => pending.value ?? config.value?.agentCollaboration);
  const busy = computed(() => Boolean(pending.value));

  async function save(change: Partial<AgentCollaborationConfig>): Promise<void> {
    if (!config.value || !settings.value || pending.value) return;
    error.value = "";
    const previous = settings.value;
    pending.value = { ...previous, ...change };
    try {
      const saved = await saveAgentCollaborationSettings(pending.value, previous);
      rebaseDedicated("agentCollaboration", saved);
    } catch (reason) {
      error.value = String(reason);
    } finally {
      pending.value = undefined;
    }
  }

  function setTarget(agent: AgentId, value: CollabPolicy | ""): Promise<void> {
    if (!settings.value) return Promise.resolve();
    const targets = { ...settings.value.targets };
    if (value) targets[agent] = value;
    else delete targets[agent];
    return save({ targets });
  }

  function removePair(key: string): Promise<void> {
    if (!settings.value) return Promise.resolve();
    const pairs = { ...settings.value.pairs };
    delete pairs[key];
    return save({ pairs });
  }

  function clearPairs(): Promise<void> {
    return save({ pairs: {} });
  }

  return { settings, busy, error, save, setTarget, removePair, clearPairs };
}
