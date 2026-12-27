<script setup lang="ts">
// The selected connection, its test, and the settings that rarely
// change. One form for step 1 and for the "Connection settings" of a finished setup
// (docs/specs/ios-setup-experience.md §4.3). The password is always typed here, by the person.
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import DeviceIconPicker from "../../components/DeviceIconPicker.vue";
import { useSettingsContext } from "./context";
import { IOS_DIRECT_DEFAULT_PORT } from "./iosBrokers";
import SPill from "./shell/SPill.vue";
import { injectIosChannel } from "./iosChannelContext";

// `showExport`: the finished setup also offers the connection string for another Mac.
defineProps<{ showExport?: boolean }>();

const { t } = useI18n();
const { persist, secretsPresent, SECRET_PLACEHOLDER, clearSecret } = useSettingsContext();
const {
  ios,
  isDirectMode,
  state,
  setLocalMacIcon,
  defaultRelayUrl,
  relayMode,
  setRelayMode,
  testing,
  testMessage,
  testTone,
  testRelay,
  testWarnings,
  testHint,
  runTest,
  importText,
  connectionMessage,
  connectionError,
  importConnection,
  exportConnection,
} = injectIosChannel();

const portDraft = ref("");
watch(
  () => ios.value.directPort,
  (port) => { portDraft.value = port ? String(port) : ""; },
  { immediate: true },
);

const invalidPort = computed(() => {
  const text = portDraft.value.trim();
  return text !== "" && (!/^\d+$/.test(text) || Number(text) > 65535);
});

async function savePort() {
  if (invalidPort.value) return;
  const port = Number(portDraft.value.trim());
  if (port === ios.value.directPort) return;
  ios.value.directPort = port;
  await persist();
}

const importOpen = ref(false);
const providerSummary = computed(() => {
  const { apns, fcm } = testRelay.value;
  const status = (name: string, ready?: boolean) => ready == null ? "" :
    t(ready ? "settings.channels.ios.providerReady" : "settings.channels.ios.providerMissing", { name });
  return [status("APNs", apns), status("FCM", fcm)].filter(Boolean).join(" · ");
});

async function doImport() {
  await importConnection(t("settings.channels.ios.importDone"));
  if (!connectionError.value) importOpen.value = false;
}
</script>

<template>
  <div class="ios-form">
    <template v-if="isDirectMode">
      <div v-if="state?.via === 'direct' && state.connected" class="ios-notice info" data-testid="ios-listener">
        <div class="row">
          {{ t("settings.channels.ios.direct.listening", { port: state.directPort }) }}
          <SPill v-if="state.bonjour" tone="ok" dot>{{ t("settings.channels.ios.direct.bonjour") }}</SPill>
        </div>
        <div v-if="state.directHosts?.length" class="card-desc">{{ state.directHosts.join(" · ") }}</div>
      </div>
      <div class="field">
        <label>{{ t("settings.channels.ios.direct.host") }}</label>
        <input
          class="input"
          v-model.trim="ios.directHost"
          spellcheck="false"
          placeholder="my-mac.tailnet.ts.net"
          data-testid="ios-direct-host"
          @change="persist"
        />
        <p class="card-desc">{{ t("settings.channels.ios.direct.hostHint") }}</p>
      </div>
      <div class="field">
        <label>{{ t("settings.channels.ios.direct.port") }}</label>
        <input
          class="input"
          inputmode="numeric"
          v-model="portDraft"
          :aria-invalid="invalidPort"
          :placeholder="String(IOS_DIRECT_DEFAULT_PORT)"
          data-testid="ios-direct-port"
          @change="savePort"
          @blur="savePort"
        />
        <p v-if="invalidPort" class="result err">{{ t("settings.channels.ios.direct.portError") }}</p>
        <p v-else class="card-desc">{{ t("settings.channels.ios.direct.portHint", { port: IOS_DIRECT_DEFAULT_PORT }) }}</p>
      </div>
    </template>
    <template v-else>
      <div class="field">
        <label>{{ t("settings.channels.ios.host") }}</label>
        <input
          class="input"
          v-model="ios.host"
          spellcheck="false"
          :placeholder="t('settings.channels.ios.hostPlaceholder')"
          data-testid="ios-host"
          @change="persist"
        />
      </div>
      <div class="ios-ports">
        <div class="field">
          <label>{{ t("settings.channels.ios.port") }}</label>
          <input class="input" type="number" v-model.number="ios.port" @change="persist" />
        </div>
        <div class="field">
          <label>{{ t("settings.channels.ios.wsPort") }}</label>
          <input class="input" type="number" v-model.number="ios.wsPort" @change="persist" />
        </div>
      </div>
      <div class="field">
        <label>{{ t("settings.channels.ios.username") }}</label>
        <input class="input" v-model="ios.username" spellcheck="false" data-testid="ios-username" @change="persist" />
      </div>
      <div class="field">
        <label>{{ t("settings.channels.ios.password") }}</label>
        <div class="row">
          <input
            class="input"
            style="flex: 1"
            type="password"
            :placeholder="secretsPresent.iosBrokerPassword ? SECRET_PLACEHOLDER : ''"
            v-model="ios.password"
            data-testid="ios-password"
            @change="persist"
          />
          <button
            v-if="secretsPresent.iosBrokerPassword"
            class="btn"
            type="button"
            @click="clearSecret('iosBroker')"
          >
            {{ t("settings.channels.clearSecret") }}
          </button>
        </div>
      </div>
    </template>

    <div class="row ios-form-actions">
      <button class="btn" type="button" :disabled="testing || (isDirectMode && invalidPort)" data-testid="ios-test" @click="runTest">
        {{ testing ? t("settings.channels.testing") : t(isDirectMode ? "settings.channels.ios.direct.check" : "settings.channels.testConnection") }}
      </button>
      <button v-if="!isDirectMode" class="btn" type="button" data-testid="ios-import-open" @click="importOpen = !importOpen">
        {{ t("settings.channels.ios.importOpen") }}
      </button>
      <button
        v-if="!isDirectMode && showExport"
        class="btn"
        type="button"
        data-testid="ios-export"
        @click="exportConnection(t('settings.channels.ios.exportDone'))"
      >
        {{ t("settings.channels.ios.exportButton") }}
      </button>
      <span class="spacer"></span>
    </div>
    <p v-if="testMessage" class="result" :class="testTone" data-testid="ios-test-result">
      {{ testMessage }}
    </p>
    <p v-if="providerSummary" class="ios-subdesc" data-testid="ios-test-providers">{{ providerSummary }}</p>
    <p v-if="testHint" class="ios-test-hint">
      {{ t(`settings.channels.ios.broker.${testHint.broker}.hint.${testHint.kind}`) }}
    </p>
    <p v-for="warning in testWarnings" :key="warning" class="result warn">{{ warning }}</p>

    <div v-if="!isDirectMode && importOpen" class="field ios-import">
      <label>{{ t("settings.channels.ios.importLabel") }}</label>
      <div class="row">
        <input
          class="input"
          style="flex: 1"
          v-model="importText"
          spellcheck="false"
          :placeholder="t('settings.channels.ios.importPlaceholder')"
          data-testid="ios-import-input"
          @keydown.enter.prevent="doImport"
        />
        <button class="btn" type="button" :disabled="!importText.trim()" data-testid="ios-import" @click="doImport">
          {{ t("settings.channels.ios.importButton") }}
        </button>
      </div>
    </div>
    <p v-if="!isDirectMode && connectionMessage" class="result" :class="connectionError ? 'err' : 'ok'">
      {{ connectionMessage }}
    </p>

    <details class="ios-more">
      <summary>{{ t("settings.channels.ios.moreSettings") }}</summary>
      <div class="field ios-relay">
        <label>{{ t(defaultRelayUrl ? "settings.channels.ios.relayTitle" : "settings.channels.ios.relayUrl") }}</label>
        <!-- Only a build with a public relay offers the choice; otherwise it is just the address. -->
        <select
          v-if="defaultRelayUrl"
          class="select ios-relay-mode"
          :value="relayMode"
          @change="setRelayMode(($event.target as HTMLSelectElement).value === 'own' ? 'own' : 'public')"
        >
          <option value="public">{{ t("settings.channels.ios.relayPublic") }}</option>
          <option value="own">{{ t("settings.channels.ios.relayOwn") }}</option>
        </select>
        <p v-if="defaultRelayUrl && relayMode === 'public'" class="card-desc ios-relay-note">
          {{ t("settings.channels.ios.relayPublicNote") }}
        </p>
        <input
          v-if="!defaultRelayUrl || relayMode === 'own'"
          class="input"
          v-model="ios.relayUrl"
          spellcheck="false"
          :placeholder="defaultRelayUrl ? t('settings.channels.ios.relayOwnPlaceholder') : ''"
          @change="persist"
        />
        <!-- An empty address still means the public relay, so say so while "own" has none yet. -->
        <p v-if="defaultRelayUrl && relayMode === 'own' && !ios.relayUrl.trim()" class="card-desc ios-relay-pending">
          {{ t("settings.channels.ios.relayOwnEmpty") }}
        </p>
      </div>
      <div class="field">
        <label>{{ t("settings.channels.ios.macName") }}</label>
        <input
          class="input"
          v-model="ios.macName"
          :placeholder="t('settings.channels.ios.macNamePlaceholder')"
          @change="persist"
        />
      </div>
      <div class="field">
        <label>{{ t("settings.channels.ios.macIcon") }}</label>
        <DeviceIconPicker
          :model-value="ios.macIcon ?? ''"
          :default-icon="state?.detectedMacIcon ?? state?.macIcon ?? null"
          default-kind="detected"
          fallback="imac"
          testid="ios-form-mac-icon"
          @select="setLocalMacIcon"
        />
      </div>
    </details>
  </div>
</template>
