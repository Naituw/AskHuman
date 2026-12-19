// The settings window's shared context: SettingsView assembles the domain composables in
// `createSettingsContext()` and provides them; the pages and their parts take what they need with
// `useSettingsContext()`. The type is inferred from what `createSettingsContext` returns, so there
// is no giant interface to keep in step by hand.
import { computed, inject, provide, ref, toRef, watch, type InjectionKey, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import { saveSettings, settingsChannelHealth } from "../../lib/ipc";
import { preferenceSnapshot, refreshPreferences } from "../../lib/preferenceSync";
import type {
  AppConfig,
  SecretAction,
  SecretActions,
  SecretsPresent,
} from "../../lib/types";
import { useGeneralSettings } from "./useGeneralSettings";
import { useAboutUpdates } from "./useAboutUpdates";
import { useIntegration } from "./useIntegration";
import { useAgentTasks } from "./useAgentTasks";
import { useChannels } from "./useChannels";
import { useSettingsSearch } from "./useSearch";
import { useSetupStatus } from "./useSetupStatus";
import { useSettingsRoute } from "./useSettingsRoute";
import { buildSearchIndex } from "./searchIndex";
import { provideTargetHighlight } from "./shell/useTargetHighlight";
import { pageLoads, type SettingsLoad } from "./pageData";
import {
  resolveSettingsTarget,
  routeAddress,
  type ResolvedTarget,
  type SettingsRoute,
} from "./nav";
import { isMac, isWindows, supportsAgentTasks } from "../../lib/platform";

export { isMac, isWindows, supportsAgentTasks };

export interface SettingsCore {
  config: Ref<AppConfig | null>;
  everydayIntegrationsReadOnly: Ref<boolean>;
  secretsPresent: Ref<SecretsPresent>;
  secretsReady: Ref<boolean>;
  persist: () => Promise<void>;
}

const secretKeys = {
  dingding: "dingdingSecret",
  feishu: "feishuSecret",
  telegram: "telegramToken",
  slackBot: "slackBotToken",
  slackApp: "slackAppToken",
  iosBroker: "iosBrokerPassword",
} as const;

type SecretKey = keyof SecretActions;
const secretFields: Record<SecretKey, (channels: AppConfig["channels"]) => Ref<string>> = {
  dingdingSecret: c => toRef(c.dingding, "clientSecret"),
  feishuSecret: c => toRef(c.feishu, "appSecret"),
  telegramToken: c => toRef(c.telegram, "botToken"),
  slackBotToken: c => toRef(c.slack, "botToken"),
  slackAppToken: c => toRef(c.slack, "appToken"),
  iosBrokerPassword: c => toRef(c.ios, "password"),
};

// Shared with the setup wizard window, which must save, hide and clear secrets exactly like the
// settings window does.
export function createCore(initialSecretsReady = true) {
  // Setup loads config and presence together. Settings paints before the second read finishes.
  const secretsReady = ref(initialSecretsReady);
  const config = ref<AppConfig | null>(null);
  let baseline: Record<string, string> = {};
  // A second toggle can match the old baseline while the first write is in flight.
  const windowDesignEdited = ref(false);
  watch([config, () => config.value?.general.newWindowDesign], ([value], [previous]) => {
    windowDesignEdited.value = value === previous;
    if (value && value !== previous) baseline = preferenceSnapshot(value);
  }, { flush: "sync" });
  function acceptWindowDesign(enabled: boolean) {
    if (!config.value || windowDesignEdited.value) return false;
    config.value.general.newWindowDesign = enabled;
    windowDesignEdited.value = false;
    return true;
  }
  function acceptPreferences(values: Record<string, unknown>) {
    if (config.value) refreshPreferences(config.value, baseline, values);
  }
  // Set from `get_settings`: true when this window must not change the everyday Agent integration
  // (a Dev instance), in which case the Agents page does not exist.
  const everydayIntegrationsReadOnly = ref(false);

  // Secrets are never loaded into the UI; we only know whether each is configured (for the
  // placeholder) and track an explicit "cleared" intent until the next save.
  const secretsPresent = ref<SecretsPresent>({
    dingdingSecret: false,
    feishuSecret: false,
    telegramToken: false,
    slackBotToken: false,
    slackAppToken: false,
    iosBrokerPassword: false,
  });
  // Each input or explicit clear creates a distinct revision, even if the text is retyped.
  type Edits = Partial<Record<SecretKey, { action: SecretAction }>>;
  const edits: Edits = {};
  for (const key of Object.values(secretKeys)) {
    watch(
      () => config.value && secretFields[key](config.value.channels).value,
      value => { edits[key] = value ? { action: { kind: "set", value } } : undefined; },
      { flush: "sync" },
    );
  }
  const SECRET_PLACEHOLDER = "••••••••";
  const savedTick = ref(0);

  // Changes also come from blur handlers. The host must be able to wait for the
  // final write and leave the same form mounted when it fails.
  const saveError = ref("");
  let pending: Promise<void> | null = null;
  function persist(): Promise<void> {
    const captured = secretsReady.value ? { ...edits } : {};
    const writeCaptured = () => save(captured);
    const write = pending ? pending.then(writeCaptured, writeCaptured) : writeCaptured();
    pending = write;
    void write.then(() => settle(""), error => settle(String(error)));
    function settle(error: string) {
      if (pending === write) {
        pending = null;
        saveError.value = error;
      }
    }
    return write;
  }
  async function flushSettings() {
    while (pending) await pending.catch(() => {});
    return !saveError.value;
  }

  async function save(captured: Edits) {
    if (!config.value) return;
    // Keep non-secret preferences current, but never send a later draft in the config payload.
    const c = config.value.channels;
    const channels = {
      ...c,
      dingding: { ...c.dingding },
      feishu: { ...c.feishu },
      telegram: { ...c.telegram },
      slack: { ...c.slack },
      ios: { ...c.ios },
    };
    const actions = {} as SecretActions;
    for (const key of Object.values(secretKeys)) {
      const action = captured[key]?.action ?? { kind: "unchanged" };
      actions[key] = action;
      secretFields[key](channels).value = action.kind === "set" ? action.value : "";
    }
    const snapshot = preferenceSnapshot(config.value);
    const changed = Object.keys(snapshot).filter(key => snapshot[key] !== baseline[key]);
    const design = windowDesignEdited.value ? config.value.general.newWindowDesign : undefined;
    await saveSettings(
      { ...config.value, channels },
      actions,
      design === undefined ? changed : [...changed, "general.newWindowDesign"],
    );
    if (design === config.value.general.newWindowDesign) windowDesignEdited.value = false;
    for (const key of changed) baseline[key] = snapshot[key];
    savedTick.value += 1;
    for (const key of Object.values(secretKeys)) {
      const revision = captured[key];
      if (!revision || revision.action.kind === "unchanged") continue;
      secretsPresent.value[key] = revision.action.kind === "set";
      // Other queued saves of this revision no longer need to write it. A failed save leaves it intact.
      revision.action = { kind: "unchanged" };
      if (edits[key] === revision) {
        edits[key] = undefined;
        secretFields[key](c).value = "";
      }
    }
  }

  function clearSecret(channel: keyof typeof secretKeys) {
    if (!config.value || !secretsReady.value) return;
    const key = secretKeys[channel];
    secretFields[key](config.value.channels).value = "";
    edits[key] = { action: { kind: "clear" } };
    persist();
  }

  return {
    config,
    acceptPreferences,
    acceptWindowDesign,
    windowDesignEdited,
    everydayIntegrationsReadOnly,
    secretsPresent,
    secretsReady,
    SECRET_PLACEHOLDER,
    savedTick,
    persist,
    flushSettings,
    saveError,
    clearSecret,
  };
}

export function createSettingsContext(embedded?: { address: string; onNavigate: () => void; restart: () => void }) {
  const { t } = useI18n();
  const core = createCore(false);
  const nav = useSettingsRoute(core.everydayIntegrationsReadOnly,
    embedded && resolveSettingsTarget(embedded.address)?.route, embedded?.onNavigate);
  const general = useGeneralSettings(core);
  const updates = useAboutUpdates(embedded);
  const tasks = useAgentTasks(core, nav, () => routeAddress(nav.route.value) === "remote/tasks");
  const integration = useIntegration(core, tasks);
  // Channel state is shown on the remote pages and on the overview, so it is read only while one is open.
  const channelsWatched = computed(
    () => nav.route.value.page === "remote" || nav.route.value.page === "overview",
  );
  const channels = useChannels(core, channelsWatched, settingsChannelHealth);
  const setup = useSetupStatus();

  function runLoad(load: SettingsLoad): Promise<void> {
    switch (load.type) {
      case "integration-status":
        return integration.ensureIntegration(load.agent);
      case "pi-version":
        return integration.ensurePiVersion();
      case "codex-version":
        return integration.ensureCodexVersion();
      case "general":
        return general.ensureGeneral();
      case "about":
        return updates.ensureAbout();
      case "agent-tasks":
        return tasks.ensureAgentTaskSettings(load.force);
    }
  }

  async function runLoads(loads: SettingsLoad[]): Promise<void> {
    // Window-wide badges start with the page but never hold up an unrelated jump.
    const page = pageLoads(nav.route.value, nav.limits.value);
    await Promise.all(loads.map(load => {
      const read = runLoad(load);
      if ("background" in load && load.background) return;
      return page.some(item => item.type === load.type) ? read : undefined;
    }));
  }

  /** Start what a place needs (it is cheap to call again: each load is guarded by its own state). */
  function loadPage(route: SettingsRoute): Promise<void> {
    return runLoads(pageLoads(route, nav.limits.value));
  }

  // Whatever way the window gets to a place (sidebar, link in a page, search, deep link), the place
  // starts the data it needs.
  watch(
    () => routeAddress(nav.route.value),
    () => void loadPage(nav.route.value),
  );

  // A plain sidebar click also advances the generation, invalidating any previous action.
  let lastTarget: { generation: number; target: ResolvedTarget } | undefined;
  function retryNavigation() {
    if (lastTarget?.generation === nav.navigation.value) return openTarget(lastTarget.target, search.closeSearch);
    nav.navigate(nav.route.value, search.closeSearch);
  }

  /** Go to a resolved place, wait for its data, then scroll to and light up its element and do its action. */
  async function openTarget(target: ResolvedTarget, onReady?: () => void): Promise<void> {
    const generation = nav.navigate(target.route, onReady);
    lastTarget = { generation, target };
    nav.jumpElement.value = target.element;
    await loadPage(nav.route.value);
    if (generation === nav.navigation.value) {
      await nav.gotoSettingsTarget(target.element, undefined, target.action, generation);
    }
  }

  /** `page[/child][#element[#action]]` (or an old tab address): false when it names nothing here. */
  async function goTo(address: string): Promise<boolean> {
    const target = resolveSettingsTarget(address);
    if (!target) return false;
    await openTarget(target, search.closeSearch);
    return true;
  }

  const searchIndex = computed(() =>
    buildSearchIndex({
      t,
      limits: nav.limits.value,
      newWindowDesign: core.config.value?.general.newWindowDesign === true,
      isMac,
      agentFacts: (agent) => {
        const mode = integration.modes.value[agent];
        if (mode.mode === "none" || integration.modeReadError.value[agent]) return null;
        return {
          stop: mode.stop.supported,
          askQuestion: mode.askQuestion.supported,
          permission: mode.permission.supported,
          delegated: mode.delegated.supported,
        };
      },
    }),
  );
  const search = useSettingsSearch({ entries: searchIndex, open: openTarget });

  const ctx = {
    embedded: !!embedded,
    isMac,
    isWindows,
    supportsAgentTasks,
    ...core,
    ...nav,
    ...general,
    ...updates,
    ...integration,
    ...tasks,
    ...channels,
    ...setup,
    ...search,
    runLoads,
    loadPage,
    openTarget,
    retryNavigation,
    goTo,
  };
  provide(SettingsCtxKey, ctx);
  provideTargetHighlight(ctx.settingsTargetHighlight);
  return ctx;
}

export type SettingsContext = ReturnType<typeof createSettingsContext>;

const SettingsCtxKey: InjectionKey<SettingsContext> = Symbol("settings-ctx");

export function useSettingsContext(): SettingsContext {
  const ctx = inject(SettingsCtxKey);
  if (!ctx) throw new Error("settings context not provided");
  return ctx;
}
