// Mock-only backend for the todos-window preview (src/prototype/todos-window.html). The real
// `TodosView` runs unchanged in a plain browser: Tauri's IPC and event bus are replaced by
// `mockIPC`, so the sidebar, header, lists and dialogs are the product components. Used to look at
// layouts the unit tests cannot judge (spacing, narrow drawer, dark mode, large data sets).
//
//   ?data=real|stress|empty|dups|icloud
//                                  data set (default real); icloud = iCloud mode: merged
//                                  directories, a project without a directory here, origins
//   ?theme=light|dark              (default light)
//   ?platform=mac|win              title-bar spacing (default mac)
//   ?project=<key>                 preselect, like the tray / agent-card entries
//   ?sync=none|off|ok|first|syncing|offline|account|zone|quota|helper|problem|error
//                                  the sidebar's sync line (default: off on mac, none on win)
import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type {
  TodoActor,
  TodoDoneEntry,
  TodoEntry,
  TodoGroup,
  TodoProjectInfo,
  TodoSyncProject,
  TodoSyncProjectDetails,
  TodoSyncStatus,
  TodoThreadItem,
  TodosInit,
} from "../lib/types";

export type DataSet = "real" | "stress" | "empty" | "dups" | "icloud";
export type SyncMock =
  | "none"
  | "off"
  | "ok"
  | "first"
  | "syncing"
  | "offline"
  | "account"
  | "zone"
  | "quota"
  | "helper"
  | "problem"
  | "error";
const SYNC_MOCKS: SyncMock[] = [
  "none", "off", "ok", "first", "syncing", "offline", "account", "zone", "quota", "helper", "problem", "error",
];

export interface PreviewParams {
  data: DataSet;
  theme: "light" | "dark";
  platform: "mac" | "win";
  sync: SyncMock;
}

export function readParams(search: string = location.search): PreviewParams {
  const q = new URLSearchParams(search);
  const data = q.get("data");
  const platform = q.get("platform") === "win" ? "win" : "mac";
  const sync = q.get("sync") as SyncMock | null;
  return {
    data: data === "stress" || data === "empty" || data === "dups" || data === "icloud" ? data : "real",
    theme: q.get("theme") === "dark" ? "dark" : "light",
    platform,
    // The iCloud data set is about iCloud mode: sync is on unless the URL says otherwise.
    sync:
      sync && SYNC_MOCKS.includes(sync)
        ? sync
        : data === "icloud"
          ? "ok"
          : platform === "mac"
            ? "off"
            : "none",
  };
}

/** The backend's `todo_sync_status` for the chosen scenario. */
export function syncStatus(kind: SyncMock): TodoSyncStatus {
  const now = Date.now();
  const running = { state: "running", version: "1", environment: "production", problem: null, installed: true } as const;
  const base: TodoSyncStatus = {
    supported: kind !== "none",
    enabled: kind !== "none" && kind !== "off",
    syncing: false,
    deviceName: "Mac Studio",
    paused: null,
    lastPullOkMs: now - 40_000,
    lastPushOkMs: now - 100_000,
    unsynced: 0,
    todos: 12,
    history: 14,
    devices: [
      { name: "Mac Studio", lastSyncMs: now - 40_000, thisMac: true },
      { name: "MacBook Pro", lastSyncMs: now - 6 * MINUTE, thisMac: false },
    ],
    helper: { ...running },
    lastTick: null,
    newerState: false,
  };
  switch (kind) {
    case "first":
      return { ...base, lastPullOkMs: 0, lastPushOkMs: 0 };
    case "syncing":
      return { ...base, syncing: true };
    case "offline":
      return {
        ...base,
        unsynced: 3,
        lastTick: { atMs: now, reason: "poll", outcome: "offline", fetched: 0, merged: 0, pushed: 0 },
      };
    case "account":
      return { ...base, paused: "accountChanged" };
    case "zone":
      return { ...base, paused: "zoneMissing" };
    case "quota":
      return { ...base, paused: "quota" };
    case "helper":
      return { ...base, helper: { state: "notRunning", version: null, environment: null, problem: null, installed: true } };
    case "problem":
      return { ...base, helper: { ...running, problem: "missingEntitlement" } };
    case "error":
      return {
        ...base,
        lastTick: { atMs: now, reason: "poll", outcome: "error", message: "unexpected reply", fetched: 0, merged: 0, pushed: 0 },
      };
    default:
      return base;
  }
}

const HOME = "/Users/emily";
const MINUTE = 60_000;

interface Store {
  /** Pending todos per project key, in queue order. */
  todos: Map<string, TodoEntry[]>;
  history: Map<string, TodoDoneEntry[]>;
  /** Projects that show up without todos (recent workspaces). */
  recent: string[];
}

function todo(id: string, text: string, minutesAgo: number, agent?: string): TodoEntry {
  return {
    id,
    text,
    createdAtMs: Date.now() - minutesAgo * MINUTE,
    agentKind: agent ?? null,
  };
}

/** An Agent holds the todo; the lease runs `leaseMinutes` more from now. */
function claimed(entry: TodoEntry, agent: string, leaseMinutes: number): TodoEntry {
  return { ...entry, claim: { agentKind: agent, leaseUntilMs: Date.now() + leaseMinutes * MINUTE } };
}

const HUMAN: TodoActor = { kind: "human" };
const agentActor = (agentKind: string): TodoActor => ({ kind: "agent", agentKind });

/** Puts a thread on the todo and derives `waiting` like the backend: the oldest question without an answer. */
function withThread(entry: TodoEntry, thread: TodoThreadItem[]): TodoEntry {
  const open = thread.filter((item) => item.kind === "question" && !item.answer);
  const first = open[0];
  return {
    ...entry,
    thread,
    waiting:
      first && first.kind === "question"
        ? { itemId: first.id, askedAtMs: first.atMs, question: first.question, open: open.length }
        : null,
  };
}

function done(id: string, text: string, minutesAgo: number): TodoDoneEntry {
  return {
    id,
    text,
    createdAtMs: Date.now() - (minutesAgo + 30) * MINUTE,
    agentKind: null,
    doneAtMs: Date.now() - minutesAgo * MINUTE,
  };
}

function realStore(): Store {
  const hil = `${HOME}/Developer/HumanInLoop`;
  const todos = new Map<string, TodoEntry[]>([
    [
      hil,
      [
        withThread(claimed(todo("h1", "待办窗口：侧栏显示每个项目在本机的目录数", 12, "cursor"), "cursor", 90), [
          {
            kind: "note",
            id: "h1-a",
            atMs: Date.now() - 25 * MINUTE,
            by: agentActor("cursor"),
            text: "目录数来自 todo_sync_projects 的 keys，侧栏直接用 keys.length 就行，不用另开命令。",
            files: [],
          },
          {
            kind: "note",
            id: "h1-b",
            atMs: Date.now() - 20 * MINUTE,
            by: HUMAN,
            text: "好。顺便把 tooltip 里列出所有目录，我想一眼看到每台 Mac 上是哪几个。",
            files: [{ id: "h1-f", name: "sidebar-sketch.png", size: 48213 }],
          },
          {
            kind: "question",
            id: "h1-c",
            atMs: Date.now() - 5 * MINUTE,
            by: agentActor("cursor"),
            question: "tooltip 里目录太长时怎么处理？",
            options: [
              { text: "中间省略（~/…/HumanInLoop）", recommended: true },
              { text: "不截断，自动换行", recommended: false },
            ],
            answer: null,
          },
        ]),
        withThread(todo("h2", "排查 Dev Instance purge 之后残留的 launchd 条目", 70, "claude"), [
          {
            kind: "question",
            id: "h2-a",
            atMs: Date.now() - 180 * MINUTE,
            by: agentActor("claude"),
            question: "purge 之后 launchd 条目是保留还是全部清理？",
            options: [{ text: "保留", recommended: false }, { text: "全部清理", recommended: true }],
            answer: {
              atMs: Date.now() - 120 * MINUTE,
              by: HUMAN,
              selected: ["全部清理"],
              text: "连带 plist 一起删。",
            },
          },
          {
            kind: "note",
            id: "h2-b",
            atMs: Date.now() - 60 * MINUTE,
            by: agentActor("claude"),
            text: "已按「全部清理」处理；还剩 2 个条目需要 sudo，等你确认后再动。",
            files: [],
          },
        ]),
        todo("h3", "给 iOS 端加「查看待办」只读页", 60 * 26, "codex"),
        { ...todo("h4", "给小王回电话确认周五的评审时间", 60 * 24 * 3), reminderOnly: true },
      ],
    ],
    [
      `${HOME}/Developer/AskHuman-iOS`,
      [
        withThread(todo("i1", "适配 iOS 27 的 Live Activity 新接口", 120), [
          {
            kind: "question",
            id: "i1-a",
            atMs: Date.now() - 30 * MINUTE,
            by: agentActor("claude"),
            question: "Live Activity 要不要同时支持灵动岛的紧凑布局？先说说你的偏好。",
            options: [],
            answer: null,
          },
        ]),
        todo("i2", "推送时机设置页加上「Mac 已空闲 N 分钟」", 200, "claude"),
        todo("i3", "修复通知扩展解密失败时的兜底文案", 60 * 30),
      ],
    ],
    [`${HOME}/dotfiles`, [todo("d1", "zsh 启动时间优化", 60 * 25)]],
    [`${HOME}/Scratch/notes`, [todo("n1", "整理本周读书笔记", 60 * 24 * 3)]],
  ]);
  const history = new Map<string, TodoDoneEntry[]>([
    [
      hil,
      [
        { ...done("x1", "为 todos.json 增加同步元数据（sidecar）", 60 * 24), doneBy: "claude", doneHow: "agent" },
        done("x2", "重构设置页的 iOS 通道卡片", 60 * 24 * 3),
      ],
    ],
  ]);
  return {
    todos,
    history,
    recent: [`${HOME}/Developer/blog`, `${HOME}/Developer/side-project-x`, `${HOME}/Developer/tauri-playground`],
  };
}

function dupsStore(): Store {
  const store = realStore();
  store.todos.set(`${HOME}/Work/AskHuman`, [todo("w1", "Work 目录里的同名项目", 15)]);
  store.todos.set(`${HOME}/Developer/AskHuman`, [todo("w2", "Developer 目录里的同名项目", 30), todo("w3", "第二条", 45)]);
  store.todos.set(`${HOME}/Archive/2024/app`, [todo("w4", "更深一层才能区分", 5)]);
  store.todos.set(`${HOME}/Developer/2025/app`, [todo("w5", "另一个 app", 6)]);
  return store;
}

function stressStore(): Store {
  const todos = new Map<string, TodoEntry[]>();
  const history = new Map<string, TodoDoneEntry[]>();
  let n = 0;
  for (let p = 0; p < 200; p += 1) {
    const key = `${HOME}/Developer/project-${String(p).padStart(3, "0")}`;
    const count = p < 20 ? 50 : p < 60 ? 10 : 0;
    const list: TodoEntry[] = [];
    for (let i = 0; i < count; i += 1) {
      n += 1;
      list.push(todo(`s${n}`, `压力数据 ${p}-${i}：一条比较长的待办，用来观察换行与两行截断的效果`, n % 5000));
    }
    if (list.length) todos.set(key, list);
    if (p < 40) {
      history.set(
        key,
        Array.from({ length: 50 }, (_, i) => done(`sh${p}-${i}`, `已执行 ${p}-${i}`, i * 7 + 1))
      );
    }
  }
  return { todos, history, recent: Array.from({ length: 50 }, (_, i) => `${HOME}/Recent/recent-${i}`) };
}

const HIL_IDENTITY = "github.com/naituw/HumanInLoop";
const DOTS_IDENTITY = "github.com/naituw/dotfiles";
const DOTS_KEY = `icloud:${DOTS_IDENTITY}`;

/** The mock-up scenario of the design: three directories of one repository, a cloud-only project. */
function icloudStore(): Store {
  const store = realStore();
  const dots = store.todos.get(`${HOME}/dotfiles`) ?? [];
  store.todos.delete(`${HOME}/dotfiles`);
  store.todos.set(DOTS_KEY, [
    ...dots,
    todo("d2", "把 Brewfile 拆成 base / work 两份", 60 * 24 * 3, "claude"),
  ]);
  store.history.set(`${HOME}/Developer/HumanInLoop`, [
    done("x1", "为 todos.json 增加同步元数据（sidecar）", 60 * 24),
    done("x2", "重构设置页的 iOS 通道卡片", 60 * 24 * 3),
    done("x3", "给设置页加上 iCloud 卡片", 60 * 24 * 5),
  ]);
  store.recent = [
    `${HOME}/Developer/HumanInLoop-feature-a`,
    `${HOME}/Developer/HumanInLoop-wt`,
    `${HOME}/Developer/blog`,
    `${HOME}/Developer/side-project-x`,
    `${HOME}/Developer/tauri-playground`,
    `${HOME}/Developer/swift-lab`,
    `${HOME}/Developer/zine`,
  ];
  return store;
}

/** `todo_sync_projects` for the icloud data set; the other data sets are not synced. */
function syncProjectsOf(store: Store): TodoSyncProject[] {
  const now = Date.now();
  const dir = (name: string) => `${HOME}/Developer/${name}`;
  const projects: TodoSyncProject[] = [
    {
      identity: HIL_IDENTITY,
      keys: [dir("HumanInLoop"), dir("HumanInLoop-feature-a"), dir("HumanInLoop-wt")],
      cloudKey: null,
      macs: [
        { name: "Mac Studio", lastSyncMs: now - 40_000, thisMac: true },
        { name: "MacBook Pro", lastSyncMs: now - 6 * MINUTE, thisMac: false },
      ],
    },
    {
      identity: "github.com/naituw/AskHuman-iOS",
      keys: [dir("AskHuman-iOS")],
      cloudKey: null,
      macs: [{ name: "Mac Studio", lastSyncMs: now - 40_000, thisMac: true }],
    },
    {
      identity: DOTS_IDENTITY,
      keys: [],
      cloudKey: DOTS_KEY,
      macs: [{ name: "MacBook Pro", lastSyncMs: now - 6 * MINUTE, thisMac: false }],
    },
  ];
  for (const name of ["blog", "side-project-x", "tauri-playground", "swift-lab", "zine"]) {
    projects.push({
      identity: `github.com/naituw/${name}`,
      keys: [dir(name)],
      cloudKey: null,
      macs: [{ name: "Mac Studio", lastSyncMs: now - 40_000, thisMac: true }],
    });
  }
  const gone = (p: TodoSyncProject) =>
    !p.keys.concat(p.cloudKey ? [p.cloudKey] : []).some((k) => store.todos.has(k) || store.history.has(k)) &&
    p.keys.length === 0;
  return projects.filter((p) => !gone(p));
}

/** Origins for the icloud data set: a few todos come from the other Mac. */
function detailsOf(project: string): TodoSyncProjectDetails {
  if (project === DOTS_KEY) {
    return { createdOn: { d1: "MacBook Pro", d2: "MacBook Pro" }, doneOn: {}, attachments: {} };
  }
  return {
    createdOn: { h2: "MacBook Pro", h3: "MacBook Pro" },
    doneOn: { x1: { device: "MacBook Pro", thisMac: false }, x2: { device: "", thisMac: true }, x3: { device: "MacBook Pro", thisMac: false } },
    attachments: { h3: { count: 2, device: "MacBook Pro" } },
  };
}

function makeStore(data: DataSet): Store {
  if (data === "icloud") return icloudStore();
  if (data === "stress") return stressStore();
  if (data === "dups") return dupsStore();
  if (data === "empty") return { todos: new Map(), history: new Map(), recent: [] };
  return realStore();
}

function projectsOf(store: Store): TodoProjectInfo[] {
  const base = (key: string) => key.split("/").filter(Boolean).pop() ?? key;
  const workspaces = new Set(store.recent);
  const withTodos: TodoProjectInfo[] = [];
  const recent: TodoProjectInfo[] = [];
  for (const key of new Set([...store.todos.keys(), ...workspaces])) {
    const count = store.todos.get(key)?.length ?? 0;
    const history = store.history.get(key)?.length ?? 0;
    const name = base(key);
    if (count || history) {
      withTodos.push({ key, name, count, history, section: "withTodos" });
    } else if (workspaces.has(key)) {
      recent.push({ key, name, count, history, section: "recent" });
    }
  }
  return [...withTodos, ...recent];
}

export function installMock(params: PreviewParams): void {
  const store = makeStore(params.data);
  let seq = 1000;
  const list = (project: string) => store.todos.get(project) ?? [];
  const changed = () => void emit("todos-updated");
  const editThread = (project: string, id: string, edit: (thread: TodoThreadItem[]) => TodoThreadItem[]) =>
    store.todos.set(
      project,
      list(project).map((e) => (e.id === id ? withThread(e, edit(e.thread ?? [])) : e)),
    );

  void mockWindows("todos");
  mockIPC(
    (cmd, payload) => {
      const args = (payload ?? {}) as Record<string, unknown>;
      const project = typeof args.project === "string" ? args.project : "";
      switch (cmd) {
        case "todos_init":
          return {
            theme: params.theme,
            lang: "zh",
            popupSubmitKey: "cmdEnter",
            newTaskSupported: true,
            perf: false,
            home: HOME,
            threadTextMax: 4000,
          } satisfies TodosInit;
        case "todo_sync_status":
        case "todo_sync_resume":
        case "todo_sync_now":
          return syncStatus(params.sync);
        case "todo_sync_history_count":
          // Synced projects keep more history in the cloud than this Mac shows.
          return params.sync === "none" || params.sync === "off"
            ? null
            : (store.history.get(project)?.length ?? 0) + 12;
        case "todo_sync_projects":
          return params.data === "icloud" ? syncProjectsOf(store) : [];
        case "todo_sync_project_details":
          return params.data === "icloud" ? detailsOf(project) : { createdOn: {}, doneOn: {}, attachments: {} };
        case "todo_sync_remove_project": {
          const removed = list(project).length + (store.history.get(project)?.length ?? 0);
          store.todos.delete(project);
          store.history.delete(project);
          changed();
          return removed;
        }
        case "todos_projects":
        case "todos_projects_enriched":
          return projectsOf(store);
        case "todos_list":
          return list(project);
        case "todos_history":
          return [...(store.history.get(project) ?? [])].reverse();
        case "todos_all_pending":
          return [...store.todos.entries()]
            .filter(([, entries]) => entries.length > 0)
            .map(([key, entries]): TodoGroup => ({ key, entries }));
        case "todos_add": {
          seq += 1;
          const entry = todo(`new${seq}`, String(args.text ?? ""), 0);
          store.todos.set(project, [...list(project), entry]);
          changed();
          return entry;
        }
        case "todos_complete": {
          const id = String(args.id ?? "");
          const hit = list(project).find((e) => e.id === id);
          store.todos.set(project, list(project).filter((e) => e.id !== id));
          if (hit) {
            store.history.set(project, [...(store.history.get(project) ?? []), done(id, hit.text, 0)]);
          }
          changed();
          return true;
        }
        case "todos_remove": {
          const id = String(args.id ?? "");
          store.todos.set(project, list(project).filter((e) => e.id !== id));
          changed();
          return true;
        }
        case "todos_release_claim": {
          const id = String(args.id ?? "");
          store.todos.set(project, list(project).map((e) => (e.id === id ? { ...e, claim: null } : e)));
          changed();
          return true;
        }
        case "todos_set_reminder_only": {
          const id = String(args.id ?? "");
          const on = args.reminderOnly === true;
          store.todos.set(
            project,
            list(project).map((e) => (e.id === id ? { ...e, reminderOnly: on, claim: on ? null : e.claim } : e)),
          );
          changed();
          return true;
        }
        case "todos_note": {
          seq += 1;
          const id = String(args.id ?? "");
          const paths = (args.addPaths as string[] | undefined) ?? [];
          const note: TodoThreadItem = {
            kind: "note",
            id: `note${seq}`,
            atMs: Date.now(),
            by: HUMAN,
            text: String(args.text ?? "").trim(),
            files: paths.map((path, i) => ({ id: `file${seq}-${i}`, name: path.split("/").pop() ?? path, size: 2048 })),
          };
          editThread(project, id, (thread) => [...thread, note]);
          changed();
          return list(project).find((e) => e.id === id) ?? null;
        }
        case "todos_answer": {
          const itemId = String(args.itemId ?? "");
          const text = typeof args.text === "string" && args.text.trim() ? args.text.trim() : null;
          editThread(project, String(args.id ?? ""), (thread) =>
            thread.map((item) =>
              item.kind === "question" && item.id === itemId && !item.answer
                ? { ...item, answer: { atMs: Date.now(), by: HUMAN, selected: (args.selected as string[]) ?? [], text } }
                : item,
            ),
          );
          changed();
          return null;
        }
        case "todos_thread_remove": {
          const itemId = String(args.itemId ?? "");
          editThread(project, String(args.id ?? ""), (thread) => thread.filter((item) => item.id !== itemId));
          changed();
          return true;
        }
        case "todos_clear":
          store.todos.set(project, []);
          changed();
          return 0;
        case "todos_history_clear":
          store.history.set(project, []);
          changed();
          return 0;
        case "todos_restore": {
          const id = String(args.id ?? "");
          const hit = (store.history.get(project) ?? []).find((e) => e.id === id);
          if (hit) {
            store.history.set(project, (store.history.get(project) ?? []).filter((e) => e.id !== id));
            store.todos.set(project, [...list(project), todo(id, hit.text, 0)]);
          }
          changed();
          return true;
        }
        case "todos_reorder": {
          const ids = (args.ids as string[] | undefined) ?? [];
          const byId = new Map(list(project).map((e) => [e.id, e]));
          store.todos.set(project, ids.map((id) => byId.get(id)).filter((e): e is TodoEntry => !!e));
          return true;
        }
        default:
          // Everything else (window plumbing, attachment thumbnails, ...) is irrelevant here.
          return null;
      }
    },
    { shouldMockEvents: true }
  );
}
