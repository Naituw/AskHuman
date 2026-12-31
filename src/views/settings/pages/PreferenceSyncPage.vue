<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { useI18n } from "vue-i18n";
import { open } from "@tauri-apps/plugin-dialog";
import PreferenceSetupSheet from "./PreferenceSetupSheet.vue";
import SIcon from "../shell/SIcon.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SRow from "../shell/SRow.vue";
import SPill from "../shell/SPill.vue";
import SSwitch from "../shell/SSwitch.vue";
import SCallout from "../shell/SCallout.vue";
import SAdvanced from "../shell/SAdvanced.vue";
import { usePreferenceStatus } from "../usePreferenceStatus";
import { openPath, preferenceSync } from "../../../lib/ipc";
import { isMac } from "../../../lib/platform";
import {
  decisionImpact,
  destination,
  labels,
  optionalPreferences,
  proposedValue,
  wordingChanges,
  type Action,
  type Decision,
  type Impact,
  type Preference,
  type PreferenceRow,
  type PreferencesRequest,
  type SyncView,
} from "../../../lib/preferenceSync";

const { locale, t } = useI18n();
const zh = computed(() => locale.value.startsWith("zh"));
function tr(cn: string, en: string) {
  return zh.value ? cn : en;
}
const { status, waiting, stateLabel, tone, loadError } = usePreferenceStatus();
const draft = ref<SyncView>();
const mode = ref<PreferencesRequest["mode"]>("");
const stage = ref<"home" | "setup" | "scope" | "compare" | "review" | "leave">("home");
const optional = ref<string[]>([]);
const allOptionalSelected = computed(() => optionalPreferences.every((key) => optional.value.includes(key)));
const alias = ref("");
const decisions = ref<Record<string, Decision>>({});
const busy = ref(false);
const error = ref("");
const notice = ref("");
const useCloud = ref(false);
const downloading = ref("");
if (isMac) {
  const stop = listen<string>("preference-download", ({ payload }) => {
    if (busy.value) downloading.value = payload;
  });
  onBeforeUnmount(() => void stop.then((unlisten) => unlisten()));
}
const progress = computed(() => {
  if (downloading.value === "profile") return tr("正在从 iCloud 下载共享配置…", "Downloading the profile from iCloud…");
  if (downloading.value === "device")
    return tr("正在从 iCloud 下载设备偏好…", "Downloading device preferences from iCloud…");
  return tr("正在从 iCloud 下载同步文件夹…", "Downloading the sync folder from iCloud…");
});
function message(issue: string) {
  if (issue === "icloud-unavailable")
    return tr(
      "无法访问 iCloud 云盘。请在系统设置中确认已开启 iCloud 云盘。",
      "Check that iCloud Drive is enabled in System Settings.",
    );
  if (issue === "icloud-download-pending" || issue === "waiting for iCloud download")
    return tr(
      "iCloud 文件还未下载完成。请检查网络，或在访达中对同步文件夹选择「现在下载」，然后再试。",
      "iCloud files are not ready. Check your connection or choose Download Now in Finder, then try again.",
    );
  return issue;
}
const rows = computed(() => draft.value?.rows ?? []);
const differences = computed(() => rows.value.filter((r) => r.action !== "same" || r.pending));
const matching = computed(() => rows.value.filter((r) => r.action === "same" && !r.pending));
const showMatching = ref(false);
const scopeChanges = computed(() => {
  if (!draft.value?.connected || showMatching.value) return [];
  const saved = status.value.optional ?? [];
  return optionalPreferences.filter((key) => saved.includes(key) !== optional.value.includes(key));
});
const joining = computed(() => !!draft.value && !draft.value.connected);
const editingScope = computed(() => stage.value === "scope");
const previousScope = ref<string[]>();
const setupScope = computed(() => {
  const n = optional.value.length;
  if (n === optionalPreferences.length) return tr("全部偏好", "All preferences");
  return n
    ? tr("默认 36 项及 " + n + " 项可选偏好", "36 standard + " + n + " optional")
    : tr("默认 36 项", "36 standard");
});
const visibleRows = computed(() => (showMatching.value ? matching.value : differences.value));
function scopeLabel(keys?: string[]) {
  return keys?.length ? tr("自定义", "Custom") : tr("默认", "Default");
}
const groups = computed(() =>
  ["local", "folder", "both", "pin", "later"]
    .map((id) => ({
      id,
      rows: rows.value.filter((r) => destination(r, decisions.value[r.key], mode.value) === id),
    }))
    .filter((group) => group.rows.length),
);
const summary = computed(() => {
  const count = (id: string) => groups.value.find((g) => g.id === id)?.rows.length ?? 0;
  const incoming = count("local") + count("both");
  const outgoing = count("folder") + count("both");
  if (!draft.value?.profile) return tr("将共享 " + outgoing + " 项本机设置", "Share " + outgoing + " local settings");
  if (!incoming && !outgoing) return tr("保留现有偏好", "No settings will change");
  return tr("接收 " + incoming + " 项 · 共享 " + outgoing + " 项", "Receive " + incoming + " · Share " + outgoing);
});
const impact = (r: PreferenceRow) => decisionImpact(r, decisions.value[r.key]);
const proposed = (r: PreferenceRow) => proposedValue(r, decisions.value[r.key]);
const allowed = computed(() =>
  rows.value.every((r) => {
    const risk = impact(r);
    const choice = decisions.value[r.key];
    if (
      choice.action === "merge" &&
      (!choice.merged?.length ||
        choice.merged.length > 10 ||
        choice.merged.some((v) => !v.trim() || v.trim() !== v || [...v].length > 200))
    )
      return false;
    return !risk?.blocked && (!risk?.confirm || decisions.value[r.key].confirm);
  }),
);
const affected = computed(() =>
  (draft.value?.agents ?? []).filter((agent) =>
    rows.value.some((r) => {
      if (!["take", "reset"].includes(decisions.value[r.key].action)) return false;
      return [
        "sessionTitle.enabled",
        "sessionTitle.perAgent." + agent,
        "general.collaborationStyle",
        "general.agentCollaborationStyles." + agent,
      ].includes(r.key);
    }),
  ),
);
const matchingTitle = computed(() =>
  joining.value && !draft.value?.profile
    ? tr("沿用默认值的偏好", "Preferences using defaults")
    : tr("相同的偏好", "Matching preferences"),
);
const sheetTitle = computed(() => {
  if (stage.value === "leave") return tr("断开本机", "Disconnect this device");
  if (editingScope.value) return tr("同步范围", "Sync scope");
  if (stage.value === "setup") return tr("管理同步", "Manage sync");
  if (showMatching.value) return matchingTitle.value;
  if (stage.value === "review") {
    if (mode.value === "restore") return tr("确认恢复并断开", "Confirm restore and disconnect");
    if (mode.value === "undo") return tr("确认撤销上次接收", "Confirm undo");
    return tr("确认所选改动", "Confirm changes");
  }
  if (mode.value === "restore") return tr("恢复接入前的偏好", "Restore original preferences");
  if (mode.value === "undo") return tr("撤销上次接收", "Undo last import");
  if (!joining.value) return tr("核对差异", "Review differences");
  return draft.value?.profile ? tr("加入共享配置", "Join profile") : tr("创建共享配置", "Create profile");
});
const setupListTitle = computed(() => {
  if (showMatching.value || !differences.value.length) return undefined;
  if (!draft.value?.profile) return tr("要共享的本机偏好", "Preferences to share");
  const n = differences.value.length;
  return tr("选择如何处理 " + n + " 项差异", n === 1 ? "Review 1 difference" : "Review " + n + " differences");
});
const sheetSubtitle = computed(() => {
  if (editingScope.value)
    return tr("默认同步 36 项，可按需添加其他偏好。", "36 preferences sync by default. Choose any extras below.");
  const view = draft.value;
  if (!view || stage.value === "setup") return;
  const path = useCloud.value ? tr("iCloud 云盘 / AskHuman", "iCloud Drive / AskHuman") : view.folder;
  const devices = view.devices?.join(tr("、", ", "));
  return devices ? path + tr("  ·  来自", "  ·  From ") + devices : path;
});
function label(key: string) {
  if (key.startsWith("general.agentCollaborationStyles.")) return key.split(".").pop() + tr(" 协作风格", " style");
  return labels[key]?.[zh.value ? 0 : 1] ?? key;
}
function date(ms?: number) {
  return ms ? new Date(ms).toLocaleString(zh.value ? "zh-CN" : "en") : "—";
}
function name(id: string) {
  const items: Record<string, [string, string]> = {
    take: ["采用共享值", "Use shared"],
    send: ["共享本机值", "Share mine"],
    pin: ["仅本机保留", "This device only"],
    later: ["稍后决定", "Decide later"],
    same: ["已一致", "In sync"],
    reset: ["各自跟随版本", "Use app defaults"],
    merge: ["手动合并", "Merge manually"],
    local: ["应用到本机", "Apply here"],
    folder: ["写入共享文件夹", "Write to folder"],
    both: ["应用到本机并共享", "Apply and publish"],
    diff: ["有差异", "Differences"],
    all: ["全部", "All"],
    conflict: ["两边有不同选择", "Different choices"],
    deferred: ["待决定", "Deferred"],
    confirm: ["需本机确认", "Needs approval"],
    blocked: ["等待支持", "Waiting for support"],
    version: ["版本不支持，保留原值", "Unsupported value, keeping yours"],
    rex: ["Rex 不可用", "Rex unavailable"],
    application: ["缺少应用或接入", "App or integration unavailable"],
    tasks: ["已开启 Agent 任务，需保持常驻", "Agent tasks require the daemon"],
    shortcut: ["本机不支持此快捷键", "Shortcut unavailable"],
    background: [
      "关闭防护后，后台任务完成可能再次唤醒 Cursor 并消耗额度。",
      "Background completions may wake Cursor and consume usage.",
    ],
    max: ["放宽 Max 限制可能增加用量和费用。", "Allowing Max may increase usage and costs."],
    login: ["允许在本机上添加 AskHuman 登录启动项。", "Allow an AskHuman login item on this device."],
  };
  return items[id]?.[zh.value ? 0 : 1] ?? id;
}
const values: Record<string, string> = {
  dark: "深色",
  light: "浅色",
  system: "系统",
  auto: "跟随系统",
  blur: "模糊",
  glass: "玻璃",
  solid: "纯色",
  none: "无",
  document: "文档",
  alert: "提醒",
  terminal: "终端",
  desktop: "桌面应用",
  rex: "Rex",
  "enforce-off": "强制关闭",
  inherit: "沿用 Cursor 设置",
  keepalive: "常驻",
  activity: "按需运行",
  active: "活跃时",
  always: "始终",
  off: "关闭",
  custom: "自定义",
  aligned: "充分对齐",
  autonomous: "自主",
  "by-workspace": "按工作区",
  shared: "共享",
  "per-task": "按任务",
  zh: "简体中文",
  en: "English",
  cmdEnter: "⌘ + Enter",
  enter: "Enter",
};
function display(value: Preference, key: string): string {
  if (value == null) {
    if (key === "sessionTitle.enabled" || key === "channels.autoActivation")
      return tr("开启 · 跟随版本", "On · app default");
    if (key === "general.historyLimit") return tr("2000 · 跟随版本", "2000 · app default");
    return tr("跟随默认", "Default");
  }
  if (typeof value === "boolean")
    return (
      (value ? tr("开启", "On") : tr("关闭", "Off")) +
      (key === "sessionTitle.enabled" || key === "channels.autoActivation"
        ? tr(" · 已固定", " · explicit")
        : "")
    );
  if (typeof value === "number" && key === "general.historyLimit")
    return value === 0
      ? tr("0（停止新增）", "0 (stop recording)")
      : `${value}${tr(" · 已固定", " · explicit")}`;
  if (Array.isArray(value)) return value.map((s, i) => i + 1 + ". " + s).join("\n") || tr("空列表", "Empty list");
  if (typeof value === "object") return [display(value.style, key), value.customText].filter(Boolean).join("\n");
  if (value === "") return tr("无", "None");
  return zh.value ? (values[value] ?? String(value)) : String(value);
}
function warn(risk?: Impact) {
  if (risk?.blocked) return name(risk.blocked);
  if (risk?.confirm === "history")
    return tr(
      "下次按新上限清理时，预计会移除 " + risk.count + " 条现有记录，无法撤销。",
      "The next trim could permanently remove " + risk.count + " existing records.",
    );
  return risk?.confirm ? name(risk.confirm) : "";
}
function change(r: PreferenceRow, event: Event) {
  const [action, index] = (event.target as HTMLSelectElement).value.split("/");
  const decision: Decision = { action: action as Action, token: r.token, index: Number(index ?? 0) };
  if (action === "merge") {
    const lists = [r.local, ...r.candidates.map((c) => c.effective)].filter(Array.isArray);
    decision.merged = Array.from(new Set(lists.flat()));
  }
  decisions.value[r.key] = decision;
}
function previous(r: PreferenceRow, group: string) {
  return group === "folder"
    ? r.candidates.map((c) => display(c.effective, r.key)).join(" / ") || "—"
    : display(r.local, r.key);
}
async function run(work: () => Promise<void>) {
  busy.value = true;
  error.value = "";
  notice.value = "";
  try {
    await work();
  } catch (e) {
    error.value = String(e);
  } finally {
    downloading.value = "";
    busy.value = false;
  }
}
function close() {
  stage.value = "home";
  draft.value = undefined;
  optional.value = [];
  previousScope.value = undefined;
  decisions.value = {};
  error.value = "";
  notice.value = "";
}
function command(op: PreferencesRequest["op"]) {
  void run(async () => {
    status.value = await preferenceSync({ op });
    close();
  });
}
function request(): PreferencesRequest {
  return {
    op: "preview",
    mode: mode.value,
    icloud: useCloud.value || undefined,
    folder: draft.value?.connected || useCloud.value ? undefined : draft.value?.folder,
    alias: alias.value,
    optional: optional.value,
  };
}
function compare(view: SyncView, preserve = false) {
  draft.value = view;
  decisions.value = Object.fromEntries(
    (view.rows ?? []).map((r) => {
      const previous = decisions.value[r.key];
      return [r.key, preserve && previous?.token === r.token ? previous : { token: r.token, action: r.action }];
    }),
  );
  showMatching.value = false;
  stage.value = "compare";
}
function start(which: PreferencesRequest["mode"] = "", target: "scope" | "icloud" | "default" = "default") {
  void run(async () => {
    let folder: string | undefined;
    useCloud.value = target === "icloud";
    if (!status.value.connected && !useCloud.value) {
      const path = await open({ directory: true, multiple: false });
      if (typeof path !== "string") return;
      folder = path;
    }
    mode.value = which;
    const view = await preferenceSync({
      op: "preview",
      folder,
      icloud: useCloud.value || undefined,
      mode: which,
      optional: !status.value.connected ? optional.value : undefined,
    });
    draft.value = view;
    optional.value = view.optional ?? [];
    alias.value = view.alias ?? "";
    if (target === "scope") stage.value = "scope";
    else compare(view);
  });
}
function apply() {
  void run(async () => {
    const result = await preferenceSync({
      ...request(),
      op: "apply",
      profile: draft.value!.profile,
      create: !draft.value!.profile,
      choices: decisions.value,
    });
    status.value = result;
    if (result.stale?.length) {
      const stale = result.stale;
      useCloud.value = false;
      const next = await preferenceSync({ op: "preview" });
      compare(next);
      notice.value =
        tr("其余选择已应用。请重新核对以下变化项 ", "Other choices applied. Review changed settings ") +
        stale.map(label).join(" · ");
    } else {
      close();
      if (!result.connected) notice.value = tr("已断开，文件夹中的副本仍保留。", "Disconnected. Shared copies remain.");
    }
  });
}

function setOptional(key: string, on: boolean) {
  optional.value = on ? [...optional.value, key] : optional.value.filter((k) => k !== key);
}
function scope() {
  if (stage.value === "home") {
    start("", "scope");
    return;
  }
  previousScope.value = optional.value;
  stage.value = "scope";
}
function finishScope() {
  if (joining.value) refreshSetup();
  else stage.value = "setup";
}
function dismiss() {
  if (showMatching.value) showMatching.value = false;
  else if (editingScope.value && previousScope.value) {
    optional.value = previousScope.value;
    stage.value = joining.value ? "compare" : "setup";
    error.value = "";
  } else close();
}
function refreshSetup() {
  void run(async () => {
    const view = await preferenceSync({ ...request(), alias: alias.value.trim() || undefined });
    compare(view, true);
  });
}
function describe(r: PreferenceRow) {
  const from = display(r.local, r.key);
  if (r.action === "same") return from;
  if (mode.value) return from + " → " + display(r.candidates[0].effective, r.key);
  const local = tr("本机", "Here");
  if (r.key === "general.quickReplies" || r.key.toLowerCase().includes("collaborationstyle")) return "";
  const summarize = (device: string, v: Preference) => {
    if (r.key === "sessionTitle.enabled" || r.key === "channels.autoActivation") {
      if (v == null) return device + tr("跟随版本开启", " on by default");
      return device + (v ? tr("已开启", " on") : tr("已关闭", " off"));
    }
    if (typeof v === "boolean") return device + (v ? tr("已开启", " on") : tr("已关闭", " off"));
    if (r.key === "general.historyLimit" && v == null) {
      return device + tr("跟随版本保留 2000 条", " keeps 2000 by default");
    }
    if (r.key.endsWith("istoryLimit")) {
      return device + (v === 0 ? tr("停止新增", " stops recording") : tr("保留 " + v + " 条", " keeps " + v));
    }
    return device + tr("为", " · ") + display(v, r.key);
  };
  return [summarize(local, r.local), ...r.candidates.map((c) => summarize(c.item.author, c.effective))].join(
    tr("，", ", "),
  );
}
function guidance(r: PreferenceRow) {
  const warnings = r.candidates.map((c) => warn(c.impact)).filter(Boolean);
  if (r.resolves)
    warnings.push(
      tr(
        "两份修改都已发布，确定结果后会同步到其他设备。",
        "Both versions were published. Your resolution will be shared.",
      ),
    );
  if (r.reason === "version") warnings.push(name("version"));
  return warnings.join(" ");
}
function source(r: PreferenceRow) {
  const saved = r.saved ? tr("本机配置已保存", "Saved locally") : tr("本机跟随版本", "App default");
  const shared = r.candidates.map((c) => c.item.author + " · " + date(c.item.at));
  const common = r.hasBase ? tr("共同值", "Common value") + " · " + display(r.common, r.key) : "";
  return [saved, ...shared, common].filter(Boolean).join("\n");
}
function isText(r: PreferenceRow) {
  return r.key === "general.quickReplies" || r.key.toLowerCase().includes("collaborationstyle");
}
</script>

<template>
  <div :aria-busy="busy">
    <SPageHead :title="t('settings.preferenceSync')" />
    <template v-if="stage === 'home'">
      <SCallout v-if="loadError || error" tone="err">{{ message(loadError || error) }}</SCallout>
      <SCallout v-if="downloading" tone="info">{{ progress }}</SCallout>
      <SCallout v-if="notice" tone="info">{{ notice }}</SCallout>
    </template>

    <SGroup
      v-if="!status.connected"
      :title="tr('选择同步位置', 'Choose a sync location')"
      :footer="
        tr(
          '选好位置后可以先核对偏好。确认前不会开启同步。',
          'Review your preferences first. Sync starts only when you confirm.',
        )
      "
    >
      <SRow
        v-if="isMac"
        link
        data-testid="use-icloud"
        :disabled="busy"
        :title="tr('iCloud 云盘', 'iCloud Drive')"
        :desc="tr('使用 iCloud 云盘中的 AskHuman 文件夹', 'Use the AskHuman folder in iCloud Drive')"
        @click="start('', 'icloud')"
      >
        <template #lead><SIcon class="location-icon" name="cloud" /></template>
      </SRow>
      <SRow
        link
        data-testid="choose-folder"
        :disabled="busy"
        :title="isMac ? tr('其他文件夹', 'Other folder') : tr('选择文件夹', 'Choose a folder')"
        :desc="tr('选择所有设备都能访问的文件夹', 'Choose a folder available on all your devices')"
        @click="start()"
      >
        <template #lead><SIcon class="location-icon" name="folder" /></template>
      </SRow>
    </SGroup>
    <SGroup v-else>
      <SRow :title="tr('同步文件夹', 'Sync folder')" :desc="status.folder">
        <SPill :tone="tone" dot flat>{{ stateLabel }}</SPill>
      </SRow>
      <SRow link :title="tr('同步范围', 'Sync scope')" :disabled="busy || status.paused" @click="scope">
        <SPill dot flat>{{ scopeLabel(status.optional) }}</SPill>
      </SRow>
      <SRow
        link
        :disabled="busy || status.paused"
        :title="tr('核对差异', 'Compare preferences')"
        @click="start()"
      >
        <SPill :tone="waiting ? 'warn' : 'muted'" flat>{{
          waiting ? waiting + tr(" 项待处理", " pending") : tr("查看", "View")
        }}</SPill>
      </SRow>
    </SGroup>
    <template v-if="status.connected">
      <SCallout v-for="(issue, key) in status.issues" :key="key" tone="warn">
        {{ key === "folder" ? tr("同步文件夹", "Sync folder") : key }} · {{ message(issue) }}
      </SCallout>
      <SGroup>
        <SRow
          v-if="status.icloud && status.folder"
          :title="tr('保留下载', 'Keep Downloaded')"
          :desc="
            tr(
              '在访达中右键点「AskHuman Preferences」，选择「保留下载」，避免系统回收本地副本。',
              'In Finder, Control-click AskHuman Preferences and choose Keep Downloaded to keep a local copy.',
            )
          "
        >
          <button
            class="btn"
            data-testid="show-sync-folder"
            :disabled="busy"
            @click="run(() => openPath(status.folder!))"
          >
            {{ tr("在访达中显示", "Show in Finder") }}
          </button>
        </SRow>
        <SRow
          :title="tr('最近检查', 'Last check')"
          :desc="date(status.checked)"
          :tip="
            tr(
              '文件写入本机后，由同步服务送达其他设备。',
              'Your folder provider transfers shared files after local writes.',
            )
          "
        >
          <button class="btn" :disabled="busy || status.paused" @click="command('check')">
            {{ tr("立即检查", "Check now") }}
          </button>
        </SRow>
        <SRow :title="tr('暂停同步', 'Pause sync')">
          <SSwitch
            :model-value="!!status.paused"
            :disabled="busy"
            :label="tr('暂停同步', 'Pause sync')"
            @change="command($event ? 'pause' : 'resume')"
          />
        </SRow>
        <SAdvanced>
          <SRow :title="tr('写入文件夹', 'Written to folder')"
            ><span class="sx-value">{{ date(status.written) }}</span></SRow
          >
          <SRow :title="tr('应用到本机', 'Applied here')"
            ><span class="sx-value">{{ date(status.applied) }}</span></SRow
          >
          <SRow v-if="status.pins?.length" :title="name('pin')" :desc="status.pins.map(label).join(' · ')" />
          <SRow
            v-if="Object.keys(status.issues ?? {}).some((k) => k !== 'folder')"
            link
            :disabled="busy"
            :title="tr('重新应用规则', 'Retry rules')"
            @click="command('retry')"
          />
          <SRow
            v-if="status.canUndo"
            link
            :disabled="busy || status.paused"
            :title="tr('撤销上次接收', 'Undo last import')"
            @click="start('undo')"
          />
          <SRow
            link
            :disabled="busy"
            :title="tr('断开本机', 'Disconnect this device')"
            @click="stage = 'leave'"
          />
        </SAdvanced>
      </SGroup>
    </template>

    <PreferenceSetupSheet
      v-if="stage !== 'home'"
      :title="sheetTitle"
      :subtitle="sheetSubtitle"
      :busy="busy"
      @dismiss="dismiss"
    >
      <SCallout v-if="error" tone="err">{{ message(error) }}</SCallout>
      <SCallout v-if="downloading" tone="info">{{ progress }}</SCallout>
      <SCallout v-if="notice" tone="info">{{ notice }}</SCallout>

      <SGroup
        v-if="(stage === 'compare' || stage === 'review') && scopeChanges.length"
        :title="tr('同步范围', 'Sync scope')"
      >
        <SRow v-for="key in scopeChanges" :key="key" :title="label(key)">
          <span class="sx-value">
            {{ optional.includes(key) ? tr("新增同步", "Start syncing") : tr("停止同步", "Stop syncing") }}
          </span>
        </SRow>
      </SGroup>

      <template v-if="stage === 'leave'">
        <SGroup
          :footer="
            tr('共享文件仍会保留，已清理的历史无法恢复。', 'Shared files remain. Deleted history cannot be recovered.')
          "
        >
          <SRow
            link
            :title="tr('预览恢复接入前的值', 'Preview original preferences')"
            :disabled="busy"
            @click="start('restore')"
          />
          <SRow :title="tr('保留当前值并断开', 'Keep current values')">
            <button class="btn btn-danger" :disabled="busy" @click="command('disconnect')">
              {{ tr("断开", "Disconnect") }}
            </button>
          </SRow>
        </SGroup>
      </template>
      <template v-else-if="editingScope">
        <SGroup
          :footer="
            tr(
              '凭据、连接、授权、窗口尺寸和历史内容仅留在本机。',
              'Credentials, connections, permissions, window sizes and history stay here.',
            )
          "
        >
          <SAdvanced :title="tr('默认同步的 36 项', '36 standard preferences')">
            <SRow v-for="key in Object.keys(labels).slice(0, 36)" :key="key" :title="label(key)" />
          </SAdvanced>
        </SGroup>
        <SGroup
          :title="tr('可选偏好', 'Optional preferences')"
          :footer="
            tr(
              '文件夹中的文字可被访问者读取。取消勾选会停止同步，已发布的副本仍会保留。',
              'People with access to the folder can read shared text. Opting out stops sync but leaves earlier copies.',
            )
          "
        >
          <template #action>
            <button class="btn" type="button" @click="optional = allOptionalSelected ? [] : [...optionalPreferences]">
              {{ allOptionalSelected ? tr("取消全选", "Deselect all") : tr("全选", "Select all") }}
            </button>
          </template>
          <SRow v-for="key in optionalPreferences" :key="key" :title="label(key)">
            <SSwitch :label="label(key)" :model-value="optional.includes(key)" @change="setOptional(key, $event)" />
          </SRow>
        </SGroup>
      </template>
      <template v-else-if="stage === 'setup'">
        <SGroup>
          <SRow :title="tr('同步文件夹', 'Sync folder')" :desc="draft?.folder" />
          <SRow :title="tr('设备别名', 'Device alias')">
            <input class="input device-name" maxlength="40" :aria-label="tr('设备别名', 'Device alias')" v-model="alias" />
          </SRow>
          <SRow link :title="tr('同步范围', 'Sync scope')" :disabled="busy" @click="scope">
            <SPill dot flat>{{ scopeLabel(optional) }}</SPill>
          </SRow>
        </SGroup>
      </template>
      <template v-else-if="stage === 'compare'">
        <SGroup v-if="joining && !showMatching">
          <SRow :title="tr('本机名称', 'Device name')">
            <input
              class="input device-name"
              :title="alias"
              maxlength="40"
              :aria-label="tr('本机名称', 'Device name')"
              v-model="alias"
            />
          </SRow>
          <SRow link data-testid="setup-scope" :title="tr('同步范围', 'Sync scope')" :disabled="busy" @click="scope">
            <span class="sx-value">{{ setupScope }}</span>
          </SRow>
        </SGroup>
        <SCallout v-if="joining && !draft?.profile && !showMatching" tone="info">
          {{
            tr(
              "将用本机偏好创建共享配置。若另一台设备已创建，请先等文件同步完成。",
              "This device will create the profile. If another device already created it, wait for its files to arrive.",
            )
          }}
          <template v-if="draft?.icloud" #action>
            <button class="btn" :disabled="busy" @click="refreshSetup">{{ tr("重新检查", "Check again") }}</button>
          </template>
        </SCallout>
        <SGroup v-if="visibleRows.length || !scopeChanges.length" :title="joining ? setupListTitle : undefined">
          <SRow
            v-if="!visibleRows.length"
            :title="
              joining && !draft?.profile
                ? tr('所有偏好均使用默认值', 'All preferences use defaults')
                : tr('没有需要处理的差异', 'No differences to review')
            "
          />
          <SRow v-for="r in visibleRows" :key="r.key" :tip="guidance(r) || undefined">
            <template #title
              ><span :title="source(r)">{{ label(r.key) }}</span></template
            >
            <template #desc v-if="!isText(r)">
              <span :title="source(r)">{{ describe(r) }}</span>
              <span v-if="r.resolves" class="sx-line"
                >{{ tr("共同值", "Common value") }} · {{ display(r.common, r.key) }}</span
              >
            </template>
            <select
              v-if="!mode"
              class="select"
              :aria-label="label(r.key)"
              data-testid="preference-choice"
              :value="
                decisions[r.key].action === 'take' ? 'take/' + (decisions[r.key].index ?? 0) : decisions[r.key].action
              "
              @change="change(r, $event)"
            >
              <option v-if="r.action === 'same' || (r.pinned && !r.candidates.length)" value="same">
                {{
                  r.pinned
                    ? tr("恢复同步", "Resume")
                    : joining && !draft?.profile
                      ? tr("沿用默认值", "Use defaults")
                      : name("same")
                }}
              </option>
              <template v-if="r.action !== 'same'">
                <option v-for="(c, i) in r.candidates" :key="i" :value="'take/' + i" :disabled="!!c.impact.blocked">
                  {{ name("take") }} {{ r.candidates.length > 1 ? c.item.author : "" }}
                </option>
                <option v-if="r.reason !== 'version'" value="send">{{ name("send") }}</option>
                <option v-if="r.key === 'general.quickReplies' && r.candidates.length" value="merge">
                  {{ name("merge") }}
                </option>
                <option v-if="!r.resetImpact.blocked && r.reason !== 'version'" value="reset">
                  {{ name("reset") }}
                </option>
                <option value="later">{{ name("later") }}</option>
              </template>
              <option value="pin">{{ name("pin") }}</option>
            </select>
            <template v-if="isText(r) || (joining && (impact(r)?.confirm || impact(r)?.blocked))" #below>
              <details v-if="isText(r)" :open="decisions[r.key].action === 'merge'">
                <summary>{{ tr("查看内容", "Compare text") }}</summary>
                <div v-if="r.hasBase" class="sx-row-sub">
                  {{ tr("共同值", "Common value") }} · {{ display(r.common, r.key) }}
                </div>
                <div class="sync-copy">{{ alias }}<br />{{ display(r.local, r.key) }}</div>
                <div v-for="(c, i) in r.candidates" :key="i" class="sync-copy">
                  {{ c.item.author }}<br />{{ display(c.effective, r.key) }}
                  <div
                    v-for="(line, n) in wordingChanges(r.local, c.effective)"
                    :key="n"
                    :class="line.startsWith('+') ? 'added' : 'removed'"
                  >
                    {{ line }}
                  </div>
                </div>
              </details>
              <label v-if="decisions[r.key].action === 'merge'" class="sx-row-sub">
                {{
                  tr(
                    "每行一条，最多 10 条，每条 200 字。请核对顺序和删除项。",
                    "One reply per line, up to 10 replies of 200 characters. Review order and deletions.",
                  )
                }}
                <textarea
                  class="input"
                  rows="5"
                  :value="decisions[r.key].merged?.join('\n')"
                  @input="decisions[r.key].merged = ($event.target as HTMLTextAreaElement).value.split('\n')"
                />
              </label>
              <label v-if="joining && impact(r)?.confirm" class="approval">
                <input type="checkbox" v-model="decisions[r.key].confirm" />
                <span>{{ warn(impact(r)) }} {{ tr("我确认此项", "I approve") }}</span>
              </label>
              <p v-if="joining && impact(r)?.blocked" class="sx-row-sub warn">{{ warn(impact(r)) }}</p>
            </template>
          </SRow>
        </SGroup>
        <SGroup v-if="!mode && !showMatching && matching.length">
          <SRow link :title="matchingTitle" @click="showMatching = true">
            <SPill dot flat>{{ matching.length }}{{ tr(" 项", " items") }}</SPill>
          </SRow>
        </SGroup>
        <p v-if="joining && !showMatching && affected.length" class="sx-group-footer">
          {{ tr("可能需要刷新规则", "Rules may refresh") }} · {{ affected.join("、") }} ·
          {{ tr("MCP 工具变化在新连接生效", "MCP changes apply on reconnect") }}
        </p>
      </template>
      <template v-else-if="stage === 'review'">
        <SGroup v-if="!groups.length && !scopeChanges.length">
          <SRow :title="tr('偏好值已一致，只更新同步设置。', 'Preferences match. Only sync settings will change.')" />
        </SGroup>
        <SGroup v-for="g in groups" :key="g.id" :title="name(g.id) + ' · ' + g.rows.length">
          <SRow v-for="r in g.rows" :key="r.key" :title="label(r.key)">
            <template #desc>
              <span class="value"
                >{{ previous(r, g.id)
                }}<template v-if="!['pin', 'later'].includes(g.id)">
                  → {{ display(proposed(r), r.key) }}</template
                ></span
              >
            </template>
            <template #below v-if="impact(r)?.confirm || impact(r)?.blocked">
              <label v-if="impact(r)?.confirm" class="approval">
                <input type="checkbox" v-model="decisions[r.key].confirm" />
                <span>{{ warn(impact(r)) }} {{ tr("我确认此项", "I approve") }}</span>
              </label>
              <p v-else class="sx-row-sub warn">{{ warn(impact(r)) }}</p>
            </template>
          </SRow>
        </SGroup>
        <p v-if="mode" class="sx-group-footer">
          {{
            mode === "restore"
              ? tr("只恢复本机并断开，共享目录不变。", "Restore here and disconnect. Shared files remain.")
              : tr(
                  "撤销会作为新修改共享，已清理的历史无法恢复。",
                  "Undo publishes a new change. Deleted history cannot be recovered.",
                )
          }}
        </p>
        <p v-if="affected.length" class="sx-group-footer">
          {{ tr("可能需要刷新规则", "Rules may refresh") }} · {{ affected.join("、") }} ·
          {{ tr("MCP 工具变化在新连接生效", "MCP changes apply on reconnect") }}
        </p>
      </template>
      <p
        v-if="
          (stage === 'compare' || stage === 'review') &&
          !allowed &&
          rows.some((r) => decisions[r.key].action === 'merge')
        "
        class="sx-row-sub warn"
      >
        {{ tr("请核对合并后的回复格式及待确认项目。", "Check merged replies and any pending approvals.") }}
      </p>
      <template #actions>
        <button v-if="stage === 'leave'" class="btn" :disabled="busy" @click="close">{{ tr("取消", "Cancel") }}</button>
        <template v-else-if="editingScope">
          <span v-if="joining" class="action-note">{{ tr("完成后自动更新差异", "Changes update automatically") }}</span>
          <button v-else class="btn" :disabled="busy" @click="dismiss">{{ tr("取消", "Cancel") }}</button>
          <button class="btn btn-primary" :disabled="busy" @click="finishScope">
            {{ tr("完成", "Done") }}
          </button>
        </template>
        <template v-else-if="stage === 'setup'">
          <button class="btn" :disabled="busy" @click="close">{{ tr("取消", "Cancel") }}</button>
          <button
            class="btn btn-primary"
            :disabled="busy || !alias.trim()"
            @click="run(async () => compare(await preferenceSync(request())))"
          >
            {{ tr("预览差异", "Preview") }}
          </button>
        </template>
        <button v-else-if="showMatching" class="btn" :disabled="busy" @click="dismiss">{{ tr("返回", "Back") }}</button>
        <template v-else-if="joining">
          <span class="action-note" aria-live="polite">
            {{
              busy
                ? tr("正在处理…", "Working…")
                : !allowed
                  ? tr("请核对待确认的项目", "Review pending changes")
                  : summary
            }}
          </span>
          <button class="btn" :disabled="busy" @click="close">{{ tr("取消", "Cancel") }}</button>
          <button
            class="btn btn-primary"
            data-testid="enable-sync"
            :disabled="busy || !alias.trim() || !allowed"
            @click="apply"
          >
            {{ draft?.profile ? tr("加入并开启同步", "Join & Sync") : tr("创建并开启同步", "Create & Sync") }}
          </button>
        </template>
        <template v-else-if="stage === 'compare'">
          <button class="btn" :disabled="busy" @click="close">{{ tr("取消", "Cancel") }}</button>
          <button class="btn btn-primary" :disabled="busy" @click="stage = 'review'">
            {{ tr("下一步", "Next") }}
          </button>
        </template>
        <template v-else-if="stage === 'review'">
          <button class="btn" :disabled="busy" @click="stage = 'compare'">{{ tr("返回", "Back") }}</button>
          <button class="btn btn-primary" :disabled="busy || !allowed" @click="apply">
            {{ mode === "restore" ? tr("恢复并断开", "Restore and disconnect") : tr("应用所选改动", "Apply changes") }}
          </button>
        </template>
      </template>
    </PreferenceSetupSheet>
  </div>
</template>

<style scoped>
.location-icon {
  width: 22px;
  height: 22px;
  stroke-width: 1.25;
  color: var(--text-secondary);
}
.action-note {
  margin-right: auto;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.5;
}
.pref-sheet .device-name,
.pref-sheet .select {
  box-sizing: border-box;
  width: 158px;
  max-width: 100%;
  height: 28px;
}
.pref-sheet .device-name:not(:focus) {
  text-overflow: ellipsis;
}
.pref-sheet .select {
  padding: 0 32px 0 10px;
  background-position: right 10px center;
  text-overflow: ellipsis;
}
.pref-sheet :deep(.sx-row-main) {
  flex-basis: 0;
}
.pref-sheet :deep(.sx-row.stack:has(details)) {
  row-gap: 6px;
}
.pref-sheet :deep(.sx-row-ctl) {
  min-width: 0;
}
.pref-sheet :deep(.sx-row-below) {
  min-width: 0;
}

.approval {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  color: var(--text-primary);
  font-size: 12px;
  line-height: 18px;
}
.approval input {
  /* Center the box on the first line even when the confirmation wraps. */
  flex: none;
  width: 14px;
  height: 14px;
  margin: 2px 0;
  accent-color: var(--accent);
}
.value,
.sync-copy {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  user-select: text;
}
.sync-copy {
  margin-block: 8px;
  font-size: 13px;
}
.added {
  color: var(--sx-ok);
}
.removed {
  color: var(--sx-err);
}
summary {
  cursor: pointer;
  color: var(--sx-info);
  font-size: 12px;
}
textarea.input {
  width: 100%;
  height: auto;
  margin-top: 6px;
  resize: vertical;
}
</style>
