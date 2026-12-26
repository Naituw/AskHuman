import { computed, ref, watch, type Ref } from "vue";
import { newTaskOptions } from "../../lib/ipc";
import type { AgentKind, NewTaskOptions } from "../../lib/types";

const preferenceKey = (kind: string, hostId?: string) =>
  hostId && hostId !== "local"
    ? `askhuman.task.model-choice.${hostId}.${kind}`
    : `askhuman.task.model-choice.${kind}`;
interface Preference { model: string | null; effort: string | null }

export interface RemoteTaskSettingsSource {
  isRemote: Ref<boolean>;
  hostId: Ref<string>;
  options: Ref<NewTaskOptions | null>;
}

/** Desktop equivalent of iOS TaskComposer's model preferences and per-form speed / Max choices. */
export function useTaskSettings(kind: Ref<AgentKind | null>, remote?: RemoteTaskSettingsSource) {
  const options = ref<NewTaskOptions | null>(null);
  const loading = ref(false);
  const failed = ref(false);
  const modelId = ref<string | null>(null);
  const effortId = ref<string | null>(null);
  const fast = ref(false);
  const fastWasReset = ref(false);
  const allowMax = ref(false);
  let sequence = 0;
  let inflightForcedAgent: AgentKind | null = null;
  let needsRestore = true;
  let preserveUnavailablePreference = false;

  const model = computed(() => options.value?.models.find(m => m.id === modelId.value));
  const effortChoices = computed(() => (model.value ?? options.value?.default)?.efforts ?? []);
  const defaultEffort = computed(() => (model.value ?? options.value?.default)?.defaultEffort);
  const offersModels = computed(() => !!options.value?.models.length);
  const speedControl = computed(() => kind.value === "codex" && options.value?.speedControl === true);
  const supportsFast = computed(() => speedControl.value && model.value?.fastSupported === true);
  const maxControl = computed(() => kind.value === "cursor" && options.value?.maxControl === true);
  const maxRequired = computed(() => maxControl.value ? (model.value ?? options.value?.default)?.maxRequired : null);
  const maxBlocked = computed(() => maxControl.value && !allowMax.value && maxRequired.value === true);
  const speed = computed(() => speedControl.value ? (fast.value && supportsFast.value ? "fast" : "standard") : undefined);

  function prune() {
    if (modelId.value && !model.value) {
      modelId.value = null;
      effortId.value = null;
      preserveUnavailablePreference = true;
    }
    if (effortId.value && !effortChoices.value.includes(effortId.value)) effortId.value = null;
    if (fast.value && !supportsFast.value) {
      fast.value = false;
      fastWasReset.value = true;
    }
    if (!maxControl.value) allowMax.value = false;
  }

  function restore() {
    if (!kind.value || !needsRestore) return;
    needsRestore = false;
    preserveUnavailablePreference = false;
    try {
      const saved = JSON.parse(
        localStorage.getItem(preferenceKey(kind.value, remote?.hostId.value)) ?? "null",
      ) as Preference | null;
      modelId.value = typeof saved?.model === "string" ? saved.model : null;
      effortId.value = typeof saved?.effort === "string" ? saved.effort : null;
    } catch { modelId.value = null; effortId.value = null; }
  }

  async function reload(forceReload = false) {
    const agent = kind.value;
    if (!forceReload && agent && inflightForcedAgent === agent && !remote?.isRemote.value) return;
    const current = ++sequence;
    inflightForcedAgent = null;
    if (!agent) { options.value = null; loading.value = false; failed.value = false; return; }
    if (remote?.isRemote.value) {
      loading.value = false;
      failed.value = false;
      options.value = remote.options.value;
      if (options.value) {
        restore();
        prune();
      }
      return;
    }
    if (forceReload) inflightForcedAgent = agent;
    loading.value = true;
    failed.value = false;
    try {
      const result = forceReload ? await newTaskOptions(agent, true) : await newTaskOptions(agent);
      if (sequence !== current || remote?.isRemote.value) return;
      options.value = result;
      restore();
      prune();
    } catch {
      if (sequence !== current || remote?.isRemote.value) return;
      failed.value = true;
    } finally {
      if (sequence === current) {
        inflightForcedAgent = null;
        loading.value = false;
      }
    }
  }

  function selectModel(id: string | null) {
    modelId.value = id;
    preserveUnavailablePreference = false;
    prune();
  }

  function selectEffort(id: string | null) {
    effortId.value = id;
    preserveUnavailablePreference = false;
    prune();
  }

  function setFast(enabled: boolean) {
    fast.value = enabled && supportsFast.value;
    fastWasReset.value = false;
  }

  function remember() {
    if (!kind.value || !offersModels.value || preserveUnavailablePreference) return;
    try {
      localStorage.setItem(preferenceKey(kind.value, remote?.hostId.value), JSON.stringify({
        model: model.value?.id ?? null,
        effort: effortChoices.value.includes(effortId.value ?? "") ? effortId.value : null,
      }));
    } catch { /* A storage failure must not prevent an otherwise valid launch. */ }
  }

  function resetTask() {
    inflightForcedAgent = null;
    fast.value = false;
    fastWasReset.value = false;
    allowMax.value = false;
    modelId.value = null;
    effortId.value = null;
    needsRestore = true;
    preserveUnavailablePreference = false;
    if (options.value) { restore(); prune(); }
  }

  watch(kind, () => {
    options.value = null;
    resetTask();
    void reload();
  }, { flush: "sync" });

  if (remote) {
    watch([remote.isRemote, remote.hostId], () => {
      options.value = null;
      resetTask();
      void reload();
    }, { flush: "sync" });
    // Same-host remote catalog refreshes keep valid model/effort/Fast/Max choices via reload() + prune().
    watch(remote.options, () => {
      if (remote.isRemote.value) void reload();
    }, { flush: "sync" });
  }

  return { options, loading, failed, modelId, effortId, model, effortChoices, defaultEffort,
    offersModels, speedControl, supportsFast, fast, fastWasReset, speed, maxControl,
    maxRequired, maxBlocked, allowMax, reload, selectModel, selectEffort, setFast, remember, resetTask };
}
