<script setup lang="ts">
// The link row to the Agent tasks page, in a group of its own (the IM channels' pages end with it).
import { useSettingsContext } from "./context";
import AgentTasksLinkRow from "./AgentTasksLinkRow.vue";
import SGroup from "./shell/SGroup.vue";

const { supportsAgentTasks } = useSettingsContext();
</script>

<template>
  <SGroup v-if="supportsAgentTasks">
    <AgentTasksLinkRow />
  </SGroup>
</template>
