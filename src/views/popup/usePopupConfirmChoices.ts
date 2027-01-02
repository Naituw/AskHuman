import { computed, ref, type Ref } from "vue";
import type { ConfirmChoice, ConfirmRequest } from "../../lib/types";

interface UsePopupConfirmChoicesDeps {
  confirmRequest: Readonly<Ref<ConfirmRequest | null>>;
  confirmChoiceIndex: Ref<number | null>;
  submitting: Readonly<Ref<boolean>>;
}

export function usePopupConfirmChoices(deps: UsePopupConfirmChoicesDeps) {
  const { confirmRequest, confirmChoiceIndex, submitting } = deps;

  const selectedConfirmChoice = computed(() =>
    confirmChoiceIndex.value === null
      ? null
      : confirmRequest.value?.choices[confirmChoiceIndex.value] ?? null
  );
  const confirmInput = computed(() => confirmRequest.value?.presentation.input ?? null);
  const showConfirmInput = computed(() => {
    const input = confirmInput.value;
    const selectedId = selectedConfirmChoice.value?.id;
    if (!input || !selectedId) return false;
    return (
      Boolean(input.alwaysVisible) ||
      selectedId === input.visibleWhenActionId ||
      Boolean(input.visibleWhenActionIds?.includes(selectedId))
    );
  });

  // A single level selector controls all variant groups (D51).
  // Each group occupies one row and submits the active choice's original wire index.
  const confirmVariantLevel = ref(0);

  const confirmVariantGroups = computed(() => {
    const groups = new Map<
      string,
      {
        level: number;
        index: number;
        levelLabel: string;
        segmentLabel: string;
        recommended: boolean;
      }[]
    >();
    (confirmRequest.value?.choices ?? []).forEach((choice, index) => {
      const variant = choice.variant;
      if (!variant) return;
      const list = groups.get(variant.group) ?? [];
      list.push({
        level: variant.level,
        index,
        levelLabel: variant.levelLabel,
        segmentLabel: variant.segmentLabel || variant.levelLabel,
        recommended: variant.recommended,
      });
      groups.set(variant.group, list);
    });
    for (const list of groups.values()) list.sort((a, b) => a.level - b.level);
    return groups;
  });

  // The hook guarantees identical levels across groups, so use the first group's labels.
  const confirmVariantLevels = computed(() => {
    const first:
      | {
          level: number;
          levelLabel: string;
          segmentLabel: string;
          recommended: boolean;
        }[]
      | undefined =
      confirmVariantGroups.value.values().next().value;
    return first && first.length > 1
      ? first.map((entry) => ({
          level: entry.level,
          label: entry.segmentLabel,
          prefixLabel: entry.levelLabel,
          recommended: entry.recommended,
        }))
      : [];
  });

  const confirmVariantRecommendedLevel = computed(
    () =>
      confirmVariantLevels.value.find((entry) => entry.recommended)?.level ??
      confirmVariantLevels.value[0]?.level ??
      0,
  );

  // Show each group at its first choice's position using the active level's choice.
  const confirmRows = computed(() => {
    const choices = confirmRequest.value?.choices ?? [];
    const rows: { index: number; choice: ConfirmChoice; group?: string }[] = [];
    const seen = new Set<string>();
    choices.forEach((choice, index) => {
      const variant = choice.variant;
      if (!variant) {
        rows.push({ index, choice });
        return;
      }
      if (seen.has(variant.group)) return;
      seen.add(variant.group);
      const entries = confirmVariantGroups.value.get(variant.group) ?? [];
      const active =
        entries.find((entry) => entry.level === confirmVariantLevel.value) ??
        entries[0];
      if (active) {
        rows.push({ index: active.index, choice: choices[active.index], group: variant.group });
      }
    });
    return rows;
  });

  function selectConfirmVariantLevel(level: number) {
    if (submitting.value || level === confirmVariantLevel.value) return;
    const previousGroup = selectedConfirmChoice.value?.variant?.group;
    confirmVariantLevel.value = level;
    // Keep the selected group active when switching levels.
    if (previousGroup) {
      const entries = confirmVariantGroups.value.get(previousGroup) ?? [];
      const target = entries.find((entry) => entry.level === level);
      if (target) confirmChoiceIndex.value = target.index;
    }
  }

  function selectConfirmChoice(index: number) {
    if (!submitting.value) confirmChoiceIndex.value = index;
  }

  const confirmChoiceTexts = computed(() =>
    confirmRows.value.map((row) => {
      const d = row.choice.description?.trim();
      return d ? `${row.choice.label}\n${d}` : row.choice.label;
    }),
  );

  return {
    confirmInput,
    showConfirmInput,
    confirmRows,
    confirmVariantLevel,
    confirmVariantLevels,
    confirmVariantRecommendedLevel,
    selectConfirmVariantLevel,
    selectConfirmChoice,
    confirmChoiceTexts,
  };
}
