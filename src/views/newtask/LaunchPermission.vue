<script setup lang="ts">
import { useI18n } from "vue-i18n";
import "../../styles/workspace-shared.css";
import "./newtask.css";

defineProps<{
  permissionPrompt: string;
  modelValue: string | null;
}>();
const emit = defineEmits<{ "update:modelValue": [value: string] }>();
const { t } = useI18n();
</script>

<template>
  <section class="nt-section">
    <span class="nt-label">{{ t("newTask.permissionLabel") }}</span>
    <div v-if="permissionPrompt === 'ask'" class="nt-choices">
      <button
        type="button"
        class="nt-choice"
        :class="{ active: modelValue === 'agent-default' }"
        @click="emit('update:modelValue', 'agent-default')"
      >
        <span class="nt-radio" :class="{ on: modelValue === 'agent-default' }" />
        <span class="nt-choice-text">
          {{ t("newTask.permissionAgentDefault") }}
          <span class="nt-choice-sub">{{ t("newTask.permissionAgentDefaultDesc") }}</span>
        </span>
      </button>
      <button
        type="button"
        class="nt-choice danger"
        :class="{ active: modelValue === 'yolo' }"
        @click="emit('update:modelValue', 'yolo')"
      >
        <span class="nt-radio" :class="{ on: modelValue === 'yolo' }" />
        <span class="nt-choice-text">
          {{ t("newTask.permissionYolo") }}
          <span class="nt-badge-danger">{{ t("newTask.permissionYoloBadge") }}</span>
          <span class="nt-choice-sub">{{ t("newTask.permissionYoloDesc") }}</span>
        </span>
      </button>
    </div>
    <p v-else class="nt-permission-fixed">
      {{
        permissionPrompt === "yolo"
          ? t("newTask.permissionYolo")
          : t("newTask.permissionAgentDefault")
      }}
      <span v-if="permissionPrompt === 'yolo'" class="nt-badge-danger">
        {{ t("newTask.permissionYoloBadge") }}
      </span>
    </p>
  </section>
</template>
