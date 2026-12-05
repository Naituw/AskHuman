import { computed, ref, watch, type Ref } from "vue";
import { newTaskSkills } from "../../lib/ipc";
import type { AgentKind, TaskSkillItem, TaskSkillsResult } from "../../lib/types";

export const MAX_TASK_SKILLS = 8;

interface SkillChip {
  name: string;
  status: "checking" | "available" | "unavailable";
  skill?: TaskSkillItem;
}

export function useTaskSkills(
  workspace: Ref<string>,
  kind: Ref<AgentKind | null>,
  options?: {
    hostId?: Ref<string>;
    fetchRemote?: (workspace: string, kind: AgentKind, forceReload?: boolean) => Promise<TaskSkillsResult>;
  },
) {
  const result = ref<TaskSkillsResult | null>(null);
  const loading = ref(false);
  const failed = ref(false);
  const selectedSkills = ref<string[]>([]);
  let sequence = 0;

  const catalog = computed(() => result.value?.skills ?? []);
  const deliveryMode = computed(() => result.value?.deliveryMode ?? null);
  const truncated = computed(() => result.value?.truncated ?? false);
  const chipItems = computed<SkillChip[]>(() => selectedSkills.value.map((name) => {
    const skill = catalog.value.find((item) => item.name === name);
    return { name, skill, status: skill ? "available" : result.value ? "unavailable" : "checking" };
  }));
  const hasUnavailable = computed(() => chipItems.value.some((item) => item.status === "unavailable"));

  async function reload(forceReload?: boolean) {
    const current = ++sequence;
    const agent = kind.value;
    const path = workspace.value;
    const host = options?.hostId?.value ?? "local";
    result.value = null;
    failed.value = false;
    loading.value = !!path && !!agent;
    if (!path || !agent) return;

    try {
      const response =
        host !== "local" && options?.fetchRemote
          ? await options.fetchRemote(path, agent, forceReload)
          : await newTaskSkills(path, agent, forceReload);
      if (current === sequence) result.value = response;
    } catch {
      if (current === sequence) failed.value = true;
    } finally {
      if (current === sequence) loading.value = false;
    }
  }

  function addSkill(name: string): boolean {
    if (selectedSkills.value.length >= MAX_TASK_SKILLS || selectedSkills.value.includes(name)) return false;
    selectedSkills.value = [...selectedSkills.value, name];
    return true;
  }

  function removeSkill(name: string) {
    selectedSkills.value = selectedSkills.value.filter((selected) => selected !== name);
  }

  function clearSkills() {
    selectedSkills.value = [];
  }

  if (options?.hostId) {
    watch([options.hostId, workspace, kind], () => void reload(), { immediate: true, flush: "sync" });
  } else {
    watch([workspace, kind], () => void reload(), { immediate: true, flush: "sync" });
  }

  return {
    catalog, loading, failed, deliveryMode, truncated, selectedSkills, chipItems, hasUnavailable,
    addSkill, removeSkill, clearSkills, reload,
  };
}
