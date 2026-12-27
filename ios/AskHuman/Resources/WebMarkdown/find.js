/* Find on a message page of the phone.

   The text of the page is searched by the same runtime the Mac popup uses (`htmlFindScript.js`, a byte-identical
   copy); this file is what puts it to work on a page that is not a document of its own: it leaves the page's own
   furniture (the bars over code blocks and tables, the notes about diagrams) out of the text, and it takes the HTML
   preview cards of the page, which are frames with a runtime of their own, into the same list of hits, in reading
   order. The app drives it with `AHFind.start / select / stop` and hears back through the `find` script message:
     result     { type: 'result', seq, total, current, rect? }  how many hits there are, which one is current (-1 for
                none), and, once a hit was brought into view, where it sits in the page (points from its top left)
     key        { type: 'key', key, metaKey, ctrlKey, shiftKey, altKey }  a find shortcut typed on a keyboard
   The page does not scroll (the screen does), so nothing here scrolls the page itself; the runtime still moves the
   scrollers inside it (a wide code block, a card's own document) and says where the hit ended up. While a search is
   on, the hits follow the page: when its content is drawn again, or a diagram or a card finishes, they are found anew. */
(function () {
  'use strict';

  if (typeof initAskHumanHtmlFind !== 'function') return;

  var PAGE_NONCE = 'ah-page-find';
  // The page's own furniture: bars with the captions and buttons of the blocks, and the notes under them.
  var FURNITURE = '[data-find-skip], .mermaid-status, .html-preview-status';

  var engine = null;
  var engineReply = null;
  var cards = [];
  // What the person is searching for, while they are.
  var active = null;
  var lastSeq = 0;
  // The hit that is current: in the page's own text (`card` is null), or in one of the cards. Its position in the list
  // is worked out when it is needed, since the cards say how many hits they have one at a time, and the hits before
  // it come and go.
  var current = null;
  var observer = null;
  var redrawQueued = false;

  function post(payload) {
    // Attachment views also load find.js without the Markdown renderer.
    try {
      if (window.AHHost) window.AHHost.post('find', payload);
      else window.webkit.messageHandlers.find.postMessage(payload);
    } catch (e) { /* not in the app */ }
  }

  function theme() {
    return window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }

  function ensureEngine() {
    if (!engine) {
      engine = initAskHumanHtmlFind({
        nonce: PAGE_NONCE,
        theme: theme(),
        mac: true,
        skip: FURNITURE,
        searchDetails: !!document.getElementById('content'),
        // A message page lies in a scroll view of the app, which brings a hit into view; a document of its own scrolls itself.
        hostScrolls: !!document.getElementById('content'),
        post: function (message) {
          if (message.type === 'ah-html-find-result') engineReply = message;
          else if (message.type === 'ah-html-find-key') forwardKey(message);
        }
      });
    }
    engine.setTheme(theme());
    return engine;
  }

  function forwardKey(message) {
    post({
      type: 'key',
      key: message.key,
      metaKey: !!message.metaKey,
      ctrlKey: !!message.ctrlKey,
      shiftKey: !!message.shiftKey,
      altKey: !!message.altKey
    });
  }

  // ---- the cards ----

  function cardFor(source, data) {
    for (var i = 0; i < cards.length; i++) {
      var card = cards[i];
      if (card.iframe.contentWindow === source && card.nonce === data.nonce) return card;
    }
    return null;
  }

  function prune() {
    cards = cards.filter(function (card) { return card.iframe.isConnected; });
  }

  // A card that shows its page (not the source text beside it) and has said that it can search.
  function searchable(card) {
    return card.ready && card.iframe.isConnected && card.iframe.getClientRects().length > 0;
  }

  function tell(card, message) {
    try {
      message.nonce = card.nonce;
      card.iframe.contentWindow.postMessage(message, '*');
    } catch (e) { /* the frame is gone */ }
  }

  // Has the card search again; `keep` is the hit of it that stays current (-1: none).
  function ask(card, keep) {
    card.total = 0;
    card.current = -1;
    if (!active || !searchable(card)) return;
    tell(card, {
      type: 'ah-html-find', seq: lastSeq, query: active.query, caseSensitive: active.caseSensitive,
      navigate: false, current: keep
    });
  }

  function dismiss(card) {
    card.total = 0;
    card.current = -1;
    if (card.ready) tell(card, { type: 'ah-html-find-clear' });
  }

  window.addEventListener('message', function (event) {
    var data = event.data;
    if (!data || typeof data !== 'object' || typeof data.type !== 'string') return;
    var card = cardFor(event.source, data);
    if (!card) return;
    if (data.type === 'ah-html-find-ready') {
      card.ready = true;
      ask(card, -1);
    } else if (data.type === 'ah-html-find-result') {
      if (!active) return;
      card.total = typeof data.total === 'number' ? data.total : 0;
      card.current = typeof data.current === 'number' ? data.current : -1;
      var rect = null;
      // Where the card's own hit is, in the card's document: it is the page's to say where that is on the page.
      if (data.rect && current && current.card === card && typeof data.rect.top === 'number') {
        var box = card.iframe.getBoundingClientRect();
        rect = {
          top: box.top + data.rect.top, left: box.left + data.rect.left,
          width: data.rect.width, height: data.rect.height
        };
      }
      publish(lastSeq, rect);
    } else if (data.type === 'ah-html-find-key') {
      forwardKey(data);
    }
  });

  // ---- the list of hits ----

  // Whether the hit `range` is before `node` in the page.
  function before(range, node) {
    return !!(node.compareDocumentPosition(range.startContainer) & Node.DOCUMENT_POSITION_PRECEDING);
  }

  // How many hits of the page's own text come before `node`.
  function hitsBefore(node) {
    var lo = 0;
    var hi = engine.count();
    while (lo < hi) {
      var mid = (lo + hi) >> 1;
      if (before(engine.rangeAt(mid), node)) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }

  // The hits in reading order: stretches of the page's text, with each card's hits where the card stands.
  function layout() {
    prune();
    var textTotal = engine ? engine.count() : 0;
    var shown = cards.filter(function (card) { return card.total > 0 && searchable(card); });
    shown.sort(function (a, b) {
      return a.iframe.compareDocumentPosition(b.iframe) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1;
    });
    var parts = [];
    var from = 0;
    var total = 0;
    shown.forEach(function (card) {
      var at = Math.max(from, hitsBefore(card.iframe));
      if (at > from) parts.push({ card: null, from: from, to: at, start: total });
      total += at - from;
      from = at;
      parts.push({ card: card, from: 0, to: card.total, start: total });
      total += card.total;
    });
    if (textTotal > from) parts.push({ card: null, from: from, to: textTotal, start: total });
    total += Math.max(0, textTotal - from);
    return { parts: parts, total: total };
  }

  function locate(list, index) {
    for (var i = 0; i < list.parts.length; i++) {
      var part = list.parts[i];
      if (index >= part.start && index < part.start + (part.to - part.from)) {
        return { card: part.card, local: part.from + (index - part.start) };
      }
    }
    return null;
  }

  function position(list, hit) {
    if (!hit) return -1;
    for (var i = 0; i < list.parts.length; i++) {
      var part = list.parts[i];
      if (part.card === hit.card && hit.local >= part.from && hit.local < part.to) {
        return part.start + (hit.local - part.from);
      }
    }
    return -1;
  }

  function publish(seq, rect) {
    var list = layout();
    var index = position(list, current);
    if (index < 0) current = null;
    var message = { type: 'result', seq: seq, total: list.total, current: index };
    if (rect && index >= 0) message.rect = rect;
    post(message);
  }

  function textCommand(message) {
    engineReply = null;
    engine.handleCommand(message);
    return engineReply;
  }

  // ---- following the page ----

  // The content was drawn again, or something in it finished (a diagram, a card): the hits are found anew, and the
  // current one stays where it was in the text as far as the new text allows.
  function search(keepText, keepCard) {
    var text = keepText;
    textCommand({
      type: 'ah-html-find', seq: lastSeq, query: active.query, caseSensitive: active.caseSensitive,
      navigate: false, current: text
    });
    if (current && !current.card) {
      var count = engine.count();
      current = count > 0 ? { card: null, local: Math.min(Math.max(text, 0), count - 1) } : null;
    }
    prune();
    cards.forEach(function (card) { ask(card, current && current.card === card ? keepCard : -1); });
    publish(lastSeq, null);
  }

  function follow() {
    if (!active || !engine) return;
    var hit = current;
    search(hit && !hit.card ? hit.local : -1, hit && hit.card ? hit.local : -1);
  }

  function watch() {
    if (observer || typeof MutationObserver === 'undefined') return;
    var root = document.getElementById('content');
    if (!root) return;
    observer = new MutationObserver(function () {
      if (!active || redrawQueued) return;
      redrawQueued = true;
      requestAnimationFrame(function () {
        redrawQueued = false;
        follow();
      });
    });
    observer.observe(root, { childList: true, subtree: true, characterData: true });
  }

  window.AHFind = {
    /* The script of the find runtime, for a card's document (see `buildSandboxedHtml` in render.js). */
    bootstrap: function (nonce, cardTheme) {
      return '(function(){"use strict";' + initAskHumanHtmlFind.toString() + ';' +
        'var post=window.parent&&window.parent!==window?function(m){window.parent.postMessage(m,"*");}:function(){};' +
        'initAskHumanHtmlFind({nonce:' + JSON.stringify(nonce) + ',theme:' + JSON.stringify(cardTheme) +
        ',mac:true,post:post});})();';
    },

    /* A card was put on the page; it joins the search once its runtime says it is ready. */
    cardCreated: function (iframe, nonce) {
      prune();
      cards.push({ iframe: iframe, nonce: nonce, ready: false, total: 0, current: -1 });
    },

    start: function (query, caseSensitive, seq) {
      lastSeq = seq;
      current = null;
      active = query ? { query: String(query), caseSensitive: !!caseSensitive } : null;
      if (!active) {
        if (engine) textCommand({ type: 'ah-html-find-clear' });
        prune();
        cards.forEach(dismiss);
        publish(seq, null);
        return;
      }
      ensureEngine();
      watch();
      search(-1, -1);
    },

    /* Makes hit `index` the current one (-1: none); `navigate` brings it into view, and says where it is. */
    select: function (index, navigate, seq) {
      lastSeq = seq;
      if (!active || !engine) { publish(seq, null); return; }
      var list = layout();
      var at = index >= 0 ? locate(list, index) : null;
      current = at;
      cards.forEach(function (card) {
        if (card.total > 0 && searchable(card) && !(at && at.card === card)) {
          tell(card, { type: 'ah-html-find-select', seq: seq, index: -1, navigate: false });
        }
      });
      if (at && at.card) {
        textCommand({ type: 'ah-html-find-select', seq: seq, index: -1, navigate: false });
        // The card answers with where the hit is in its own document; the answer is passed on from there.
        tell(at.card, { type: 'ah-html-find-select', seq: seq, index: at.local, navigate: !!navigate });
        publish(seq, null);
        return;
      }
      var reply = textCommand({
        type: 'ah-html-find-select', seq: seq, index: at ? at.local : -1, navigate: !!navigate
      });
      var rect = reply && reply.rect ? {
        top: reply.rect.top, left: reply.rect.left, width: reply.rect.width, height: reply.rect.height
      } : null;
      publish(seq, rect);
    },

    stop: function () {
      active = null;
      current = null;
      if (engine) textCommand({ type: 'ah-html-find-clear' });
      prune();
      cards.forEach(dismiss);
    },

    /* The words selected on the page, to start a search from them. */
    selection: function () {
      var selected = window.getSelection ? String(window.getSelection()) : '';
      return selected.replace(/\s+/g, ' ').trim().slice(0, 200);
    }
  };
})();
