// Find inside an inline HTML preview card of the message flow. The card's sandboxed document searches itself
// (htmlFindScript.js); this is the card's side of the page-level find: it registers the card with the DOM find
// helpers (findInDom), so the session over the question area counts and paints the card's hits along with the text.
import { clearFindFrame, setFindFrame } from "./findInDom";
import type { HtmlFindKey } from "./htmlFind";
import { createHtmlFindClient } from "./htmlFindClient";

export interface InlineHtmlFindOptions {
  /** The card's frame, whose document carries the find runtime built with `nonce`. */
  iframe: HTMLIFrameElement;
  /** What hides while the card shows its source instead: a card that is not on show is not searched. */
  canvas: HTMLElement;
  nonce: string;
  /** The document's runtime came up, so the card can be searched now. */
  onReady(): void;
  /** A find shortcut was typed inside the document; `selection` is the text selected there. */
  onKey(key: HtmlFindKey, selection: string): void;
}

export interface InlineHtmlFind {
  /** Offers a message that arrived from the card's window; true when it belonged to the find runtime. */
  receive(data: unknown): boolean;
  /** The card is going away: stops talking to its document and unregisters it. */
  dispose(): void;
}

export function attachInlineHtmlFind(options: InlineHtmlFindOptions): InlineHtmlFind {
  const { iframe, canvas } = options;
  const client = createHtmlFindClient({
    target: () => iframe.contentWindow,
    nonce: () => options.nonce,
    enabled: () => iframe.isConnected,
    onKey: key => options.onKey(key, client.findSelection()),
    onReady: options.onReady,
  });
  setFindFrame(iframe, {
    searchable: () => iframe.isConnected && !canvas.hidden && client.ready(),
    find: (query, caseSensitive, navigate, current) => client.find(query, caseSensitive, navigate, current),
    select: (index, navigate) => client.select(index, navigate),
    findClear: () => client.findClear(),
    bounds: () => iframe.getBoundingClientRect(),
  });
  return {
    receive: data => client.receive(data),
    dispose() {
      client.dispose();
      clearFindFrame(iframe);
    },
  };
}
