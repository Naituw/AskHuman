import { computed, nextTick, ref, useId, watch, type Ref } from "vue";
import type { AgentKind, TaskSkillsResult } from "../../lib/types";
import type { RemoteTaskSkills } from "../../lib/desktopV7";
import type SkillPickerPopover from "./SkillPickerPopover.vue";
import { extractSlashQuery, removeSlashQuery, type SlashQuery } from "./slashQuery";
import { useTaskSkills } from "./useTaskSkills";

export interface UseNewTaskSkillsDeps {
  selectedProject: Ref<string>;
  selectedKind: Ref<AgentKind | null>;
  targetHost: Ref<string>;
  inputText: Ref<string>;
  taskInput: Ref<HTMLTextAreaElement | undefined>;
  skillButton: Ref<HTMLButtonElement | undefined>;
  skillPicker: Ref<InstanceType<typeof SkillPickerPopover> | undefined>;
  selectedAgentLabel: Readonly<Ref<string | undefined>>;
  closeMenu: () => void;
  sendRemoteSkillsOp: (body: {
    reqId: string;
    workspaceId: string;
    agentKind: AgentKind;
    forceReload?: boolean;
  }) => Promise<RemoteTaskSkills>;
  t: (key: string, params?: Record<string, unknown>) => string;
}

export function useNewTaskSkills(deps: UseNewTaskSkillsDeps) {
  async function fetchRemoteSkills(
    workspaceId: string,
    agentKind: AgentKind,
    forceReload?: boolean,
  ): Promise<TaskSkillsResult> {
    const reqId = crypto.randomUUID();
    const res = await deps.sendRemoteSkillsOp({
      reqId, workspaceId, agentKind, ...(forceReload ? { forceReload: true } : {}),
    });
    if (res.status !== "ok") {
      throw new Error(res.reason || res.status);
    }
    return {
      deliveryMode: res.deliveryMode,
      skills: res.skills ?? [],
      truncated: !!res.truncated,
    };
  }

  const {
    catalog, loading: skillsLoading, failed: skillsFailed, deliveryMode, truncated,
    selectedSkills, chipItems, hasUnavailable, addSkill, removeSkill, clearSkills, reload: reloadSkills,
  } = useTaskSkills(deps.selectedProject, deps.selectedKind, {
    hostId: deps.targetHost,
    fetchRemote: fetchRemoteSkills,
  });
  const skillListId = useId();
  const browseSkills = ref(false);
  const slashQuery = ref<SlashQuery | null>(null);
  const pickerAnchor = computed(() => browseSkills.value ? deps.skillButton.value : slashQuery.value ? deps.taskInput.value : undefined);
  const deliveryHint = computed(() => {
    if (deliveryMode.value === "firstNativeRestGuided" && selectedSkills.value.length >= 2) {
      const agent = deps.selectedAgentLabel.value;
      return deps.t("newTask.skills.firstNative", { agent });
    }
    if (deliveryMode.value === "guidedAll" && selectedSkills.value.length) return deps.t("newTask.skills.guided");
    return "";
  });

  let dismissedSlashQuery: SlashQuery | null = null;
  let composing = false;
  let imeKeydown = false;

  function dismissSkillPicker(restoreFocus = false) {
    const anchor = pickerAnchor.value;
    if (slashQuery.value) dismissedSlashQuery = slashQuery.value;
    browseSkills.value = false;
    slashQuery.value = null;
    if (restoreFocus) anchor?.focus({ preventScroll: true });
  }

  watch([deps.selectedProject, deps.selectedKind], () => dismissSkillPicker());

  function syncSlashQuery(event?: Event) {
    const input = deps.taskInput.value;
    if (!input || !deps.selectedKind.value || browseSkills.value || composing || imeKeydown || (event as InputEvent | undefined)?.isComposing) return;
    const match = extractSlashQuery(input.value, input.selectionStart, input.selectionEnd);
    if (match && dismissedSlashQuery?.start === match.start && dismissedSlashQuery.end === match.end && dismissedSlashQuery.query === match.query) return;
    dismissedSlashQuery = null;
    if (match) deps.closeMenu();
    slashQuery.value = match;
  }

  function onCompositionStart() {
    composing = true;
    slashQuery.value = null;
  }

  function onCompositionEnd() {
    composing = false;
    imeKeydown = false;
    syncSlashQuery();
  }

  function onInputKeyup(event: KeyboardEvent) {
    imeKeydown = false;
    if (event.isComposing || event.keyCode === 229) return;
    if (["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown"].includes(event.key)) syncSlashQuery();
  }

  function toggleSkillPicker() {
    const open = !browseSkills.value;
    deps.closeMenu();
    dismissSkillPicker();
    browseSkills.value = open;
  }

  async function pickSkill(name: string) {
    if (!addSkill(name) && !selectedSkills.value.includes(name)) return;
    const match = slashQuery.value;
    const input = deps.taskInput.value;
    if (!match || !input) return;

    const next = removeSlashQuery(input.value, match);
    dismissSkillPicker();
    deps.inputText.value = next.text;
    await nextTick();
    input.focus({ preventScroll: true });
    input.setSelectionRange(next.caret, next.caret);
  }

  function handleSkillInputKeydown(e: KeyboardEvent): boolean {
    imeKeydown = e.isComposing || e.keyCode === 229;
    if (composing || imeKeydown) return true;
    if (slashQuery.value && deps.skillPicker.value?.handleKeydown(e)) return true;
    return false;
  }

  function resetSkillsForPreselect(): void {
    clearSkills();
    dismissSkillPicker();
    dismissedSlashQuery = null;
  }

  return {
    catalog,
    skillsLoading,
    skillsFailed,
    deliveryMode,
    truncated,
    selectedSkills,
    chipItems,
    hasUnavailable,
    addSkill,
    removeSkill,
    clearSkills,
    reloadSkills,
    skillListId,
    browseSkills,
    slashQuery,
    pickerAnchor,
    deliveryHint,
    dismissSkillPicker,
    syncSlashQuery,
    onCompositionStart,
    onCompositionEnd,
    onInputKeyup,
    toggleSkillPicker,
    pickSkill,
    handleSkillInputKeydown,
    resetSkillsForPreselect,
  };
}
