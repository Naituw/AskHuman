// The real Agent window with a local, in-memory replacement for the desktop host.
import { createApp } from "vue";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/controls.css";
import { i18n, applyLanguage, ensureLocaleReady } from "../i18n";
import { applyTheme } from "../lib/theme";
import type { AgentRecord } from "../lib/types";
import AgentsView from "../views/AgentsView.vue";
import ForkTaskView from "../views/ForkTaskView.vue";
import NewTaskView from "../views/NewTaskView.vue";
import "./agent-window.css";
import { detailFrame, localAgents, localHost, readinessList, remoteHosts, sampleMarks, sampleTodos, transcriptPage, type SceneId } from "./agentWindowMock";

const el = (id: string) => document.getElementById(id)!;
const params = new URLSearchParams(location.search);
const scene = (params.get("scene") ?? "default") as SceneId;
const dark = params.has("dark");
const lang = params.get("lang") ?? "zh";

// The window remembers whether its sidebar was hidden; the page decides it from the address.
localStorage.setItem("askhuman.console.sidebar", params.get("side") === "closed" ? "closed" : "open");
document.documentElement.classList.toggle("capture", params.has("capture"));
document.documentElement.classList.toggle("macos", !params.has("windows"));
el("desk").classList.toggle("narrow", params.has("narrow"));
document.querySelectorAll<HTMLButtonElement>("#scenes [data-scene]").forEach((button) => {
  button.classList.toggle("on", button.dataset.scene === scene);
  button.addEventListener("click", () => reload({ scene: button.dataset.scene! }));
});
el("narrow").classList.toggle("on", params.has("narrow"));
el("dark").classList.toggle("on", dark);
el("narrow").addEventListener("click", () => reload({ narrow: params.has("narrow") ? null : "1" }));
el("dark").addEventListener("click", () => reload({ dark: dark ? null : "1" }));
el("lang").addEventListener("click", () => reload({ lang: lang === "zh" ? "en" : "zh" }));
el("newtask").addEventListener("click", () => document.querySelector<HTMLElement>('[data-testid="new-task-button"]')?.click());
function reload(change: Record<string, string | null>) {
  const next = new URLSearchParams(location.search);
  for (const [key, value] of Object.entries(change)) value === null ? next.delete(key) : next.set(key, value);
  location.search = next.toString();
}

const agents = localAgents(scene);
const hosts = [localHost(), ...remoteHosts(scene)];
let channel: { onmessage: (message: unknown) => void } | null = null;
const byId = (sessionId: string | null): AgentRecord | undefined => agents.find((a) => a.sessionId === sessionId);

mockWindows("main");
mockIPC((cmd, args) => {
  const payload = (args ?? {}) as Record<string, unknown>;
  switch (cmd) {
    case "agents_init":
      return { theme: dark ? "dark" : "light", lang, popupSubmitKey: "cmdEnter", newTaskSupported: true };
    case "agents_start_subscription":
      // The window registers its listeners first and only then asks for the subscription.
      if (scene !== "loading") setTimeout(() => void emit("agents-updated", agents), 30);
      return null;
    case "agents_focus": {
      const record = byId(payload.sessionId as string | null);
      if (record) setTimeout(() => void emit("agent-detail", detailFrame(record)), 20);
      return null;
    }
    case "fork_task_init": {
      const record = agents[0];
      return {
        theme: dark ? "dark" : "light", lang, popupSubmitKey: "cmdEnter", permissionPrompt: "ask",
        source: { sessionId: record.sessionId, seq: record.seq, kind: record.kind, title: record.title, cwd: record.cwd, state: record.state },
      };
    }
    case "console_transcript":
      return transcriptPage();
    case "desktop_v7_connect":
      channel = payload.events as typeof channel;
      return 1;
    case "desktop_v7_send": {
      const operation = payload.operation as { op?: string };
      if (operation.op === "consoleSubscribeV7" && scene !== "loading") {
        setTimeout(() => channel?.onmessage({ type: "desktopV7", event: "consoleState", hosts }), 40);
      }
      return null;
    }
    case "away_cached": {
      // `?away=away|mute` sets the first session on its own, as the header menu would.
      const own = params.get("away");
      const sessions = own ? [{ sessionKey: `sid:${agents[0].sessionId}`, mode: own, sinceMs: Date.now() - 3_600_000, replies: 0 }] : [];
      return { global: null, sessions, escalatedWaiting: 0 };
    }
    case "console_diff_stat":
      // The unstaged changes of the project, as the bar over the box one writes in shows them (`?diff=0` for a clean tree).
      return {
        root: payload.project,
        files: params.get("diff") === "0" ? [] : [
          { path: "src/views/AgentsView.vue", kind: "M", adds: 162, dels: 88 },
          { path: "src/views/console/shell.css", kind: "A", adds: 210, dels: 0 },
          { path: "src/views/console/SidebarHead.vue", kind: "M", adds: 74, dels: 31 },
        ],
      };
    case "session_marks_load":
      return sampleMarks();
    case "session_marks_remote_load":
      return {};
    case "interject_peek":
      return { text: "", entries: 0, attachments: [] };
    case "new_task_projects":
    case "new_task_projects_refreshed":
      return [
        { path: "/Users/wutian/Developer/HumanInLoop", label: "HumanInLoop", pinned: true, source: "workspace" },
        { path: "/Users/wutian/Developer/DemoApp", label: "DemoApp", pinned: false, source: "workspace" },
        { path: "/Users/wutian/Developer/ios-notes", label: "ios-notes", pinned: false, source: "workspace" },
        { path: "/Users/wutian/Developer/relay", label: "relay", pinned: false, source: "workspace" },
        { path: "/Users/wutian/Developer/docs", label: "docs", pinned: false, source: "todos" },
      ];
    case "new_task_init":
      return { theme: dark ? "dark" : "light", lang, popupSubmitKey: "cmdEnter", permissionPrompt: "ask" };
    case "agent_task_readiness":
      return readinessList();
    case "new_task_options":
      return { listed: false, models: [], default: { label: null, efforts: [], defaultEffort: null }, speedControl: false, maxControl: false };
    case "new_task_skills":
      return { skills: [], deliveryMode: "guidedAll", truncated: false };
    case "project_key_of":
      return payload.dir as string;
    case "todos_list":
      return String(payload.project).endsWith("HumanInLoop") ? sampleTodos() : [];
    case "todos_projects":
      return [{ key: "/Users/wutian/Developer/HumanInLoop", name: "HumanInLoop", count: 7, history: 3, kind: "withTodos" }];
    default:
      console.debug("[agent-window prototype] unhandled command", cmd, args);
      return null;
  }
}, { shouldMockEvents: true });

// `?open=` brings the page to a state worth a picture: a menu open, or the new task page.
const openTargets: Record<string, string> = {
  newtask: '[data-testid="new-task-button"]',
  filter: '[data-testid="console-filter"]',
  headmenu: '[data-testid="console-more"]',
  plus: ".proj-head .plus-btn",
  recent: ".recent-row",
  transcript: '[data-testid="console-transcript-toggle"]',
  reveal: '[data-testid="new-task-reveal"]',
  awayscope: '[data-testid="cross-away-trigger"]',
};
const open = params.get("open");
const select = params.get("select");

/** Resolves with the element once the app has drawn it, so the steps below do not race the mount. */
function appears<T extends Element>(find: () => T | null | undefined, timeoutMs = 8000): Promise<T | null> {
  return new Promise((resolve) => {
    const started = performance.now();
    const look = () => {
      const found = find();
      if (found || performance.now() - started > timeoutMs) resolve(found ?? null);
      else setTimeout(look, 40);
    };
    look();
  });
}

if (open || select) {
  void (async () => {
    if (select) (await appears(() => document.querySelectorAll<HTMLElement>(".sess")[Number(select)]))?.click();
    // Several targets, separated by commas, are pressed one after the other.
    for (const name of open?.split(",") ?? []) {
      if (!openTargets[name]) continue;
      (await appears(() => document.querySelector<HTMLElement>(openTargets[name])))?.click();
      await new Promise((done) => setTimeout(done, 200));
    }
  })();
}

applyTheme(dark ? "dark" : "light");
void (async () => {
  await ensureLocaleReady("agents", lang);
  applyLanguage(lang);
  // `?view=` shows the two windows that carry the new task form on their own.
  const view = params.get("view");
  createApp(view === "newtask" ? NewTaskView : view === "fork" ? ForkTaskView : AgentsView).use(i18n).mount("#app");
})();
