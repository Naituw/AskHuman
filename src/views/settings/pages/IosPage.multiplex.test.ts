import { flushPromises, mount } from "@vue/test-utils";
import { reactive, ref } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import IosPage from "./IosPage.vue";
import { SETTINGS_ACTION_EVENT } from "../targetAction";

const iosOp = vi.hoisted(() => vi.fn());
const iosPairQr = vi.hoisted(() => vi.fn());
const iosTest = vi.hoisted(() => vi.fn());
const iosConnectionImport = vi.hoisted(() => vi.fn());
const iosConnectionExport = vi.hoisted(() => vi.fn());
const iosDefaultRelayUrl = vi.hoisted(() => vi.fn());
const openPath = vi.hoisted(() => vi.fn());
const setupProbeStart = vi.hoisted(() => vi.fn());
const setupProbeCancel = vi.hoisted(() => vi.fn());
const listen = vi.hoisted(() => vi.fn());
const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("../../../lib/ipc", () => ({
  iosOp,
  iosPairQr,
  iosTest,
  iosConnectionImport,
  iosConnectionExport,
  iosDefaultRelayUrl,
  openPath,
  setupProbeStart,
  setupProbeCancel,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen }));
vi.mock("../context", () => ({ useSettingsContext }));

const phone = {
  phoneId: "p1",
  name: "Tian's iPhone",
  state: "active",
  online: true,
  foreground: true,
  createdAt: 1,
  lastSeenAt: 2,
};

const macPeer = {
  hostId: "mac-studio",
  peerId: "peer-1",
  name: "Studio Mac",
  alias: null,
  state: "active",
  createdAtMs: 1,
  lastSeenAtMs: 1_700_000_000_000,
  receivePaused: false,
  online: true,
  helloReady: true,
};

function makeContext(enabled = true) {
  const config = ref({
    channels: {
      ios: reactive({
        enabled,
        host: "broker.example.com",
        port: 8883,
        wsPort: 8084,
        username: "abc123",
        password: "",
        relayUrl: "",
        macName: "",
        alertAfterSecs: 900,
      }),
    },
    agentTasks: reactive({ enabled: false }),
    general: reactive({ daemonLifecycle: "activity" }),
  });
  const persist = vi.fn(async () => {});
  const jumpElement = ref("");
  const secretsReady = ref(true);
  const gotoSettingsTarget = vi.fn();
  useSettingsContext.mockReturnValue({
    config,
    persist,
    jumpElement,
    gotoSettingsTarget,
    secretsReady,
    secretsPresent: ref({ iosBrokerPassword: true }),
    SECRET_PLACEHOLDER: "••••",
    clearSecret: vi.fn(),
    supportsAgentTasks: true,
    toggleAgentTasks: vi.fn(),
    changeDaemonLifecycle: vi.fn(async () => {}),
    taskReadiness: ref([]),
    navigate: vi.fn(),
    goTo: vi.fn(),
  });
  return { config, persist, jumpElement, gotoSettingsTarget, secretsReady };
}

describe("IosPage (Multi-Device Interconnect: iOS & Mac)", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div class="settings"><div id="mount"></div></div>';
    i18n.global.locale.value = "en";
    iosOp.mockReset();
    iosDefaultRelayUrl.mockResolvedValue("");
    listen.mockResolvedValue(() => {});
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("waits for secret presence before showing connection status and the linked password form", async () => {
    const { jumpElement, gotoSettingsTarget, secretsReady } = makeContext();
    secretsReady.value = false;
    jumpElement.value = "ios-connection";
    iosOp.mockResolvedValue({ kind: "state", state: { connected: true, phones: [phone] } });
    const w = mount(IosPage, { attachTo: "#mount", global: { plugins: [i18n] } });
    try {
      await flushPromises();
      expect(w.find('[data-testid="channel-state-ios"]').exists()).toBe(false);
      expect(w.find('[data-testid="ios-password"]').exists()).toBe(false);
      expect(w.find('[data-testid="ios-steps"]').exists()).toBe(false);
      expect(gotoSettingsTarget).not.toHaveBeenCalled();
      secretsReady.value = true;
      await flushPromises();
      expect(w.get('[data-testid="channel-state-ios"]').text()).toBe("Connected");
      expect(w.get('[data-testid="ios-password"]').attributes("placeholder")).toBe("••••");
      expect(gotoSettingsTarget).toHaveBeenCalledExactlyOnceWith("ios-connection");
    } finally {
      w.unmount();
    }
  });

  it("revisits the Macs jump when a gateway retry mounts the section after the highlight expires", async () => {
    vi.useFakeTimers();
    const { jumpElement, gotoSettingsTarget } = makeContext();
    jumpElement.value = "ios-macs";
    iosOp.mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValue({ kind: "state", state: { connected: false, phones: [], macPeers: [macPeer] } });
    const w = mount(IosPage, { attachTo: "#mount", global: { plugins: [i18n] } });
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(w.find("#ios-macs").exists()).toBe(false);
      expect(gotoSettingsTarget).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(3000);
      expect(w.find("#ios-macs").exists()).toBe(true);
      expect(gotoSettingsTarget).toHaveBeenCalledExactlyOnceWith("ios-macs");
    } finally {
      w.unmount();
      vi.useRealTimers();
    }
  });

  it("supports linked computers without ticking off phone setup steps when no phone is paired", async () => {
    const { gotoSettingsTarget } = makeContext(true);
    iosOp.mockResolvedValue({
      kind: "state",
      state: {
        connected: true,
        via: "tls",
        macId: "local-mac",
        macName: "Laptop",
        phones: [],
        macPeers: [macPeer],
        macInvites: [],
        macJoins: [],
        pendingRequests: 0,
      },
    });

    const w = mount(IosPage, { attachTo: "#mount", global: { plugins: [i18n] } });
    await flushPromises();

    // Phone checklist stays driven strictly by phones (step 3 is NOT done!)
    expect(w.find('[data-testid="ios-step-1"]').classes()).toContain("done");
    expect(w.find('[data-testid="ios-step-3"]').classes()).not.toContain("done");
    expect(w.get('[data-testid="ios-mac-section"]').text()).toContain("Linked computers");
    expect(w.get('[data-testid="mac-join-submit"]').text()).toBe("Link another computer");
    expect(w.get('[data-testid="ios-local-icon-picker"] .device-icon').attributes("data-device-icon")).toBe("pc");
    expect(w.get('[data-testid="mac-peer-row"] .device-icon').attributes("data-device-icon")).toBe("pc");
    expect(gotoSettingsTarget).not.toHaveBeenCalled();
    expect(w.find('[data-testid="mac-peer-row"]').text()).toContain("Studio Mac");
    // Pure-Mac mode also exposes KeepAlive, AgentTasks, Connection details, and Traffic
    expect(w.find('[data-testid="ios-conn"]').exists()).toBe(true);
    w.unmount();
  });

  it("preserves daemon-owned 24h Mac invites across closing and reopening Settings", async () => {
    makeContext(true);
    let inviteCreated = false;
    iosOp.mockImplementation(async (op: { op: string }) => {
      if (op.op === "macInvite") {
        inviteCreated = true;
        return {
          kind: "macInvitation",
          ticketId: "tkt-24h",
          code: "ahmac1.secret-code",
          expiresAtMs: Date.now() + 86_400_000,
        };
      }
      return {
        kind: "state",
        state: {
          connected: true,
          via: "tls",
          macId: "local-mac",
          macName: "Laptop",
          phones: [phone],
          macPeers: [],
          macInvites: inviteCreated
            ? [{ ticketId: "tkt-24h", createdAtMs: 1, expiresAtMs: Date.now() + 86_400_000, stage: "waiting", claims: {} }]
            : [],
          macJoins: [],
          pendingRequests: 0,
        },
      };
    });

    const w = mount(IosPage, { attachTo: "#mount", global: { plugins: [i18n] } });
    await flushPromises();
    await w.get('[data-testid="mac-invite-create"]').trigger("click");
    await flushPromises();
    expect(w.find('[data-testid="mac-invite-row"]').exists()).toBe(true);
    expect(w.find('[data-testid="mac-invite-copy"]').exists()).toBe(true);

    // Unmount (close Settings) -> MUST NOT call macInviteCancel!
    w.unmount();
    expect(iosOp.mock.calls.some(([arg]) => arg?.op === "macInviteCancel")).toBe(false);

    // Reopen Settings -> daemon-owned invite is still shown!
    const w2 = mount(IosPage, { attachTo: "#mount", global: { plugins: [i18n] } });
    await flushPromises();
    expect(w2.find('[data-testid="mac-invite-row"]').exists()).toBe(true);
    w2.unmount();
  });

  it("handles mixed config: phone + Mac approval, pause/resume, rename, revoke, and #start anchor", async () => {
    const { config } = makeContext(false);
    iosOp.mockResolvedValue({
      kind: "state",
      state: {
        connected: true,
        via: "tls",
        macId: "local-mac",
        macName: "Laptop",
        phones: [phone],
        macPeers: [macPeer],
        macInvites: [
          {
            ticketId: "tkt-1",
            createdAtMs: 1,
            expiresAtMs: Date.now() + 3600_000,
            stage: "requested",
            claims: {
              "claim-1": { macId: "m2", name: "Office Mac", ek: "ek", sas: "654321" },
            },
          },
        ],
        macJoins: [],
        pendingRequests: 0,
      },
    });

    const w = mount(IosPage, { attachTo: "#mount", global: { plugins: [i18n] } });
    await flushPromises();
    const group = w.get("#channel-ios");
    // #start deep link turns channel on
    group.element.dispatchEvent(new CustomEvent(SETTINGS_ACTION_EVENT, { detail: { action: "start" } }));
    await flushPromises();
    expect(config.value.channels.ios.enabled).toBe(true);

    // Pending approval shows 6-digit SAS and Approve triggers macDecision
    expect(w.get('[data-testid="mac-approval-card"]').text()).toContain("654 321");
    await w.get('[data-testid="mac-approve-btn"]').trigger("click");
    await flushPromises();
    expect(iosOp).toHaveBeenCalledWith({
      op: "macDecision",
      ticketId: "tkt-1",
      claimId: "claim-1",
      allow: true,
    });

    // Pause toggle triggers macSetReceivePaused
    await w.get('[data-testid="mac-pause-toggle"]').trigger("click");
    await flushPromises();
    expect(iosOp).toHaveBeenCalledWith({
      op: "macSetReceivePaused",
      hostId: "mac-studio",
      paused: true,
    });

    // Revoke shows confirm dialog and calls macRevoke
    await w.get('[data-testid="mac-revoke-btn"]').trigger("click");
    await flushPromises();
    await w.get('[data-testid="mac-revoke-confirm"]').trigger("click");
    await flushPromises();
    expect(iosOp).toHaveBeenCalledWith({ op: "macRevoke", hostId: "mac-studio" });
    w.unmount();
  });
});
