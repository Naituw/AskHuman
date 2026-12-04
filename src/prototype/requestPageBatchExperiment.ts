import { emit } from "@tauri-apps/api/event";
import type { PopupInit, PopupSubmission } from "../lib/types";
import { installLiveMock, type LiveParams } from "./requestPageLiveMock";
import { experimentNote, experimentQuestion } from "./requestPageExperimentFixtures";

interface Terminal {
  requestId: string;
  winner: "popup" | "phone";
  completion?: "sent";
  keepDraft?: boolean;
}
type Command = "submit_popup" | "cancel_popup";
type Args = { requestId: string; submission?: PopupSubmission };
type Awaiting = { command: Command; args: Args; resolve: (result: null) => void; reject: (error: string) => void };

export function installBatchExperiment(params: LiveParams, query: URLSearchParams) {
  const createNote = (index: number) => experimentNote(index, params);
  const items = [createNote(1), createNote(2), experimentQuestion("q1", 3, params)];
  if (query.has("successor")) items.push(experimentQuestion("b", 10, params));
  const pending = new Set(items.map(item => item.requestId));
  const awaiting = new Map<string, Awaiting>();
  const processed = new Map<string, Terminal>();
  const delivered = new Set<string>();
  const keys = new WeakMap<Element, number>();
  let nextKey = 0;
  const trace: object[] = [];
  const motion: { phase: string | null; visit: string | null; pane: number | null }[] = [];
  const visual: { name: string; visit: string | null; pane: number | null; completion: string | null }[] = [];
  const active = () => document.querySelector<HTMLElement>(".inbox-request:not([inert])");
  const keyOf = (element: Element) => {
    if (!keys.has(element)) keys.set(element, ++nextKey);
    return keys.get(element)!;
  };
  const visit = (element: HTMLElement | null) => element
    ? { visit: element.dataset.inboxRequest!, pane: keyOf(element) }
    : { visit: null, pane: null };
  const shown = () => visit(active());
  const snapshot = () => {
    const root = document.querySelector<HTMLElement>(".inbox-root");
    const pane = active();
    return {
      ...shown(), view: root?.dataset.view, phase: root?.dataset.completionPhase ?? null,
      answerPhase: pane?.dataset.answerPhase ?? null,
      rows: Array.from(document.querySelectorAll<HTMLElement>("[data-inbox-row]"), row => row.dataset.inboxRow),
      selected: document.querySelector<HTMLElement>('[data-inbox-row][aria-current="true"]')?.dataset.inboxRow ?? null,
      scrollTop: pane?.querySelector<HTMLElement>(".content")?.scrollTop ?? null,
      visibleCards: Array.from(pane?.querySelectorAll<HTMLElement>(".ng-head") ?? [], card => card.dataset.noteMember),
      focused: document.activeElement instanceof HTMLTextAreaElement
        ? { value: document.activeElement.value, selection: [
          document.activeElement.selectionStart, document.activeElement.selectionEnd, document.activeElement.selectionDirection,
        ] } : null,
      fields: Array.from(document.querySelectorAll<HTMLTextAreaElement>(".inbox-request textarea"), field => ({
        card: field.closest<HTMLElement>("[data-note-reply]")?.dataset.noteReply
          ?? field.closest<HTMLElement>(".question-pane")?.dataset.noteMember
          ?? field.closest<HTMLElement>(".inbox-request")?.dataset.inboxRequest,
        value: field.value,
      })),
      errors: Array.from(document.querySelectorAll(".status-error, .page-cancel-failure-reason"), error => error.textContent),
      dialog: document.querySelector(".page-cancel-dialog")?.textContent?.replace(/\s+/g, " ").trim() ?? null,
      receipt: { completion: motion.slice(), animations: visual.slice() },
    };
  };
  function record(action: string, fields: object = {}) {
    trace.push({ seq: trace.length + 1, action, ...fields, pending: [...pending], awaiting: [...awaiting.keys()],
      source: visit(source), shown: shown(), phase: document.querySelector<HTMLElement>(".inbox-root")?.dataset.completionPhase ?? null });
  }
  let source: HTMLElement | null = null;
  function accept(terminal: Terminal) {
    if (!pending.delete(terminal.requestId)) throw new Error(`Request ${terminal.requestId} already processed`);
    processed.set(terminal.requestId, terminal);
    record("processed", terminal);
  }
  const expectedTerminal = (call: Awaiting): Terminal => ({
    requestId: call.args.requestId, winner: "popup", ...(call.command === "submit_popup" ? { completion: "sent" } : {}),
  });
  const invoke = (command: Command, args: Args) => {
    const id = args.requestId;
    // Tauri serializes the payload on the way to the native host.
    const wire: Args = JSON.parse(JSON.stringify(args));
    record("invoke", { requestId: id, command, args: wire });
    if (!pending.has(id) || awaiting.has(id)) throw new Error(`Duplicate or nonpending invoke for ${id}`);
    return new Promise<null>((resolve, reject) => {
      awaiting.set(id, { command, args: wire, resolve, reject });
    });
  };
  const commands = {
    submit_popup: (args: unknown) => invoke("submit_popup", args as Args),
    cancel_popup: (args: unknown) => invoke("cancel_popup", args as Args),
    popup_inbox_activate: () => null,
    popup_inbox_commit: () => null,
    popup_inbox_finish: () => null,
    popup_inbox_idle: () => null,
    popup_show_window: () => null,
    popup_set_session_title: () => null,
    popup_preview_cancel_read: () => null,
    popup_draft_claim: () => null,
    popup_inbox_draft: () => null,
    popup_update_state: () => ({ available: false, pending: false }),
    "plugin:window|set_focus": () => null,
  };
  installLiveMock(params, { items, createNote, commands });
  const { __TAURI_INTERNALS__: internals } = window as unknown as {
    __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
  };
  const original = internals.invoke;
  internals.invoke = async (cmd, args) => {
    const result = await original(cmd, args);
    return cmd === "popup_init" ? { ...(result as PopupInit), language: "en" } : result;
  };

  const api = {
    observe() {
      source = active();
      const root = document.querySelector<HTMLElement>(".inbox-root")!;
      const observer = new MutationObserver(records => {
        for (const change of records) {
          const phase = (change.target as HTMLElement).dataset.completionPhase ?? null;
          const entry = { phase, ...shown() };
          motion.push(entry);
          record("completion-phase", { ...entry, previous: change.oldValue });
        }
      });
      observer.observe(root, { attributes: true, attributeOldValue: true, attributeFilter: ["data-completion-phase"] });
      root.addEventListener("animationstart", event => {
        if (!(event instanceof AnimationEvent) || !event.animationName.startsWith("inbox-answer-")) return;
        const el = (event.target as HTMLElement).closest<HTMLElement>(".inbox-request");
        const entry = { name: event.animationName, ...visit(el), completion: root.dataset.completionPhase ?? null };
        visual.push(entry);
        record("animation", entry);
      });
    },
    snapshot,
    checkpoint(label: string) { record("observation", { label, state: snapshot() }); },
    get trace() { return trace; },
    get awaiting() { return [...awaiting.keys()]; },
    add(index: number, sequence: number) {
      pending.add(`n${index}`);
      record("arrival", { requestId: `n${index}` });
      window.__ng.add(index, sequence);
    },
    async focus(id: string) {
      record("external-focus", { requestId: id });
      await emit("popup-inbox-focus", id);
    },
    resolve(id: string, error?: string) {
      const call = awaiting.get(id);
      if (!call) throw new Error(`No invoke awaiting a reply for ${id}`);
      awaiting.delete(id);
      if (error !== undefined) {
        record("invoke-rejected", { requestId: id, command: call.command, args: call.args, error });
        call.reject(error);
      } else {
        if (pending.has(id)) accept(expectedTerminal(call));
        record("invoke-resolved", { requestId: id, command: call.command, args: call.args, result: null });
        call.resolve(null);
      }
    },
    async terminal(id: string, winner?: "phone") {
      const call = awaiting.get(id);
      if (winner) accept({ requestId: id, winner });
      else if (pending.has(id) && call) accept(expectedTerminal(call));
      const terminal = processed.get(id);
      if (!terminal || delivered.has(id)) throw new Error(`No undelivered terminal for ${id}`);
      delivered.add(id);
      items.splice(items.findIndex(item => item.requestId === id), 1);
      record("terminal", terminal);
      await emit("popup-inbox-terminal", terminal);
    },
  };
  Object.assign(window, { __e4: api });
}
