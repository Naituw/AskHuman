<script lang="ts">
import type { Component } from "vue";
import { listen } from "@tauri-apps/api/event";
import { applyLanguage } from "./i18n";
import { applyTheme, applyWindowMaterial } from "./lib/theme";
import type { ThemeMode, WindowEffect } from "./lib/types";

// The legacy index.html routes use the same loaders without bringing Popup into this entry.
export function secondaryViewLoader(view: string): (() => Promise<{ default: Component }>) | undefined {
  switch (view) {
    case "settings": return () => import("./views/SettingsView.vue");
    case "history": return () => import("./views/HistoryView.vue");
    case "agents": return () => import("./views/AgentsView.vue");
    case "todos": return () => import("./views/TodosView.vue");
    case "newtask": return () => import("./views/NewTaskView.vue");
    case "forktask": return () => import("./views/ForkTaskView.vue");
    case "interject": return () => import("./views/InterjectView.vue");
    case "setup": return () => import("./views/SetupView.vue");
    case "development":
      return import.meta.env.VITE_ASKHUMAN_DEV_WORKBENCH === "1"
        ? () => import("./views/DevelopmentView.vue") : undefined;
    case "popup-mini": return () => import("./views/popup/InboxMiniView.vue");
    case "popup-flight": return () => import("./views/popup/InboxFlightView.vue");
    case "away-capsule": return () => import("./views/AwayCapsuleView.vue");
  }
}

export function prepareWindow(view: string, params: URLSearchParams) {
  const effect = params.get("effect");
  if (document.documentElement.classList.contains("macos") &&
      (effect === "glass" || effect === "blur" || effect === "solid")) {
    applyWindowMaterial(effect);
  }
  void listen<WindowEffect>("window-effect-changed", ({ payload }) => applyWindowMaterial(payload));
  // The empty inbox and notification have no active question to apply preferences.
  if (view === "popup-inbox" || view === "popup-mini") {
    const theme = params.get("theme");
    applyTheme(theme === "light" || theme === "dark" ? theme : "system");
    void listen<{ theme?: ThemeMode; language?: string }>("settings-updated", ({ payload }) => {
      if (payload.theme) applyTheme(payload.theme);
      if (payload.language) applyLanguage(payload.language);
    });
  }
}
</script>

<script setup lang="ts">
defineProps<{ viewComponent: Component }>();
</script>

<template>
  <component :is="viewComponent" />
</template>
