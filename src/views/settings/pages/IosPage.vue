<script setup lang="ts">
// The multi-device page (the phone app and other Macs; docs/specs/ios-setup-experience.md): one page from
// "turn it on" to a working phone. What it shows follows facts the Mac already knows (useIosSetup.ts),
// in three forms:
//   off     one line about the channel and the two ways to begin
//   setup   a three-step guide: choose a connection, install the app, pair a phone
//   ready   set up with a phone paired: the guide is one line plus a test question, and the
//           usual sections follow (a broker that is down for now shows in the tag and that line,
//           and does not take the page back to the steps)
// The state of the gateway, the pairing and the form helpers live in useIosChannel.ts; the parts
// of the page read it through iosChannelContext.ts.
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import DeviceIconPicker from "../../../components/DeviceIconPicker.vue";
import { openPath } from "../../../lib/ipc";
import { channelTone } from "../../setup/channelDefs";
import AgentTasksLinkRow from "../AgentTasksLinkRow.vue";
import { useSettingsContext } from "../context";
import IosAgentBox from "../IosAgentBox.vue";
import IosConnectionForm from "../IosConnectionForm.vue";
import IosJoinApp from "../IosJoinApp.vue";
import IosKeepAlive from "../IosKeepAlive.vue";
import IosMacPeers from "../IosMacPeers.vue";
import IosPairing from "../IosPairing.vue";
import IosProviderGuide from "../IosProviderGuide.vue";
import IosPushTiming from "../IosPushTiming.vue";
import IosReadyBox from "../IosReadyBox.vue";
import IosTrafficInfo from "../IosTrafficInfo.vue";
import { provideIosChannel } from "../iosChannelContext";
import { iosSetupGuideUrl } from "../iosLinks";
import SCallout from "../shell/SCallout.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SPill from "../shell/SPill.vue";
import SRow from "../shell/SRow.vue";
import SSwitch from "../shell/SSwitch.vue";
import { useIosChannel } from "../useIosChannel";
import { deriveIosSetup, stepStatus, type IosStepNumber } from "../useIosSetup";

const { t, locale } = useI18n();
const ctx = useSettingsContext();
const { persist, secretsReady } = ctx;
const channel = useIosChannel();
provideIosChannel(channel);
const {
  ios,
  isDirectMode,
  provider,
  passwordFilled,
  state,
  polls,
  activePhones,
  activeMacs,
  activeMacInvites,
  activeMacJoins,
  pairBusy,
  pairing,
  startPair,
  revokeTarget,
  confirmRevoke,
  macRevokeTarget,
  confirmMacRevoke,
  setLocalMacIcon,
} = channel;

const STEPS = [
  { n: 1, key: "broker" },
  { n: 2, key: "app" },
  { n: 3, key: "pair" },
] as const;

// ——— what the Mac knows ———

// "I've installed it" is only a fact of this window: the Mac cannot see an install, and a phone that
// is paired proves one anyway.
const appInstalled = ref(false);

const setup = computed(() =>
  deriveIosSetup({
    enabled: ios.value.enabled,
    mode: ios.value.mode,
    host: ios.value.host,
    username: ios.value.username,
    passwordFilled: passwordFilled.value,
    gateway: state.value ? { connected: state.value.connected, lastError: state.value.lastError } : null,
    phones: activePhones.value.length,
    appInstalled: appInstalled.value,
  }),
);

// The broker by name; a self-hosted one by its host, which is all that tells it apart.
const providerName = computed(() => {
  const id = provider.value;
  if (!id) return t("settings.channels.ios.brokerFallback");
  if (id === "custom" && ios.value.host.trim()) return ios.value.host.trim();
  return t(`settings.channels.ios.tile.${id}.name`);
});

// The prompt for an Agent is for getting started: a finished setup has no use for it.
const showAgent = computed(() => agentOpen.value && !(ios.value.enabled && setup.value.ready));

const issueText = computed(() => {
  if (setup.value.tag !== "issue") return "";
  const status = isDirectMode.value ? "settings.channels.ios.direct.stopped" : "settings.channels.ios.statusDisconnected";
  return `${t(status)}: ${state.value?.lastError ?? ""}`;
});

// Which sections follow the guide. Another Mac, or a phone, can already be there while the guide is
// still open (a Mac joined through an invite needs no phone), so each follows what exists.
const showMacs = computed(() => {
  if (!ios.value.enabled) return false;
  if (activeMacs.value.length) return true;
  return !isDirectMode.value && (
    setup.value.ready || setup.value.connected || activeMacInvites.value.length > 0 || activeMacJoins.value.length > 0
  );
});
const showConnection = computed(
  () => secretsReady.value && ios.value.enabled && (setup.value.ready || setup.value.connected || activeMacs.value.length > 0),
);
const showKeep = computed(() => ios.value.enabled && (setup.value.ready || activeMacs.value.length > 0));

// A deep link may arrive before the gateway or the password presence that reveals its row.
watch([showMacs, showConnection, showKeep, () => setup.value.ready], () => {
  const id = ctx.jumpElement.value;
  if (!id.startsWith("ios-") || !document.getElementById(id)) return;
  ctx.jumpElement.value = "";
  void ctx.gotoSettingsTarget(id);
}, { flush: "post" });

// ——— the guide ———

// Which step is open: by default the first one that is not done; a click picks any step (0: none).
const open = ref<number | null>(null);
const stepsOpen = ref(false);
const agentOpen = ref(false);

// The provider's instructions fold away only when the broker already worked as the page first
// appeared, never while the person is still in step 1 (the page would move under their hands).
const foldGuide = ref(false);
watch(polls, (count) => {
  if (count === 1) foldGuide.value = setup.value.connected;
});

// A connection that comes up while the person is in step 1 does not move them on: they read the
// result and go on with "Next".
watch(
  () => setup.value.connected,
  (now, before) => {
    if (now && !before && polls.value > 1 && open.value === null) open.value = 1;
  },
);

function isOpen(n: IosStepNumber): boolean {
  return open.value === null ? n === setup.value.current : open.value === n;
}

function toggle(n: IosStepNumber) {
  open.value = isOpen(n) ? 0 : n;
}

function toggleSteps() {
  stepsOpen.value = !stepsOpen.value;
  open.value = null;
}

function summary(n: IosStepNumber): string {
  if (!setup.value.done[n - 1]) return "";
  if (n === 1) return t("settings.channels.ios.stepSummary.connected", { name: providerName.value });
  if (n === 2) return t("settings.channels.ios.stepSummary.installed");
  const phones = activePhones.value.length;
  return t("settings.channels.ios.stepSummary.phones", { n: phones }, phones);
}

function installed() {
  appInstalled.value = true;
  open.value = null;
}

// ——— the header ———

async function toggleEnabled(on: boolean) {
  ios.value.enabled = on;
  await persist();
}

function openGuide() {
  void openPath(iosSetupGuideUrl(String(locale.value).startsWith("zh")));
}

// A link that ends in `#start` (`remote/ios#channel-ios#start`, from the setup wizard's iOS tile) does
// what a click on "Start setup" does, for a channel that is still off. One that is on already is left
// as it is: the link only brings it on screen.
function onSettingsAction(event: Event) {
  const action = (event as CustomEvent<{ action?: string }>).detail?.action;
  if (action === "start" && !ios.value.enabled) void toggleEnabled(true);
}

</script>

<template>
  <SPageHead :title="t('settings.channels.ios.title')">
    <template #status>
      <SPill v-if="secretsReady" :tone="channelTone(setup.tag)" dot flat data-testid="channel-state-ios">{{
        t(`settings.channels.state.${setup.tag}`)
      }}</SPill>
      <span v-else aria-busy="true">…</span>
    </template>
    <template #action>
      <button class="btn" type="button" data-testid="channel-guide" @click="openGuide">
        {{ t("settings.channels.setupGuide") }} ↗
      </button>
    </template>
  </SPageHead>

  <SCallout v-if="issueText" tone="warn" data-testid="ios-issue">{{ issueText }}</SCallout>

  <SGroup id="channel-ios" data-testid="ios-card" @settings-action="onSettingsAction">
    <SRow :title="t('settings.ui.ios.enable')">
      <SSwitch
        :model-value="ios.enabled"
        :label="t('settings.channels.ios.title')"
        testid="channel-toggle-ios"
        @change="toggleEnabled"
      />
    </SRow>
    <SRow
      v-if="ios.enabled"
      :title="t('settings.channels.ios.macIcon')"
      :desc="t('settings.channels.ios.macIconDesc')"
    >
      <DeviceIconPicker
        align="end"
        :model-value="ios.macIcon ?? ''"
        :default-icon="state?.detectedMacIcon ?? state?.macIcon ?? null"
        default-kind="detected"
        fallback="imac"
        testid="ios-local-icon-picker"
        @select="setLocalMacIcon"
      />
    </SRow>
    <!-- Off: nothing to fill in yet, so only the two ways to begin. -->
    <div v-if="!ios.enabled" class="sx-actions">
      <button class="btn btn-primary" type="button" data-testid="ios-start" @click="toggleEnabled(true)">
        {{ t("settings.channels.ios.start") }}
      </button>
      <button class="btn" type="button" data-testid="ios-agent" @click="agentOpen = !agentOpen">
        {{ t("settings.channels.ios.agentButton") }}
      </button>
    </div>
  </SGroup>

  <SGroup v-if="showAgent">
    <IosAgentBox />
  </SGroup>

  <div v-if="ios.enabled && !secretsReady" class="settings-section-loading" aria-busy="true">{{ t("common.loading") }}</div>
  <template v-else-if="ios.enabled && (!setup.ready || stepsOpen)">
    <SGroup :title="t('settings.channels.ios.stepsTitle')">
      <template #action>
        <span class="ios-progress" data-testid="ios-progress">{{
          setup.current === 4 ? t("settings.channels.ios.stepsDone") : `${setup.current} / ${STEPS.length}`
        }}</span>
        <button
          v-if="!agentOpen && !setup.ready"
          class="btn"
          type="button"
          data-testid="ios-agent"
          @click="agentOpen = true"
        >
          {{ t("settings.channels.ios.agentButton") }}
        </button>
      </template>
      <ol class="ios-steps" data-testid="ios-steps">
        <li
          v-for="step in STEPS"
          :key="step.n"
          class="ios-step"
          :class="[stepStatus(setup, step.n), { open: isOpen(step.n) }]"
          :data-testid="`ios-step-${step.n}`"
        >
          <button type="button" class="ios-step-head" :aria-expanded="isOpen(step.n)" @click="toggle(step.n)">
            <span class="ios-num">
              <svg
                v-if="stepStatus(setup, step.n) === 'done'"
                viewBox="0 0 12 12"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
              >
                <path d="M2.5 6.5 5 9l4.5-6" />
              </svg>
              <template v-else>{{ step.n }}</template>
            </span>
            <span class="ios-step-title">{{ t(`settings.channels.ios.step.${step.key}`) }}</span>
            <span class="ios-step-sum">{{ summary(step.n) }}</span>
            <svg
              class="ios-chevron"
              viewBox="0 0 10 10"
              fill="none"
              stroke="currentColor"
              stroke-width="1.6"
              stroke-linecap="round"
              stroke-linejoin="round"
            >
              <path d="M1.5 3.5 5 7l3.5-3.5" />
            </svg>
          </button>

          <div v-if="isOpen(step.n)" class="ios-step-body">
            <!-- 1 · Connection -->
            <template v-if="step.n === 1">
              <IosProviderGuide :folded="foldGuide" />
              <IosConnectionForm v-if="provider" />
              <div v-if="provider" class="ios-keep">
                <IosKeepAlive />
              </div>
              <div v-if="setup.connected" class="ios-next">
                <button class="btn btn-primary" type="button" data-testid="ios-next-1" @click="open = null">
                  {{ t("settings.channels.ios.stepsNext") }}
                </button>
              </div>
            </template>

            <!-- 2 · The app, through TestFlight -->
            <IosJoinApp v-else-if="step.n === 2" @done="installed" />

            <!-- 3 · Pairing -->
            <IosPairing v-else help />
          </div>
        </li>
      </ol>
    </SGroup>
  </template>

  <!-- Ready: the guide is one box; the sections below are what the channel was before, plus a few rows. -->
  <template v-if="ios.enabled && setup.ready">
    <SGroup>
      <IosReadyBox :name="providerName" :steps-open="stepsOpen" @toggle-steps="toggleSteps" />
    </SGroup>

    <SGroup id="ios-devices" :title="t('settings.channels.ios.devicesTitle')">
      <template #action>
        <button
          class="btn"
          type="button"
          :disabled="pairBusy || !!pairing || !state"
          data-testid="ios-pair-ready"
          @click="startPair"
        >
          {{ pairBusy ? t("settings.channels.ios.pairStarting") : t("settings.channels.ios.pairButton") }}
        </button>
      </template>
      <IosPairing :with-button="false" />
    </SGroup>
  </template>

  <IosMacPeers v-if="showMacs" />

  <IosPushTiming v-if="ios.enabled && setup.ready" />

  <!-- The app's "New task" needs the Agent-task switch on this Mac: it is right here, where the phone is set up. -->
  <SGroup v-if="showKeep">
    <IosKeepAlive />
    <AgentTasksLinkRow />
  </SGroup>

  <SGroup v-if="showConnection" id="ios-connection">
    <details class="ios-conn" data-testid="ios-conn">
      <summary class="ios-conn-summary">
        {{ t("settings.channels.ios.connectionTitle") }}
        <span class="ios-subdesc">
          {{ providerName }}<template v-if="!isDirectMode"> · {{ ios.host }} · {{ ios.username }}</template>
        </span>
      </summary>
      <div class="ios-conn-body"><IosConnectionForm show-export /></div>
    </details>
  </SGroup>

  <SGroup v-if="showKeep && !isDirectMode">
    <IosTrafficInfo />
    <p v-if="setup.ready && provider === 'emqx'" class="ios-notice info" data-testid="ios-emqx-notice">
      {{ t("settings.channels.ios.guide.emqx.notice") }}
    </p>
  </SGroup>

  <div v-if="revokeTarget" class="workspace-panel-backdrop">
    <section
      class="confirm-dialog"
      role="alertdialog"
      aria-modal="true"
      :aria-label="t('settings.channels.ios.revokeTitle', { name: revokeTarget.aliasName || revokeTarget.name })"
    >
      <h2>{{ t("settings.channels.ios.revokeTitle", { name: revokeTarget.aliasName || revokeTarget.name }) }}</h2>
      <p class="confirm-note">{{ t("settings.channels.ios.revokeDesc") }}</p>
      <div class="confirm-actions">
        <button class="btn" type="button" @click="revokeTarget = null">
          {{ t("settings.channels.ios.cancel") }}
        </button>
        <button class="btn btn-primary" type="button" @click="confirmRevoke">
          {{ t("settings.channels.ios.revokeConfirm") }}
        </button>
      </div>
    </section>
  </div>

  <div v-if="macRevokeTarget" class="workspace-panel-backdrop">
    <section
      class="confirm-dialog"
      role="alertdialog"
      aria-modal="true"
      :aria-label="t('settings.channels.ios.mac.revokeTitle', { name: macRevokeTarget.alias || macRevokeTarget.name })"
    >
      <h2>{{ t("settings.channels.ios.mac.revokeTitle", { name: macRevokeTarget.alias || macRevokeTarget.name }) }}</h2>
      <p class="confirm-note">{{ t("settings.channels.ios.mac.revokeDesc") }}</p>
      <div class="confirm-actions">
        <button class="btn" type="button" @click="macRevokeTarget = null">
          {{ t("settings.channels.ios.cancel") }}
        </button>
        <button class="btn btn-primary" type="button" data-testid="mac-revoke-confirm" @click="confirmMacRevoke">
          {{ t("settings.channels.ios.revokeConfirm") }}
        </button>
      </div>
    </section>
  </div>
</template>
