<script setup lang="ts">
// About and updates: the version, whether a newer one exists, applying it (automatically where
// the platform allows, by hand where it does not), and the release notes.
import { defineAsyncComponent, watch } from "vue";
import { useI18n } from "vue-i18n";
import BrandBadge from "../../setup/BrandBadge.vue";
import { useSettingsContext } from "../context";
import SCallout from "../shell/SCallout.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SRow from "../shell/SRow.vue";

const RenderedMarkdown = defineAsyncComponent(() => import("../../../components/RenderedMarkdown.vue"));
const { t } = useI18n();
const {
  appVersion,
  updateInfo,
  updateChecking,
  updateApplying,
  updatePreparing,
  updateDone,
  manualCommandCopied,
  updateError,
  updateProgress,
  notesHtml,
  loadUpdateNotes,
  currentNotesOpen,
  currentNotesHtml,
  currentNotesLoading,
  currentNotesError,
  toggleCurrentNotes,
  checkUpdate,
  applyUpdate,
  copyManualCommand,
  prepareManualUpdate,
  openReleases,
  onNotesClick,
  restartSettingsNow,
} = useSettingsContext();

watch(updateInfo, loadUpdateNotes, { immediate: true });

// A link that ends in `#check` (`about#about-version#check`, from the application menu's "Check for
// Updates…") does what a click on "Check" does, which is a manual check that asks for a fresh answer.
function onSettingsAction(event: Event) {
  const action = (event as CustomEvent<{ action?: string }>).detail?.action;
  if (action === "check") void checkUpdate(true);
}
</script>

<template>
  <SPageHead :title="t('settings.ui.nav.about')" />

  <SGroup id="about-app">
    <div class="sx-about-head">
      <BrandBadge id="askhuman" label="AskHuman" size="detail" />
      <div class="sx-about-text">
        <div class="sx-about-name">AskHuman</div>
        <div class="sx-about-tag">{{ t("settings.ui.about.tagline", { version: appVersion || "—" }) }}</div>
      </div>
    </div>
  </SGroup>

  <!-- A newer version: automatic where the platform can, a prepared manual update where it cannot. -->
  <SCallout v-if="updateInfo && updateInfo.available" id="manual-update" tone="info" data-testid="update-available">
    <strong>{{ t("settings.about.updateAvailable", { version: updateInfo.latestVersion }) }}</strong>
    <template v-if="updateInfo.applyMode === 'automatic'">{{
      updateDone ? t("settings.about.updatedRestartHint") : t("settings.about.applyAfterAnswer")
    }}</template>
    <template v-else-if="updateInfo.applyMode === 'externallyManaged'">{{
      t("settings.about.externallyManagedHint")
    }}</template>
    <template v-else>{{ t("settings.about.manualUnavailable") }}</template>
    <template v-if="updateInfo.applyMode !== 'externallyManaged'" #action>
      <button
        v-if="updateInfo.applyMode === 'automatic' && !updateDone"
        class="btn btn-primary"
        type="button"
        :disabled="updateApplying"
        @click="applyUpdate"
      >
        {{
          updateApplying
            ? updateProgress > 0
              ? `${t("settings.about.updating")} ${updateProgress}%`
              : t("settings.about.updating")
            : t("settings.about.update")
        }}
      </button>
      <button
        v-else-if="updateInfo.applyMode === 'automatic'"
        class="btn btn-primary"
        type="button"
        @click="restartSettingsNow"
      >
        {{ t("settings.about.restartSettings") }}
      </button>
      <button v-else class="btn btn-primary" type="button" :disabled="updatePreparing" @click="prepareManualUpdate">
        {{ updatePreparing ? t("settings.about.preparingManual") : t("settings.about.prepareManual") }}
      </button>
    </template>
  </SCallout>
  <SCallout v-if="updateError" tone="err" data-testid="update-error">{{ updateError }}</SCallout>

  <SGroup
    v-if="updateInfo && updateInfo.available && updateInfo.applyMode !== 'automatic'"
    id="manual-update-steps"
    :title="t('settings.ui.about.manual')"
    :footer="updateInfo.applyMode === 'externallyManaged' ? undefined : t('settings.about.prepareManualHint')"
  >
    <SRow v-if="updateInfo.applyMode === 'manualNpm'">
      <template #title>
        <code class="sx-code">{{ updateInfo.manualCommand }}</code>
      </template>
      <button class="btn" type="button" @click="copyManualCommand">
        {{ manualCommandCopied ? t("settings.about.commandCopied") : t("settings.about.copyCommand") }}
      </button>
    </SRow>
    <SRow v-else link :title="t('settings.about.openReleasePage')" @click="openReleases" />
  </SGroup>

  <SGroup id="about-version" :title="t('settings.ui.about.update')" @settings-action="onSettingsAction">
    <SRow :title="t('settings.about.currentVersion')">
      <span class="sx-value">{{ appVersion || "—" }}</span>
    </SRow>
    <SRow :title="t('settings.about.latestVersion')">
      <span v-if="updateChecking" class="sx-value">{{ t("settings.about.checking") }}</span>
      <span v-else-if="updateInfo" class="sx-value">
        {{ updateInfo.latestVersion }}<template v-if="!updateInfo.available"> · {{ t("settings.about.upToDate") }}</template>
      </span>
      <span v-else class="sx-value">—</span>
      <button class="btn" type="button" :disabled="updateChecking" @click="checkUpdate(true)">
        {{ t("settings.about.check") }}
      </button>
    </SRow>
    <SRow id="release-notes" :title="t('settings.about.currentNotesTitle')">
      <a class="link" href="#" @click.prevent="toggleCurrentNotes">{{
        currentNotesOpen ? t("settings.about.hideCurrentNotes") : t("settings.about.viewCurrentNotes")
      }}</a>
      <template v-if="currentNotesOpen" #below>
        <p v-if="currentNotesLoading" class="sx-row-sub">{{ t("settings.about.notesLoading") }}</p>
        <p v-else-if="currentNotesError" class="sx-row-sub err">{{ currentNotesError }}</p>
        <RenderedMarkdown
          v-else-if="currentNotesHtml"
          class="release-notes markdown"
          :html="currentNotesHtml"
          @click="onNotesClick"
        />
        <p v-else class="sx-row-sub">{{ t("settings.about.noNotes") }}</p>
      </template>
    </SRow>
  </SGroup>

  <SGroup v-if="updateInfo && updateInfo.available && notesHtml" :title="t('settings.about.releaseNotes')">
    <div class="sx-pad">
      <RenderedMarkdown class="release-notes markdown" :html="notesHtml" @click="onNotesClick" />
    </div>
  </SGroup>

  <SGroup>
    <SRow link :title="t('settings.about.viewAllReleases')" @click="openReleases" />
  </SGroup>
</template>
