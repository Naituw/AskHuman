<script setup lang="ts">
// The general actions of a session's menus (sessionTools.ts): the windows that show the session, then the folder and the
// terminal of its project and its id. It fills the slot of a menu (InboxRowMenu), as the items of a mark do, and only reports
// the choice: which of them apply is the caller's to say, and the page knows how to open each one.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { desktopPlatform } from "../../lib/platform";
import { SESSION_TOOL_GROUPS, SESSION_TOOL_ICONS, type SessionTool } from "./sessionTools";

const props = defineProps<{ tools: readonly SessionTool[] }>();
const emit = defineEmits<{ choose: [tool: SessionTool] }>();
const { t } = useI18n();

const groups = computed(() => SESSION_TOOL_GROUPS.map(group => group.filter(tool => props.tools.includes(tool))).filter(group => group.length));
const label = (tool: SessionTool) => t(tool === "folder" ? `popup.sessionTools.folder.${desktopPlatform}` : `popup.sessionTools.${tool}`);
</script>

<template>
  <template v-for="(group, index) in groups" :key="index">
    <div v-if="index > 0" class="irm-separator" role="separator" />
    <button v-for="tool in group" :key="tool" class="irm-item" type="button" role="menuitem" :data-session-tool="tool" @click="emit('choose', tool)">
      <svg viewBox="0 0 24 24" aria-hidden="true"><path :d="SESSION_TOOL_ICONS[tool]" /></svg>
      {{ label(tool) }}
    </button>
  </template>
</template>
