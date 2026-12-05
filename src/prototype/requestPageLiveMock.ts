// Mock-only backend for running the real inbox (`PopupInboxView`) with a session's notes as one group page in a plain
// browser (docs/plans/agent-note-groups.md P0). Nothing here ships. The page can be driven from the console or a browser
// tool through `window.__ng`: what was sent, what the debug stand-ins logged, and a few helpers to add and remove notes.
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import type { PopupInboxRequest, PopupInit, TodoEntry } from "../lib/types";

export interface LiveParams {
  /** How many notes of the one session. */
  n: number;
  theme: "light" | "dark";
  /** Long messages, so that the page scrolls. */
  long: boolean;
  /** Give the second note two attached files. */
  files: boolean;
  /** Notes of another session and a question, so that the Sidebar has company. */
  company: boolean;
  /** The notes (by number) whose session is idle: a reply to them has to wake the Agent. */
  wake: number[];
  /** The notes (by number) that are an Agent's away report; the page's own mocks leave it out. */
  away?: number[];
}

export function readLiveParams(search: string = location.search): LiveParams {
  const q = new URLSearchParams(search);
  const n = Number(q.get("n"));
  return {
    n: Number.isFinite(n) && n > 0 ? Math.min(n, 40) : 3,
    theme: q.get("theme") === "dark" ? "dark" : "light",
    long: q.get("long") === "1",
    files: q.get("files") === "1",
    company: q.get("company") === "1",
    wake: (q.get("wake") ?? "").split(",").map(Number).filter(Number.isFinite),
    away: (q.get("away") ?? "").split(",").map(Number).filter(Number.isFinite),
  };
}

export const PROJECT = "/Users/emily/Developer/AskHuman";
const SESSION = "019d3a52-7c1e-7e41-b9a8-3f6a0c2d9e10";

const PARAGRAPH = "Regression tests were added; staging looks 18% slower, and the cache layer now keeps the last three results around.";
const LINES = [
  "The migration drops three **indexes** and rewrites the cache layer.",
  "The rollback script is ready, and nothing else changed in `config/`.",
  "I checked the `PairingClient` timeout branch: it throws before the retry wrapper runs.",
  "Staging is 18% slower on cold start; the warm path is unchanged.",
  "The idempotency key needs three call sites changed, all in one module.",
];

export function noteText(index: number, long: boolean): string {
  const head = `Note ${index}: ${LINES[(index - 1) % LINES.length]}`;
  if (!long) return head;
  return [head, "", ...Array.from({ length: 6 }, (_, i) => `${PARAGRAPH} (${index}.${i + 1})`)].join("\n");
}

function files(id: string) {
  return ["report.md", "details.txt"].map(name => ({ name, path: `/tmp/${id}/${name}`, size: 2048, isImage: false }));
}

export function makeNote(index: number, params: Pick<LiveParams, "long" | "files"> & Partial<Pick<LiveParams, "wake" | "away">>, session: string | null = SESSION): PopupInboxRequest {
  const id = `n${index}`;
  return {
    requestId: id, sequence: index, project: PROJECT, source: "Codex", lang: "zh", createdAtMs: Date.now() - (60 - index) * 40_000,
    agentKind: "codex", agentSessionId: session, agentSessionTitle: "重构配对接口的超时处理",
    interaction: { type: "ask", request: {
      id, isMarkdown: true, async: true, replyMode: params.wake?.includes(index) ? "wake" : "interject", selectOnly: true, single: true, outputFormat: "json",
      annotatable: false, ...(params.away?.includes(index) ? { awayReport: true } : {}),
      message: { text: noteText(index, params.long), files: params.files && index === 2 ? files(id) : [] },
      questions: [{ message: "", predefinedOptions: [{ text: "已收到", recommended: false }] }],
    } },
  };
}

function question(index: number): PopupInboxRequest {
  const id = `q${index}`;
  return {
    requestId: id, sequence: 100 + index, project: PROJECT, source: "Claude", lang: "zh", createdAtMs: Date.now() - 30_000,
    agentKind: "claude", agentSessionId: "claude-session", agentSessionTitle: "修复登录页样式",
    interaction: { type: "ask", request: { id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: "", files: [] }, questions: [{ message: "要采用哪种修复方式？", predefinedOptions: [] }] } },
  };
}

interface Live {
  calls: { command: string; args: unknown }[];
  unmocked: string[];
  /** What the `[note-group]` debug stand-ins wrote. */
  log: string[];
  items: PopupInboxRequest[];
  params: LiveParams;
  add(index: number, sequence?: number): void;
  addQuestion(index: number): void;
  /** The request ended elsewhere: the popup is told as the daemon does (`keepDraft`: the caller went away). */
  end(id: string, keepDraft?: boolean): Promise<void>;
  /** A note whose send is turned away with this message (what a failed send is), until it is cleared. */
  failing: Map<string, string>;
  /** The notes whose session needs waking: a send of one without the user's go-ahead is turned away as the host does. */
  sleeping: Set<string>;
  /** What each send carried, in the order the host took them. */
  sent: { id: string; wake: boolean; text: string; answered: string[] }[];
  /** How long the host takes over a send, in milliseconds. */
  latency: number;
}

declare global {
  interface Window { __ng: Live }
}

function initPayload(request: PopupInboxRequest, theme: "light" | "dark", verticalQuestions = false): PopupInit {
  return {
    callerCwd: PROJECT, interaction: request.interaction, theme, alwaysOnTop: false, sourceName: "Codex",
    project: PROJECT, projectName: "AskHuman", agentKind: request.agentKind, agentPid: 4242,
    agentConsoleSessionId: "live-session", agentSessionId: request.agentSessionId, agentSessionTitle: request.agentSessionTitle,
    language: "zh", speechLanguage: "auto", speechShortcut: "", popupSubmitKey: "cmdEnter", verticalQuestions,
    perf: false, perfAutodismiss: false, warm: false, createdAtMs: request.createdAtMs,
  } as PopupInit;
}

let layoutRevision = 1;
interface LiveOverrides {
  items: PopupInboxRequest[];
  commands?: Record<string, (args: unknown) => unknown>;
  createNote?: (index: number) => PopupInboxRequest;
  createQuestion?: (index: number) => PopupInboxRequest;
  verticalQuestions?: boolean;
  waitForInit?: (id: string) => Promise<void> | undefined;
  waitForSubmit?: (id: string) => Promise<void> | undefined;
  todos?: TodoEntry[];
}

export function installLiveMock(params: LiveParams, overrides?: LiveOverrides): void {
  const items = overrides?.items ?? Array.from({ length: params.n }, (_, i) => makeNote(i + 1, params));
  if (!overrides && params.company) items.push(question(1), makeNote(90, params, "other-session"));
  function add(request: PopupInboxRequest) {
    items.push(request);
    void emit("popup-inbox-show", request);
  }
  const live: Live = {
    calls: [], unmocked: [], log: [], items, params, failing: new Map(), sleeping: new Set(), sent: [], latency: 0,
    add(index, sequence) {
      const note = overrides?.createNote?.(index) ?? makeNote(index, params);
      add({ ...note, sequence: sequence ?? note.sequence });
    },
    addQuestion: index => add(overrides?.createQuestion?.(index) ?? question(index)),
    async end(id, keepDraft = false) {
      const at = items.findIndex(item => item.requestId === id);
      if (at >= 0) items.splice(at, 1);
      await emit("popup-inbox-terminal", { requestId: id, winner: keepDraft ? "agent" : "popup", ...(keepDraft ? { keepDraft } : { completion: "sent" }) });
    },
  };
  window.__ng = live;
  const original = console.debug.bind(console);
  console.debug = (...args: unknown[]) => {
    if (typeof args[0] === "string" && args[0].startsWith("[note-group]")) live.log.push(args.map(String).join(" "));
    original(...args);
  };
  mockWindows("main");
  mockIPC((cmd, args) => {
    live.calls.push({ command: cmd, args });
    if (overrides?.commands && Object.prototype.hasOwnProperty.call(overrides.commands, cmd)) return overrides.commands[cmd](args);
    const requestId = (args as { requestId?: string } | undefined)?.requestId;
    switch (cmd) {
      case "popup_inbox_init":
        return { recovered: false, presented: true, requests: items, focusedRequestId: items[0].requestId };
      case "popup_inbox_layout":
      case "popup_inbox_resize_preview": {
        // The window holds a panel column when one is asked for; a divider drag asks for another split.
        const wanted = cmd === "popup_inbox_resize_preview" || (args as { preview?: boolean } | undefined)?.preview === true;
        const body = window.innerWidth - 246;
        const mainExtent = (args as { mainExtent?: number } | undefined)?.mainExtent;
        const mainWidth = wanted ? Math.min(Math.max(mainExtent ?? Math.round(body * 0.55), 360), body - 6 - 240) : Math.max(520, body);
        return { revision: ++layoutRevision, sidebarWidth: 240, mainWidth, mainHeight: window.innerHeight, previewWidth: wanted ? body - mainWidth - 6 : 0 };
      }
      case "popup_preview_read": {
        const read = args as { requestId: string; index: number; generation: number };
        const file = items.find(item => item.requestId === read.requestId)?.interaction;
        const name = file?.type === "ask" ? file.request.message.files[read.index]?.name ?? "file" : "file";
        const text = `# ${name}\n\nThis is the content of ${name} of note ${read.requestId}.\n\n` + "A line of the file that makes it long.\n".repeat(60);
        return { requestId: read.requestId, index: read.index, generation: read.generation,
          content: name.endsWith(".md")
            ? { kind: "markdown", text, html: `<h1>${name}</h1><p>This is the content of ${name} of note ${read.requestId}.</p>${"<p>A line of the file that makes it long.</p>".repeat(60)}` }
            : { kind: "text", text } };
      }
      case "popup_init": {
        const request = items.find(item => item.requestId === requestId) ?? items[0];
        const ready = overrides?.waitForInit?.(request.requestId);
        const payload = () => initPayload(request, params.theme, overrides?.verticalQuestions);
        return ready ? ready.then(payload) : payload();
      }
      case "submit_popup": return (async () => {
        // As the host does: the answer is taken, and the request ends a moment later.
        const { submission, wake } = args as { submission: { answers: { userInput: string; selectedOptions: string[] }[] }; wake?: boolean };
        const id = requestId ?? "";
        await (overrides?.waitForSubmit?.(id) ?? new Promise(resolve => setTimeout(resolve, live.latency)));
        const failure = live.failing.get(id);
        if (failure) throw failure;
        if (!items.some(item => item.requestId === id)) throw "popup request is no longer pending";
        const answer = submission.answers[0];
        if (live.sleeping.has(id) && answer && (answer.userInput || !answer.selectedOptions.length) && !wake) throw "needsWake";
        live.sent.push({ id, wake: wake === true, text: answer?.userInput ?? "", answered: answer?.selectedOptions ?? [] });
        setTimeout(() => {
          const at = items.findIndex(item => item.requestId === id);
          if (at >= 0) items.splice(at, 1);
          void emit("popup-inbox-terminal", { requestId: id, winner: "popup", completion: "sent" });
        }, 40);
        return null;
      })();
      case "popup_agent_terminal":
        return "apple-terminal";
      case "popup_agent_resolved": {
        const interaction = items.find(item => item.requestId === requestId)?.interaction;
        return { kind: "codex", pid: 4242, launchId: null, replyMode: interaction?.type === "ask" ? interaction.request.replyMode ?? "interject" : "interject" };
      }
      case "popup_agent_info":
        return null;
      case "popup_project_info":
        return { branch: "main", detached: false, worktree: null, changes: { total: 3, staged: 1, unstaged: 2, untracked: 0 } };
      case "todos_list":
        return overrides?.todos ?? [];
      case "popup_setup_hint":
        return null;
      case "popup_app_active":
        return true;
      case "speech_available":
        return false;
      default:
        if (overrides?.commands) {
          live.unmocked.push(cmd);
          throw new Error(`Unmocked popup IPC command: ${cmd}`);
        }
        return null;
    }
  }, { shouldMockEvents: true });
  if (overrides?.commands) {
    // mockIPC handles event commands before calling the mock handler.
    const { __TAURI_INTERNALS__: internals } = window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
    };
    const invoke = internals.invoke;
    internals.invoke = (command, args) => {
      if (command.startsWith("plugin:event|")) live.calls.push({ command, args });
      return invoke(command, args);
    };
  }
}
