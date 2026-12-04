import type { PopupInit } from "../lib/types";
import { installLiveMock, type LiveParams } from "./requestPageLiveMock";
import { experimentNote, experimentQuestion } from "./requestPageExperimentFixtures";

function observeHandlers() {
  const add = EventTarget.prototype.addEventListener;
  const remove = EventTarget.prototype.removeEventListener;
  const events = new Set(["keydown", "keyup", "input", "selectionchange", "pointerdown", "pointerup", "pointercancel", "click"]);
  const targets = new Map<EventTarget, string>([[window, "window"], [document, "document"]]);
  const registrations: { target: string; type: string; source: string }[] = [];
  const wrappers = new Map<string, Map<EventListenerOrEventListenerObject, EventListener>>();
  const dispatches: { target: string; type: string; timestamp: number; source: string; prevented: boolean }[] = [];
  const geometry = new Map<string, number>();
  const marks: { at: number; added: number; removed: number }[] = [];
  let tracking = false;
  const eventKey = (target: EventTarget, type: string, options?: boolean | EventListenerOptions) =>
    `${targets.get(target)}:${type}:${typeof options === "boolean" ? options : options?.capture === true}`;

  EventTarget.prototype.addEventListener = function (type, listener, options) {
    if (!listener || !targets.has(this) || !events.has(type)) return add.call(this, type, listener, options);
    const key = eventKey(this, type, options);
    const registered = wrappers.get(key) ?? new Map();
    wrappers.set(key, registered);
    let wrapped = registered.get(listener);
    if (!wrapped) {
      const stack = new Error().stack!.split("\n");
      const source = stack[2].trim().replace(location.origin, "");
      const target = targets.get(this)!;
      registrations.push({ target, type, source });
      wrapped = function (this: EventTarget, event: Event) {
        const before = event.defaultPrevented;
        if (typeof listener === "function") listener.call(this, event);
        else listener.handleEvent(event);
        if (tracking) dispatches.push({ target, type, timestamp: event.timeStamp, source, prevented: !before && event.defaultPrevented });
      };
      registered.set(listener, wrapped);
    }
    return add.call(this, type, wrapped, options);
  };
  EventTarget.prototype.removeEventListener = function (type, listener, options) {
    const wrap = listener && wrappers.get(eventKey(this, type, options))?.get(listener);
    return remove.call(this, type, wrap ?? listener, options);
  };
  const rect = Element.prototype.getBoundingClientRect;
  Element.prototype.getBoundingClientRect = function () {
    if (tracking && this.matches(".content, .q-card, .question-pane, .composer-anchor, textarea, .inbox-row")) {
      const key = `${this.className || this.tagName} ${new Error().stack!.split("\n")[2].trim().replace(location.origin, "")}`;
      geometry.set(key, (geometry.get(key) ?? 0) + 1);
    }
    return rect.call(this);
  };
  const markCount = (nodes: NodeList) => Array.from(nodes).reduce((sum, node) =>
    sum + (node instanceof Element ? Number(node.matches("[data-popup-find]")) + node.querySelectorAll("[data-popup-find]").length : 0), 0);
  new MutationObserver(records => {
    if (!tracking) return;
    const added = records.reduce((sum, record) => sum + markCount(record.addedNodes), 0);
    const removed = records.reduce((sum, record) => sum + markCount(record.removedNodes), 0);
    if (added || removed) marks.push({ at: performance.now(), added, removed });
  }).observe(document.getElementById("app")!, { childList: true, subtree: true });
  return {
    start() { tracking = true; },
    stop() { tracking = false; },
    report: () => ({ registrations, dispatches, geometry: Object.fromEntries(geometry), marks }),
  };
}

export function installInputExperiment(params: LiveParams, query: URLSearchParams) {
  const group = query.get("inputExperiment");
  const notes = Array.from({ length: 10 }, (_, index) => experimentNote(index + 1, params));
  const question = experimentQuestion("q1", 11, params);
  const items = group === "A" ? [question] : group === "B" ? notes : [...notes, question];
  const expected = new Set(items.map(item => item.requestId));
  const initialized = new Set<string>();
  const started = new Set<string>();
  const initTiming: { requestId: string; call?: number; resolved?: number }[] = [];
  for (const [item, word] of [[notes[9], "Noteorbitsentinel"], [question, "Questionorbitsentinel"]] as const) {
    if (item.interaction.type !== "ask") throw new Error("Expected a typing fixture");
    item.interaction.request.message.text += `\n\n${word} is the only find hit for this editor.`;
  }
  items.push(experimentQuestion("b", 100, params));

  let releaseInit!: () => void;
  const initGate = new Promise<void>(resolve => { releaseInit = resolve; });
  installLiveMock(params, {
    items,
    waitForInit(id) {
      initTiming.push({ requestId: id, call: performance.now() });
      if (!started.size) performance.mark("e5:init-first");
      started.add(id);
      return initGate;
    },
  });
  const diagnostics = query.has("diagnostic") ? observeHandlers() : null;
  const { __TAURI_INTERNALS__: internals } = window as unknown as {
    __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
  };
  const original = internals.invoke;
  internals.invoke = async (cmd, args) => {
    const result = await original(cmd, args);
    if (cmd !== "popup_init") return result;
    const init = result as PopupInit;
    const id = (args as { requestId: string }).requestId;
    initTiming.push({ requestId: id, resolved: performance.now() });
    if (expected.has(id)) initialized.add(id);
    if (initialized.size === expected.size && !performance.getEntriesByName("e5:ready").length) performance.mark("e5:ready");
    return { ...init, language: "en" };
  };

  const app = document.getElementById("app")!;
  const pane = () => app.querySelector<HTMLElement>(".inbox-request:not([inert])");
  let partial = false;
  let complete = false;
  let completedFrame = false;
  const frameMark = (name: string, callback?: () => void) => requestAnimationFrame(() => {
    performance.mark(name);
    if (callback) callback();
  });
  const observer = new MutationObserver(() => {
    const surface = pane();
    if (!surface?.querySelector(".popup-shell")) return;
    if (!partial) {
      partial = true;
      frameMark("e5:partial-eligible");
    }
    const cards = surface.querySelectorAll(".ng-head[data-note-member]");
    if (initialized.size !== expected.size || (group === "A" ? !surface.querySelector(".question-pane textarea") : cards.length !== expected.size)) return;
    complete = true;
    observer.disconnect();
    frameMark("e5:complete-eligible", () => frameMark("e5:complete-after", () => { completedFrame = true; }));
  });
  observer.observe(app, { childList: true, subtree: true, attributes: true, attributeFilter: ["inert"] });

  const frames: number[] = [];
  const keys: Event[] = [];
  const inputs: { at: number; value: string; frame?: number }[] = [];
  const tasks: { at: number; duration: number }[] = [];
  new PerformanceObserver(list => {
    tasks.push(...list.getEntries().map(entry => ({ at: entry.startTime, duration: entry.duration })));
  }).observe({ type: "longtask", buffered: true });
  let editor: HTMLTextAreaElement | null = null;
  let typingStart = 0;
  let typingEnd = 0;
  let nextFrame = 0;
  let keyNumber = 0;
  function recordFrame(time: number) {
    frames.push(time);
    nextFrame = requestAnimationFrame(recordFrame);
  }
  for (const type of ["keydown", "keyup", "input"]) window.addEventListener(type, event => {
    if (event.target !== editor) return;
    keys.push(event);
    if (type === "keydown") performance.mark(`e5:key-${keyNumber++}`);
    if (type !== "input") return;
    const input = { at: performance.now(), value: editor!.value, frame: undefined as number | undefined };
    const index = inputs.push(input) - 1;
    performance.mark(`e5:input-${index}`);
    requestAnimationFrame(() => {
      input.frame = performance.now();
      performance.mark(`e5:input-frame-${index}`);
    });
  }, true);

  Object.assign(window, { __e5: {
    get started() { return started.size > 0; },
    get complete() { return complete && completedFrame; },
    releaseInit,
    startTyping(selector: string) {
      editor = document.querySelector<HTMLTextAreaElement>(selector)!;
      if (document.activeElement !== editor) throw new Error("The typing target does not have focus");
      typingStart = performance.now();
      frames.push(typingStart);
      nextFrame = requestAnimationFrame(recordFrame);
      diagnostics?.start();
    },
    stopTyping() {
      typingEnd = performance.now();
      cancelAnimationFrame(nextFrame);
      diagnostics?.stop();
    },
    startDiagnostic() { diagnostics!.start(); },
    stopDiagnostic() { diagnostics!.stop(); },
    report() {
      return { initTiming, timing: performance.getEntriesByType("mark").filter(mark => mark.name.startsWith("e5:"))
        .map(mark => ({ name: mark.name, at: mark.startTime })),
      timeOrigin: performance.timeOrigin, typingStart, typingEnd, frames, inputs, tasks,
      keys: keys.map(event => ({ type: event.type, timestamp: event.timeStamp, prevented: event.defaultPrevented })),
      typed: editor?.value ?? null, hits: document.querySelectorAll("[data-popup-find]").length,
      diagnostic: diagnostics?.report() ?? null };
    },
  } });
}
