<script setup lang="ts">
// The general actions of a session's menus (sessionTools.ts): the windows that show the session, then the folder and the
// terminal of its project and its id. It fills the slot of a menu (InboxRowMenu), as the items of a mark do, and only reports
// the choice: which of them apply is the caller's to say, and the page knows how to open each one.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { desktopPlatform } from "../../lib/platform";
import { SESSION_TOOL_GROUPS, type SessionTool } from "./sessionTools";

const props = defineProps<{ tools: readonly SessionTool[] }>();
const emit = defineEmits<{ choose: [tool: SessionTool] }>();
const { t } = useI18n();

const groups = computed(() => SESSION_TOOL_GROUPS.map(group => group.filter(tool => props.tools.includes(tool))).filter(group => group.length));
// The icons of the page's own buttons (the list's tools, the folder chip) where it has one for the same thing.
const ICONS: Record<SessionTool, string> = {
  console: "M4 6h16a1 1 0 011 1v11a1 1 0 01-1 1H4a1 1 0 01-1-1V7a1 1 0 011-1ZM12 6V3M8 11v2m8-2v2M1 11v4m22-4v4",
  history: "M2.75 8.75a9.8 9.8 0 1 1 .82 8.25M2.75 4.5v4.25H7M12 7.5V12l3.25 2",
  todos: "M3 6l2 2 3-4m4 2h9M3 13l2 2 3-4m4 2h9M3 20l2 2 3-4m4 2h9",
  folder: "M3 7V5a1 1 0 011-1h6l2 3h8a1 1 0 011 1v11H3ZM3 10h18",
  terminal: "m4 17 6-6-6-6M12 19h8",
  copyId: "M10 8h9a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-9a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2ZM16 8V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h3",
};
const label = (tool: SessionTool) => t(tool === "folder" ? `popup.sessionTools.folder.${desktopPlatform}` : `popup.sessionTools.${tool}`);
</script>

<template>
  <template v-for="(group, index) in groups" :key="index">
    <div v-if="index > 0" class="irm-separator" role="separator" />
    <button v-for="tool in group" :key="tool" class="irm-item" type="button" role="menuitem" :data-session-tool="tool" @click="emit('choose', tool)">
      <svg viewBox="0 0 24 24" aria-hidden="true"><path :d="ICONS[tool]" /></svg>
      {{ label(tool) }}
    </button>
  </template>
</template>
