import { parseFindSandboxMessage, type HtmlFindKey, type HtmlFindResult } from "./htmlFind";

/**
 * The host's end of the conversation with one sandboxed HTML document that searches itself (`htmlFindScript.js`).
 *
 * The document answers asynchronously, and only once its runtime is up, so a request waits for that, a newer
 * request supersedes the one before it (which then resolves null), and the last search is replayed quietly into a
 * reloaded document. Nothing here polls or retries: every step is triggered by a message or by the caller.
 */

interface FindRequest {
  seq: number;
  message: Record<string, unknown>;
  resolve: (result: HtmlFindResult | null) => void;
}

interface FindQuery {
  query: string;
  caseSensitive: boolean;
  current: number;
}

export interface HtmlFindClientOptions {
  /** The window of the document that searches itself; null while the frame has none. */
  target(): Window | null;
  /** The nonce the current document was built with; empty while there is none. */
  nonce(): string;
  /** Whether the current document carries the runtime at all. */
  enabled(): boolean;
  /** A find shortcut typed inside the document, where the host document cannot see it. */
  onKey?(key: HtmlFindKey): void;
  /** The runtime of a document that was not up before has announced itself. */
  onReady?(): void;
}

export interface HtmlFindClient {
  /** Resolves with the counts once the document answers, or null when something overtook the request. */
  find(query: string, caseSensitive: boolean, navigate: boolean, current: number): Promise<HtmlFindResult | null>;
  /** Steps relative to the current hit of the last search. */
  findGo(delta: number): Promise<HtmlFindResult | null>;
  /** Makes hit `index` of the last search the current one (negative: none), optionally bringing it into view. */
  select(index: number, navigate: boolean): Promise<HtmlFindResult | null>;
  findClear(): void;
  /** The text last selected inside the document (trimmed, one line). */
  findSelection(): string;
  /** Whether the current document announced its runtime. */
  ready(): boolean;
  /** Offers a message that arrived from the document's window; true when it belonged to the find runtime. */
  receive(data: unknown): boolean;
  /** The document is being replaced: what it announced about itself no longer holds, but the search is kept for it. */
  reset(): void;
  /** The frame is going away: settle what waits and stop talking. */
  dispose(): void;
}

export function createHtmlFindClient(options: HtmlFindClientOptions): HtmlFindClient {
  let ready = false;
  let disposed = false;
  let seq = 0;
  // The one request awaiting an answer: a newer one supersedes it, and it is (re)sent once the document is ready.
  let request: FindRequest | null = null;
  // The search the document should show; replayed quietly after a reload so highlights survive a theme switch.
  let lastFind: FindQuery | null = null;
  let replaySeq = -1;
  let selectedText = "";

  const usable = () => !disposed && options.enabled();

  function post(message: Record<string, unknown>): void {
    const win = options.target();
    const nonce = options.nonce();
    if (!win || !nonce) return;
    win.postMessage({ ...message, nonce }, "*");
  }

  function settle(result: HtmlFindResult | null): void {
    const pending = request;
    request = null;
    pending?.resolve(result);
  }

  function ask(message: Record<string, unknown>): Promise<HtmlFindResult | null> {
    settle(null);
    const id = ++seq;
    return new Promise((resolve) => {
      request = { seq: id, message: { ...message, seq: id }, resolve };
      if (ready) post(request.message);
    });
  }

  function replay(query: FindQuery): void {
    replaySeq = ++seq;
    post({ type: "ah-html-find", seq: replaySeq, ...query, navigate: false });
  }

  function onReady(): void {
    const first = !ready;
    ready = true;
    const pending = request;
    // A reloaded document starts without matches: restore them before a step through them that was waiting.
    if (lastFind && pending?.message.type !== "ah-html-find") replay(lastFind);
    if (pending) post(pending.message);
    if (first) options.onReady?.();
  }

  function onResult(id: number, result: HtmlFindResult): void {
    if (request?.seq === id) {
      if (lastFind) lastFind.current = result.current;
      settle(result);
    } else if (id === replaySeq && lastFind) {
      lastFind.current = result.current;
    }
  }

  return {
    find(query, caseSensitive, navigate, current) {
      if (!usable()) return Promise.resolve(null);
      lastFind = { query, caseSensitive, current };
      return ask({ type: "ah-html-find", query, caseSensitive, navigate, current });
    },
    findGo(delta) {
      if (!usable() || !lastFind) return Promise.resolve(null);
      return ask({ type: "ah-html-find-go", delta });
    },
    select(index, navigate) {
      if (!usable() || !lastFind) return Promise.resolve(null);
      return ask({ type: "ah-html-find-select", index, navigate });
    },
    findClear() {
      lastFind = null;
      settle(null);
      if (ready) post({ type: "ah-html-find-clear" });
    },
    findSelection: () => selectedText,
    ready: () => ready,
    receive(data) {
      if (!usable()) return false;
      const found = parseFindSandboxMessage(data, options.nonce());
      if (!found) return false;
      if (found.type === "findReady") onReady();
      else if (found.type === "findResult") {
        onResult(found.seq, found.rect
          ? { total: found.total, current: found.current, rect: found.rect }
          : { total: found.total, current: found.current });
      } else if (found.type === "findSelection") selectedText = found.text;
      else options.onKey?.(found.key);
      return true;
    },
    reset() {
      ready = false;
      selectedText = "";
    },
    dispose() {
      disposed = true;
      ready = false;
      lastFind = null;
      settle(null);
    },
  };
}
