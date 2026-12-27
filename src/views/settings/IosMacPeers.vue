<script setup lang="ts">
// Paired Mac peers, daemon-owned 24h invites, join input, and pending approval decisions
// (docs/specs/mac-multiplex.md §7.3), as one group of the iOS page. Closing Settings never cancels
// active 24h Mac invites.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import DeviceIconPicker from "../../components/DeviceIconPicker.vue";
import type { IosMacClaim, IosMacPeer } from "../../lib/types";
import IosAgentBox from "./IosAgentBox.vue";
import { injectIosChannel } from "./iosChannelContext";
import SGroup from "./shell/SGroup.vue";
import SInfo from "./shell/SInfo.vue";

const { t } = useI18n();
const agentOpen = ref(false);
const {
  state,
  isDirectMode,
  now,
  activeMacs,
  activeMacInvites,
  activeMacJoins,
  macInviteBusy,
  macInviteCodes,
  macInviteCopied,
  macJoinInput,
  macJoinBusy,
  macNotice,
  macRevokeTarget,
  macRenameTarget,
  macRenameText,
  createMacInvite,
  copyMacInviteCode,
  cancelMacInvite,
  submitMacJoin,
  cancelMacJoin,
  decideMacApproval,
  setMacReceivePaused,
  beginMacRename,
  commitMacRename,
  setMacIcon,
} = injectIosChannel();

const pendingApprovals = computed<Array<{ ticketId: string; claimId: string; claim: IosMacClaim }>>(() => {
  const list: Array<{ ticketId: string; claimId: string; claim: IosMacClaim }> = [];
  for (const inv of activeMacInvites.value) {
    if (inv.stage !== "requested") continue;
    for (const [claimId, claim] of Object.entries(inv.claims ?? {})) {
      list.push({ ticketId: inv.ticketId, claimId, claim });
    }
  }
  return list;
});

function formatSas(sas: string): string {
  return sas.length === 6 ? `${sas.slice(0, 3)} ${sas.slice(3)}` : sas;
}

function formatRemaining(expiresAtMs: number): string {
  const secs = Math.max(0, Math.ceil((expiresAtMs - now.value) / 1000));
  const hours = Math.floor(secs / 3600);
  const mins = Math.floor((secs % 3600) / 60);
  if (hours > 0) return `${hours}h ${mins}m`;
  if (mins > 0) return `${mins}m`;
  return `${secs}s`;
}

function peerName(peer: IosMacPeer): string {
  return peer.alias || peer.name;
}

function peerMeta(peer: IosMacPeer): string {
  if (peer.online) {
    return peer.receivePaused
      ? t("settings.channels.ios.mac.statusPaused")
      : t("settings.channels.ios.mac.statusOnline");
  }
  if (!peer.lastSeenAtMs) return t("settings.channels.ios.mac.statusOffline");
  return `${t("settings.channels.ios.mac.statusOffline")} · ${t("settings.channels.ios.lastSeen", {
    time: new Date(peer.lastSeenAtMs).toLocaleString(),
  })}`;
}
</script>

<template>
  <SGroup id="ios-macs" data-testid="ios-mac-section">
    <template #title>
      {{ t("settings.channels.ios.mac.title") }}
      <SInfo :text="t('settings.channels.ios.mac.desc')" />
    </template>
    <template v-if="!isDirectMode" #action>
      <button class="btn" type="button" data-testid="mac-agent-toggle" @click="agentOpen = !agentOpen">
        {{ t("settings.channels.ios.agentButton") }}
      </button>
      <button
        class="btn"
        type="button"
        :disabled="macInviteBusy || !state"
        data-testid="mac-invite-create"
        @click="createMacInvite"
      >
        {{ macInviteBusy ? t("settings.channels.ios.mac.inviteCreating") : t("settings.channels.ios.mac.inviteButton") }}
      </button>
    </template>

    <IosAgentBox v-if="!isDirectMode && agentOpen" />

    <p v-if="macNotice" class="result" :class="macNotice.kind === 'error' ? 'err' : 'ok'" data-testid="mac-notice">
      {{ macNotice.text }}
    </p>

    <!-- Pending Mac approvals (6-digit SAS verification) -->
    <div v-if="!isDirectMode && pendingApprovals.length" class="ios-mac-approvals" data-testid="mac-approvals">
      <p class="ios-pair-title">{{ t("settings.channels.ios.mac.approvalsTitle") }}</p>
      <div
        v-for="item in pendingApprovals"
        :key="`${item.ticketId}:${item.claimId}`"
        class="ios-pair"
        data-testid="mac-approval-card"
      >
        <div class="ios-side">
          <p class="card-desc">{{ t("settings.channels.ios.mac.approvalDesc", { name: item.claim.name }) }}</p>
          <p class="ios-sas">{{ formatSas(item.claim.sas) }}</p>
          <div class="row">
            <button
              class="btn btn-primary"
              type="button"
              data-testid="mac-approve-btn"
              @click="decideMacApproval(item.ticketId, item.claimId, true)"
            >
              {{ t("settings.channels.ios.mac.approve") }}
            </button>
            <button
              class="btn"
              type="button"
              data-testid="mac-deny-btn"
              @click="decideMacApproval(item.ticketId, item.claimId, false)"
            >
              {{ t("settings.channels.ios.mac.deny") }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- Daemon-owned active 24h invites -->
    <ul v-if="!isDirectMode && activeMacInvites.length" class="ios-devices" data-testid="mac-invites-list">
      <li v-for="inv in activeMacInvites" :key="inv.ticketId" class="ios-device" data-testid="mac-invite-row">
        <div class="ios-device-main">
          <p class="ios-device-name">
            {{ inv.stage === "requested" ? t("settings.channels.ios.mac.inviteStageRequested") : t("settings.channels.ios.mac.inviteStageWaiting") }}
          </p>
          <p class="ios-device-meta">
            {{ t("settings.channels.ios.mac.inviteExpires", { time: formatRemaining(inv.expiresAtMs) }) }}
          </p>
          <p v-if="macInviteCodes[inv.ticketId]" class="ios-device-meta">
            {{ t("settings.channels.ios.mac.inviteHint") }}
          </p>
          <p v-else class="ios-device-meta" data-testid="mac-invite-reopen-hint">
            {{ t("settings.channels.ios.mac.inviteReopenHint") }}
          </p>
        </div>
        <button
          v-if="macInviteCodes[inv.ticketId]"
          class="btn"
          type="button"
          data-testid="mac-invite-copy"
          @click="copyMacInviteCode(inv.ticketId)"
        >
          {{ macInviteCopied === inv.ticketId ? t("settings.channels.ios.mac.inviteCopied") : t("settings.channels.ios.mac.inviteCopy") }}
        </button>
        <button
          class="btn"
          type="button"
          data-testid="mac-invite-cancel"
          @click="cancelMacInvite(inv.ticketId)"
        >
          {{ t("settings.channels.ios.mac.inviteCancel") }}
        </button>
      </li>
    </ul>

    <!-- Join another Mac -->
    <div v-if="!isDirectMode" class="sx-join" data-testid="mac-join-form">
      <input
        v-model="macJoinInput"
        class="input"
        type="password"
        autocomplete="off"
        data-testid="mac-join-input"
        :placeholder="t('settings.channels.ios.mac.joinPlaceholder')"
        :aria-label="t('settings.channels.ios.mac.joinPlaceholder')"
        :disabled="macJoinBusy || !state"
        @keydown.enter.prevent="submitMacJoin"
      />
      <button
        class="btn"
        type="button"
        data-testid="mac-join-submit"
        :disabled="macJoinBusy || !macJoinInput.trim() || !state"
        @click="submitMacJoin"
      >
        {{ macJoinBusy ? t("settings.channels.ios.mac.joinBusy") : t("settings.channels.ios.mac.joinButton") }}
      </button>
    </div>

    <!-- Active outgoing joins -->
    <ul v-if="!isDirectMode && activeMacJoins.length" class="ios-devices" data-testid="mac-joins-list">
      <li v-for="join in activeMacJoins" :key="join.ticketId" class="ios-device" data-testid="mac-join-row">
        <div class="ios-device-main">
          <p class="ios-device-name">
            {{
              join.stage === "accepted"
                ? t("settings.channels.ios.mac.joinAccepted", { name: join.inviterName })
                : join.stage === "rejected"
                ? t("settings.channels.ios.mac.joinRejected", { name: join.inviterName })
                : t("settings.channels.ios.mac.joinWaiting", { name: join.inviterName, sas: formatSas(join.sas) })
            }}
          </p>
        </div>
        <button
          v-if="join.stage === 'joining'"
          class="btn"
          type="button"
          data-testid="mac-join-cancel"
          @click="cancelMacJoin(join.ticketId)"
        >
          {{ t("settings.channels.ios.mac.joinCancel") }}
        </button>
      </li>
    </ul>

    <!-- Paired Macs list -->
    <p v-if="!activeMacs.length" class="sx-empty-line" data-testid="mac-no-devices">
      {{ t("settings.channels.ios.mac.noDevices") }}
    </p>
    <ul v-else class="ios-devices" data-testid="mac-peers-list">
      <li v-for="peer in activeMacs" :key="peer.hostId" class="ios-device" data-testid="mac-peer-row">
        <span class="ios-dot" :class="{ on: peer.online && !peer.receivePaused }"></span>
        <DeviceIconPicker
          compact
          :model-value="peer.iconOverride ?? ''"
          :default-icon="peer.icon ?? null"
          default-kind="reported"
          fallback="imac"
          :testid="`mac-icon-picker-${peer.hostId}`"
          @select="setMacIcon(peer.hostId, $event)"
        />
        <div class="ios-device-main">
          <template v-if="macRenameTarget === peer.hostId">
            <input
              v-model="macRenameText"
              class="input"
              data-testid="mac-rename-input"
              @keydown.enter.prevent="commitMacRename"
              @keydown.esc.prevent="macRenameTarget = null"
              @blur="commitMacRename"
            />
          </template>
          <p v-else class="ios-device-name">{{ peerName(peer) }}</p>
          <p class="ios-device-meta">{{ peerMeta(peer) }}</p>
        </div>
        <button
          class="btn"
          type="button"
          data-testid="mac-pause-toggle"
          @click="setMacReceivePaused(peer.hostId, !peer.receivePaused)"
        >
          {{ peer.receivePaused ? t("settings.channels.ios.mac.resume") : t("settings.channels.ios.mac.pause") }}
        </button>
        <button class="btn" type="button" data-testid="mac-rename-btn" @click="beginMacRename(peer)">
          {{ t("settings.channels.ios.rename") }}
        </button>
        <button class="btn" type="button" data-testid="mac-revoke-btn" @click="macRevokeTarget = peer">
          {{ t("settings.channels.ios.revoke") }}
        </button>
      </li>
    </ul>
  </SGroup>
</template>
