// The settings window's shared context: SettingsView assembles the domain composables in
// `createSettingsContext()` and provides them; the pages and their parts take what they need with
// `useSettingsContext()`. The type is inferred from what `createSettingsContext` returns, so there
// is no giant interface to keep in step by hand.
import { computed, inject, provide, ref, watch, type InjectionKey, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import { saveSettings, settingsChannelHealth } from "../../lib/ipc";
import { configValue, diffSettingsOps, secretPaths, setConfigValue, submittedValue } from "../../lib/configPatch";
import { labels, valuesEqual } from "../../lib/preferenceSync";
import type {
  AppConfig,
  ConfigPatchOp,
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

interface SaveOptions {
  scope?: string[];
  forcePaths?: string[];
}

export interface SettingsCore {
  config: Ref<AppConfig | null>;
  everydayIntegrationsReadOnly: Ref<boolean>;
  secretsPresent: Ref<SecretsPresent>;
  secretsReady: Ref<boolean>;
  persist: () => Promise<void>;
  persistWith: (options: SaveOptions) => Promise<void>;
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

// Config is JSON. Copy nested Vue proxies as plain values, including arrays inside the draft.
function snapshot<T>(value: T): T {
  return value && typeof value === "object" ? JSON.parse(JSON.stringify(value)) : value;
}

// Shared with the setup wizard window, which must save, hide and clear secrets exactly like the
// settings window does.
export function createCore(initialSecretsReady = true, saveScope?: () => string[]) {
  // Setup loads config and presence together. Settings paints before the second read finishes.
  const secretsReady = ref(initialSecretsReady);
  const config = ref<AppConfig | null>(null);
  let baseline: AppConfig;
  let enqueued: AppConfig;
  // The last queued operation owns the path until it settles, even across a toggle back to baseline.
  const inFlightPaths = new Map<string, ConfigPatchOp>();
  const failedOps = new Map<string, IntendedEdit>();
  const pendingRemovals = new Set<string>();
  watch(config, value => {
    if (!value) return;
    baseline = snapshot(value);
    enqueued = snapshot(value);
    failedOps.clear();
    pendingStrictClears.clear();
  }, { flush: "sync" });

  function rebaseDedicated(path: string, value: unknown) {
    if (!config.value) return;
    setConfigValue(config.value, path, value);
    setConfigValue(baseline, path, snapshot(value));
    setConfigValue(enqueued, path, snapshot(value));
    failedOps.delete(path);
  }
  function acceptExternalValue(path: string, value: unknown) {
    if (!config.value || inFlightPaths.has(path) || failedOps.has(path)) return false;
    if (!valuesEqual(configValue(config.value, path), configValue(baseline, path))) return false;
    rebaseDedicated(path, value);
    return true;
  }
  function acceptWindowDesign(enabled: boolean) {
    return acceptExternalValue("general.newWindowDesign", enabled);
  }
  function acceptPreferences(values: Record<string, unknown>) {
    for (const path of Object.keys(labels)) {
      if (path in values) acceptExternalValue(path, values[path]);
    }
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
  const pendingStrictClears = new Set<SecretKey>();
  for (const key of Object.values(secretKeys)) {
    watch(
      () => config.value && (configValue(config.value, secretPaths[key]) as string),
      value => {
        edits[key] = value
          ? { action: { kind: "set", value } }
          : pendingStrictClears.has(key)
            ? { action: { kind: "clear", strict: true } }
            : undefined;
      },
      { flush: "sync" },
    );
  }
  const SECRET_PLACEHOLDER = "••••••••";
  const savedTick = ref(0);

  // Changes also come from blur handlers. The host must be able to wait for the
  // final write and leave the same form mounted when it fails.
  const saveError = ref("");
  let pending: Promise<void> | null = null;
  type IntendedEdit = { op: ConfigPatchOp; value: unknown; explicit: boolean; force: boolean };
  function persist(): Promise<void> {
    return persistWith({});
  }
  function persistWith({ scope = saveScope?.(), forcePaths }: SaveOptions): Promise<void> {
    const draft = config.value;
    if (!draft) return Promise.resolve();
    // Setup saves one channel or the Done choices, even if another form has an unfinished draft.
    const includes = (path: string) => !scope || scope.some(prefix => path.startsWith(prefix));
    const captured: Edits = {};
    if (secretsReady.value) {
      for (const key of Object.values(secretKeys)) {
        if (includes(secretPaths[key])) captured[key] = edits[key];
      }
    }
    // Capture the fields and credentials together so an earlier save cannot pick up a later import.
    const forced = new Set(forcePaths);
    const ops = diffSettingsOps(enqueued, draft, pendingRemovals).filter(op => !forced.has(op.path));
    for (const path of forced) ops.push({ op: "set", path, value: configValue(draft, path) });
    const intended: IntendedEdit[] = [];
    for (const op of ops) {
      if (!includes(op.path)) continue;
      const value = submittedValue(op, draft);
      const force = forced.has(op.path) || !!failedOps.get(op.path)?.force;
      setConfigValue(enqueued, op.path, value);
      inFlightPaths.set(op.path, op);
      failedOps.delete(op.path);
      intended.push({ op, value, explicit: pendingRemovals.delete(op.path), force });
    }
    const capturedDraft = snapshot(draft);
    const writeCaptured = () => save(draft, capturedDraft, captured, intended, includes);
    const write = pending ? pending.then(writeCaptured, writeCaptured) : writeCaptured();
    pending = write;
    void write.then(() => settle(""), error => settle(String(error)));
    function settle(error: string) {
      if (error) saveError.value = error;
      if (pending !== write) return;
      pending = null;
      if (
        !error
        && !failedOps.size
        && !Object.values(edits).some(edit => edit && edit.action.kind !== "unchanged")
      ) {
        saveError.value = "";
      }
    }
    return write;
  }
  async function flushSettings() {
    while (pending) await pending.catch(() => {});
    return !saveError.value;
  }

  async function save(
    draft: AppConfig,
    capturedDraft: AppConfig,
    captured: Edits,
    intended: IntendedEdit[],
    includes: (path: string) => boolean,
  ) {
    const before = baseline;
    // Carry failed unsuperseded edits forward so credentials never commit without their fields,
    // while dropping edits that a component already rolled back to the committed baseline.
    const batch: IntendedEdit[] = [];
    const seen = new Set(intended.map(({ op }) => op.path));
    for (const [path, carried] of failedOps) {
      if (!includes(path)) continue;
      failedOps.delete(path);
      if (seen.has(path)) continue;
      const current = configValue(capturedDraft, path);
      if (
        !carried.explicit
        && valuesEqual(current, configValue(before, path))
        && (!carried.force || !valuesEqual(current, carried.value))
      ) {
        continue;
      }
      if (!inFlightPaths.has(path)) {
        inFlightPaths.set(path, carried.op);
        setConfigValue(enqueued, path, carried.value);
      }
      batch.push(carried);
    }
    batch.push(...intended);
    const ops = batch.filter(({ op, force }) =>
      force || op.op === "remove" || !valuesEqual(op.value, configValue(before, op.path)),
    ).map(({ op }) => op);
    const actions = {} as SecretActions;
    for (const key of Object.values(secretKeys)) {
      actions[key] = captured[key]?.action ?? { kind: "unchanged" };
    }
    try {
      if (!ops.length && Object.values(actions).every(action => action.kind === "unchanged")) return;
      await saveSettings(ops, actions);
      for (const { op, value } of batch) setConfigValue(before, op.path, value);
    } catch (error) {
      for (const entry of batch) {
        failedOps.set(entry.op.path, entry);
        if (inFlightPaths.get(entry.op.path) !== entry.op) continue;
        setConfigValue(enqueued, entry.op.path, configValue(before, entry.op.path));
        if (entry.explicit) pendingRemovals.add(entry.op.path);
      }
      throw error;
    } finally {
      for (const { op } of batch) {
        if (inFlightPaths.get(op.path) === op) inFlightPaths.delete(op.path);
      }
    }
    savedTick.value += 1;
    for (const key of Object.values(secretKeys)) {
      const revision = captured[key];
      if (!revision || revision.action.kind === "unchanged") continue;
      secretsPresent.value[key] = revision.action.kind === "set";
      pendingStrictClears.delete(key);
      // Other queued saves of this revision no longer need to write it. A failed save leaves it intact.
      revision.action = { kind: "unchanged" };
      if (edits[key] === revision) {
        edits[key] = undefined;
        setConfigValue(draft, secretPaths[key], "");
      }
    }
  }

  function unsetPath(path: string) {
    pendingRemovals.add(path);
    return persist();
  }

  function clearSecret(
    channel: keyof typeof secretKeys,
    { scope, forcePaths, ...action }: SaveOptions & { strict?: boolean } = {},
  ) {
    if (!config.value || !secretsReady.value) return;
    const key = secretKeys[channel];
    const strict = Boolean(action.strict || pendingStrictClears.has(key));
    if (strict) pendingStrictClears.add(key);
    setConfigValue(config.value, secretPaths[key], "");
    edits[key] = { action: strict ? { kind: "clear", strict: true } : { kind: "clear" } };
    return persistWith({ scope, forcePaths });
  }

  return {
    config,
    acceptPreferences,
    acceptWindowDesign,
    acceptExternalValue,
    rebaseDedicated,
    unsetPath,
    everydayIntegrationsReadOnly,
    secretsPresent,
    secretsReady,
    SECRET_PLACEHOLDER,
    savedTick,
    persist,
    persistWith,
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
