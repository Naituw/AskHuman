/* In-page find runtime for the sandboxed HTML preview (desktop attachment panel and inline cards).
 * The phone app bundles a byte-identical copy (ios/AskHuman/Resources/WebMarkdown/htmlFindScript.js, kept equal
 * by a test) and runs it on its message pages, text and HTML attachments and inline cards as well.
 *
 * Injected into <head> before author scripts. The host cannot reach into the opaque-origin iframe, so
 * the text search, highlighting and scrolling live here; the host exchanges nonce-tagged messages only
 * (queries and navigation in, counts and shortcut keys out).
 *
 * Text model: the text of one block is a "run", so a hit may span inline elements (<b>fo</b>o) but never
 * a block boundary, a <br> or a replaced element. Any run of whitespace reads as one space (the query's too),
 * so a phrase is found whatever its line breaks and indentation in the source, and text that is not
 * rendered (display:none, visibility:hidden, a closed <details>) is not searched.
 *
 * Exposes `initAskHumanHtmlFind(config)` (`config`: nonce, theme, mac, post, and optionally `skip`, a CSS selector
 * of the subtrees that are the page's own furniture and not its text, and `hostScrolls`, set by a host that scrolls the
 * page itself and wants only the containers inside it moved) inside a private IIFE closure; never leaks
 * globals when wrapped by the host loader. The object it returns also lets an embedding page read the hits
 * (`count`, `rangeAt`) to put them in reading order with its own, and change the theme the hits are drawn in.
 */
function initAskHumanHtmlFind(config) {
  "use strict";

  var NONCE = config.nonce;
  var post = config.post;
  var DARK = config.theme === "dark";
  var MAC = !!config.mac;
  var SKIP = typeof config.skip === "string" ? config.skip : "";
  // The phone's message page is as tall as its text and lies in a scroll view of the app, which brings a hit into view
  // from the `rect` of the answer. Scrolling the page here would push it into the overscroll of its web view instead.
  var SCROLLS_PAGE = config.hostScrolls !== true;
  var doc = document;
  var win = window;

  // Snapshot native APIs before author scripts can tamper with them.
  var nativeCreateRange = doc.createRange ? doc.createRange.bind(doc) : null;
  var nativeGetComputedStyle = win.getComputedStyle
    ? win.getComputedStyle.bind(win)
    : function () { return {}; };
  var nativeGetSelection = win.getSelection
    ? win.getSelection.bind(win)
    : function () { return null; };
  var nativeMatches = typeof Element !== "undefined" && Element.prototype.matches ? Element.prototype.matches : null;
  var nativeSetTimeout = win.setTimeout.bind(win);
  var nativeClearTimeout = win.clearTimeout.bind(win);
  var nativeRAF = win.requestAnimationFrame
    ? win.requestAnimationFrame.bind(win)
    : function (fn) { return nativeSetTimeout(fn, 16); };
  var cssHighlights = typeof CSS !== "undefined" && CSS.highlights ? CSS.highlights : null;
  var HighlightCtor = typeof Highlight !== "undefined" ? Highlight : null;
  // Engines without the CSS Custom Highlight API (before Safari 17.2) only get the current hit drawn.
  var useCssHighlights = !config.overlayOnly && !!(cssHighlights && HighlightCtor);

  var MAX_MATCHES = 50000;
  var REVEAL_MARGIN = 48;
  var SELECTION_MAX = 200;
  var SELECTION_DELAY_MS = 120;
  var NAME_ALL = "ah-find";
  var NAME_CURRENT = "ah-find-current";
  var SVG_NS = "http://www.w3.org/2000/svg";
  // Never show their text, and leave the surrounding text as it is.
  var HIDDEN_TAGS = { script: 1, style: 1, noscript: 1, template: 1 };
  // Draw their own content (or none): the text inside is not the page's, and the text around them is cut.
  var OPAQUE_TAGS = { textarea: 1, select: 1, canvas: 1, video: 1, audio: 1, iframe: 1 };
  // Cut the text around them, but their children (an <object>'s fallback, an <svg>'s <text>) still count.
  var BREAK_TAGS = { br: 1, hr: 1, img: 1, svg: 1, object: 1, embed: 1, input: 1 };
  // Same colours as the host's own find marks (popup.css), per theme.
  var COLOR_ALL = "";
  var COLOR_CURRENT = "";
  function applyThemeColors() {
    COLOR_ALL = DARK ? "rgba(255, 214, 10, 0.42)" : "rgba(255, 214, 10, 0.72)";
    COLOR_CURRENT = DARK ? "rgba(255, 159, 10, 0.62)" : "rgba(255, 159, 10, 0.9)";
  }
  applyThemeColors();
  // Drawn over the text instead of behind it, so the fill stays translucent.
  var COLOR_OVERLAY = "rgba(255, 159, 10, 0.35)";

  var matches = [];
  var current = -1;
  var infoCache = new Map();
  var highlightAll = null;
  var highlightCurrent = null;
  var styleEl = null;
  var overlayHost = null;
  var overlayShadow = null;
  var overlayRaf = 0;
  var lastSelection = "";
  var selectionTimer = 0;

  // ===== Text runs =====

  function infoOf(el) {
    var info = infoCache.get(el);
    if (!info) {
      var cs = nativeGetComputedStyle(el) || {};
      info = {
        display: cs.display || "",
        visible: cs.visibility !== "hidden" && cs.visibility !== "collapse",
        block: null
      };
      infoCache.set(el, info);
    }
    return info;
  }

  function isBoundary(el, info) {
    var d = info.display;
    if (d !== "" && d !== "inline" && d !== "contents" && d.indexOf("ruby") !== 0) return true;
    return el.localName === "text" && el.namespaceURI === SVG_NS;
  }

  // The nearest ancestor that starts a new line box; text under the same one reads as one run.
  function blockOf(el) {
    var chain = [];
    var block = null;
    var cur = el;
    while (cur) {
      var info = infoOf(cur);
      if (info.block) { block = info.block; break; }
      chain.push(info);
      if (isBoundary(cur, info)) { block = cur; break; }
      cur = cur.parentElement;
    }
    if (!block) block = doc.documentElement;
    for (var i = 0; i < chain.length; i++) chain[i].block = block;
    return block;
  }

  // A closed <details> shows its first <summary> and nothing else. Layout cannot tell: engines keep boxes for the
  // skipped content and report them from some calls and not others.
  function hiddenByClosedDetails(node) {
    if (config.searchDetails) return false;
    var parent = node.parentNode;
    if (!parent || parent.nodeType !== 1 || parent.localName !== "details" || parent.open) return false;
    for (var child = parent.firstElementChild; child; child = child.nextElementSibling) {
      if (child.localName === "summary") return child !== node;
    }
    return true;
  }

  // Whitespace that renders as one space. A no-break space is not part of it: it is a space of its own that nothing
  // folds into.
  var BLANKS = /[ \t\n\r\f]+/g;
  var BLANKS_AT_START = /^[ \t\n\r\f]+/;
  var BLANKS_AT_END = /[ \t\n\r\f]$/;
  var SEVERAL_BLANKS = /[ \t\n\r\f]{2,}/g;
  var NO_BREAK_SPACES = /\u00a0/g;

  // Every run of whitespace reads as one space, preformatted text included: "a   b" and "a b" find each other. A run of
  // text keeps what each of its text nodes gave it as a piece, and with it only the places where the text is shorter
  // than the node's (the blanks that were folded away), so a log of megabytes costs a few passes of the engine's own
  // string functions and not an entry for every character.
  function appendText(run, node, value) {
    // After a space (or at the start of a run) the blanks that open the node add nothing.
    var lead = 0;
    if (run.space) {
      var head = BLANKS_AT_START.exec(value);
      if (head) lead = head[0].length;
    }
    // `at[i]` is the index in the piece's text from which its characters sit `shift[i]` further on in the node.
    var at = null;
    var shift = null;
    var dropped = lead;
    if (lead) {
      at = [0];
      shift = [lead];
    }
    SEVERAL_BLANKS.lastIndex = lead;
    var blanks;
    while ((blanks = SEVERAL_BLANKS.exec(value))) {
      if (!at) {
        at = [];
        shift = [];
      }
      // The first blank stays, the rest go: what follows starts one character after the one that stays.
      at.push(blanks.index - dropped + 1);
      dropped += blanks[0].length - 1;
      shift.push(dropped);
    }
    var text = (lead ? value.slice(lead) : value).replace(BLANKS, " ").replace(NO_BREAK_SPACES, " ");
    run.space = BLANKS_AT_END.test(value);
    if (!text) return;
    run.pieces.push({ node: node, start: run.text.length, at: at, shift: shift });
    run.text += text;
  }

  function addText(node, runs, state) {
    var value = node.nodeValue;
    var parent = node.parentElement;
    if (!value || !parent || hiddenByClosedDetails(node)) return;
    if (!infoOf(parent).visible) return;
    var block = blockOf(parent);
    if (!state.run || block !== state.block) {
      state.run = { text: "", pieces: [], space: true, folded: null };
      state.block = block;
      runs.push(state.run);
    }
    appendText(state.run, node, value);
  }

  // The page's own furniture (an embedding page marks it): drawn, but not part of the text, like an opaque element.
  function isSkipped(el) {
    if (!SKIP || !nativeMatches) return false;
    try {
      return nativeMatches.call(el, SKIP);
    } catch (_) {
      return false;
    }
  }

  // The next node in document order that is not inside `node`, never leaving `root`.
  function skipSubtree(node, root) {
    while (node && node !== root) {
      if (node.nextSibling) return node.nextSibling;
      node = node.parentNode;
    }
    return null;
  }

  // Walks without recursion: a generated page may nest elements deeper than the call stack allows.
  function visit(root, runs, state) {
    var node = root.firstChild;
    while (node) {
      var enter = false;
      if (node.nodeType === 3) {
        addText(node, runs, state);
      } else if (node.nodeType === 1) {
        var name = node.localName;
        if (!HIDDEN_TAGS[name] && !hiddenByClosedDetails(node) && infoOf(node).display !== "none") {
          if (OPAQUE_TAGS[name] || isSkipped(node)) {
            state.run = null;
          } else {
            if (BREAK_TAGS[name]) state.run = null;
            enter = true;
          }
        }
      }
      node = enter && node.firstChild ? node.firstChild : skipSubtree(node, root);
    }
  }

  function collectRuns() {
    var runs = [];
    var root = doc.body || doc.documentElement;
    infoCache = new Map();
    if (root && infoOf(root).display !== "none") visit(root, runs, { run: null, block: null });
    return runs;
  }

  // ===== Matching =====

  // Lower-cases without moving a character: indices of the folded text are those of the original. Only two characters
  // lower-case to more or to less than themselves according to what is around them (a capital sigma at the end of a
  // word, and the dotted capital I), so a text with neither is folded in one go, and any other goes char by char.
  var CASE_BY_CONTEXT = /[\u0130\u03a3]/;
  function fold(text) {
    if (!CASE_BY_CONTEXT.test(text)) {
      var lower = text.toLowerCase();
      if (lower.length === text.length) return lower;
    }
    var out = "";
    for (var i = 0; i < text.length; i++) {
      var c = text.charAt(i);
      var l = c.toLowerCase();
      out += l.length === 1 ? l : c;
    }
    return out;
  }

  function normalizeQuery(query, caseSensitive) {
    var q = String(query).replace(/\u00a0/g, " ").replace(/[ \t\n\r\f]+/g, " ");
    return caseSensitive ? q : fold(q);
  }

  // Where the character at `index` of a run is: its text node and its offset in it.
  function locate(run, index) {
    var pieces = run.pieces;
    var lo = 0;
    var hi = pieces.length - 1;
    while (lo < hi) {
      var mid = (lo + hi + 1) >> 1;
      if (pieces[mid].start <= index) lo = mid;
      else hi = mid - 1;
    }
    var piece = pieces[lo];
    var offset = index - piece.start;
    var at = piece.at;
    if (at && at[0] <= offset) {
      var first = 0;
      var last = at.length - 1;
      while (first < last) {
        var between = (first + last + 1) >> 1;
        if (at[between] <= offset) first = between;
        else last = between - 1;
      }
      offset += piece.shift[first];
    }
    return { node: piece.node, offset: offset };
  }

  function makeRange(run, start, end) {
    if (!nativeCreateRange) return null;
    var range = nativeCreateRange();
    try {
      var from = locate(run, start);
      var to = locate(run, end - 1);
      range.setStart(from.node, from.offset);
      range.setEnd(to.node, to.offset + 1);
    } catch (_) {
      return null;
    }
    return range;
  }

  function buildMatches(runs, needle, caseSensitive) {
    var out = [];
    if (!needle) return out;
    for (var i = 0; i < runs.length && out.length < MAX_MATCHES; i++) {
      var run = runs[i];
      var hay = caseSensitive ? run.text : (run.folded || (run.folded = fold(run.text)));
      var from = 0;
      var idx;
      while ((idx = hay.indexOf(needle, from)) >= 0) {
        var range = makeRange(run, idx, idx + needle.length);
        if (range) out.push(range);
        from = idx + Math.max(1, needle.length);
        if (out.length >= MAX_MATCHES) break;
      }
    }
    return out;
  }

  // ===== Highlighting =====

  function ensureHighlightStyle() {
    if (styleEl && styleEl.isConnected) return;
    styleEl = doc.createElement("style");
    styleEl.setAttribute("data-ah-find-style", "");
    styleEl.textContent = highlightCss();
    (doc.head || doc.documentElement).appendChild(styleEl);
  }

  function highlightCss() {
    return "::highlight(" + NAME_ALL + ") { background-color: " + COLOR_ALL + "; }\n" +
      "::highlight(" + NAME_CURRENT + ") { background-color: " + COLOR_CURRENT + "; }";
  }

  // For a host whose page changes its colour scheme while the runtime stays: the hits are drawn in the new colours.
  function setTheme(theme) {
    DARK = theme === "dark";
    applyThemeColors();
    if (styleEl && styleEl.isConnected) styleEl.textContent = highlightCss();
  }

  // One Highlight object stays registered and its range is swapped: replacing the object in the registry leaves the
  // previous current hit painted in the current colour in WebKit, while `clear()` / `add()` repaint both ranges.
  function paintCurrentHighlight() {
    if (!highlightCurrent) {
      highlightCurrent = new HighlightCtor();
      highlightCurrent.priority = 1;
      cssHighlights.set(NAME_CURRENT, highlightCurrent);
    }
    highlightCurrent.clear();
    if (current >= 0 && matches[current]) highlightCurrent.add(matches[current]);
  }

  function ensureOverlay() {
    if (overlayHost && overlayHost.isConnected) return overlayShadow;
    overlayHost = doc.createElement("ah-find-root");
    overlayHost.setAttribute(
      "style",
      "all: initial; position: absolute; left: 0; top: 0; width: 0; height: 0; " +
        "z-index: 2147483647; pointer-events: none;"
    );
    overlayShadow = overlayHost.attachShadow ? overlayHost.attachShadow({ mode: "closed" }) : overlayHost;
    doc.documentElement.appendChild(overlayHost);
    return overlayShadow;
  }

  function removeOverlay() {
    if (overlayHost && overlayHost.parentNode) overlayHost.parentNode.removeChild(overlayHost);
    overlayHost = null;
    overlayShadow = null;
  }

  function clipsOverflow(value) {
    return value === "auto" || value === "scroll" || value === "hidden" || value === "overlay" || value === "clip";
  }

  // Boxes of the containers that cut the hit off at their edge (the page itself scrolls with the overlay).
  function clippingBoxes(range) {
    var boxes = [];
    var node = range.startContainer;
    var el = node && node.nodeType === 1 ? node : node && node.parentElement;
    while (el && el !== doc.body && el !== doc.documentElement) {
      var cs = nativeGetComputedStyle(el) || {};
      if (clipsOverflow(cs.overflowX) || clipsOverflow(cs.overflowY)) boxes.push(el.getBoundingClientRect());
      el = el.parentElement;
    }
    return boxes;
  }

  // Fallback: draw boxes over the current hit only, in document coordinates and inside its scroll containers.
  function paintOverlay() {
    var range = current >= 0 ? matches[current] : null;
    if (!range) { removeOverlay(); return; }
    var root = ensureOverlay();
    while (root.firstChild) root.removeChild(root.firstChild);
    var rects = range.getClientRects();
    var clips = clippingBoxes(range);
    var dx = win.pageXOffset || 0;
    var dy = win.pageYOffset || 0;
    for (var i = 0; i < rects.length; i++) {
      var left = rects[i].left;
      var top = rects[i].top;
      var right = rects[i].right;
      var bottom = rects[i].bottom;
      for (var j = 0; j < clips.length; j++) {
        left = Math.max(left, clips[j].left);
        top = Math.max(top, clips[j].top);
        right = Math.min(right, clips[j].right);
        bottom = Math.min(bottom, clips[j].bottom);
      }
      if (right <= left || bottom <= top) continue;
      var box = doc.createElement("div");
      box.setAttribute(
        "style",
        "position: absolute; left: " + (left + dx) + "px; top: " + (top + dy) + "px; " +
          "width: " + (right - left) + "px; height: " + (bottom - top) + "px; border-radius: 2px; " +
          "background: " + COLOR_OVERLAY + "; outline: 1px solid rgba(255, 159, 10, 0.85);"
      );
      root.appendChild(box);
    }
  }

  function scheduleOverlay() {
    if (useCssHighlights || overlayRaf || !overlayHost) return;
    overlayRaf = nativeRAF(function () {
      overlayRaf = 0;
      if (overlayHost) paintOverlay();
    });
  }

  function paint() {
    unpaint();
    if (!matches.length) return;
    if (useCssHighlights) {
      ensureHighlightStyle();
      highlightAll = new HighlightCtor();
      for (var i = 0; i < matches.length; i++) highlightAll.add(matches[i]);
      cssHighlights.set(NAME_ALL, highlightAll);
      paintCurrentHighlight();
    } else {
      paintOverlay();
    }
  }

  function paintCurrent() {
    if (useCssHighlights) paintCurrentHighlight();
    else paintOverlay();
  }

  function unpaint() {
    if (useCssHighlights) {
      cssHighlights.delete(NAME_ALL);
      cssHighlights.delete(NAME_CURRENT);
    }
    highlightAll = null;
    highlightCurrent = null;
    removeOverlay();
  }

  // ===== Scrolling =====

  function scrollsOn(el) {
    var cs = nativeGetComputedStyle(el) || {};
    var y = cs.overflowY;
    var x = cs.overflowX;
    var scrollableY = (y === "auto" || y === "scroll" || y === "overlay") && el.scrollHeight > el.clientHeight;
    var scrollableX = (x === "auto" || x === "scroll" || x === "overlay") && el.scrollWidth > el.clientWidth;
    return scrollableX || scrollableY;
  }

  // How far to move so that [start, end] sits centred in [lo, hi]; zero while it is already comfortably inside.
  function centerDelta(start, end, lo, hi) {
    if (start >= lo + REVEAL_MARGIN && end <= hi - REVEAL_MARGIN) return 0;
    return start - lo - ((hi - lo) - (end - start)) / 2;
  }

  function firstRect(range) {
    var rects = range.getClientRects();
    return rects && rects.length ? rects[0] : null;
  }

  // Bring the hit into view through every scroll container it sits in, innermost first.
  function reveal(range) {
    if (config.searchDetails) {
      for (var ancestor = range.startContainer.parentElement; ancestor; ancestor = ancestor.parentElement) {
        if (ancestor.localName === "details" && !ancestor.querySelector(":scope > summary")?.contains(range.startContainer)) {
          ancestor.open = true;
        }
      }
    }
    var rect = firstRect(range);
    if (!rect) return;
    var node = range.startContainer;
    var el = node && node.nodeType === 1 ? node : node && node.parentElement;
    while (el && el !== doc.documentElement) {
      if (scrollsOn(el)) {
        var box = el.getBoundingClientRect();
        var dy = centerDelta(rect.top, rect.bottom, box.top, box.bottom);
        if (dy) el.scrollTop += dy;
        var dx = centerDelta(rect.left, rect.right, box.left, box.right);
        if (dx) el.scrollLeft += dx;
        rect = firstRect(range) || rect;
      }
      el = el.parentElement;
    }
    if (!SCROLLS_PAGE) return;
    var root = doc.documentElement || {};
    var vy = withinPage(centerDelta(rect.top, rect.bottom, 0, win.innerHeight), win.pageYOffset, win.innerHeight, root.scrollHeight);
    var vx = withinPage(centerDelta(rect.left, rect.right, 0, win.innerWidth), win.pageXOffset, win.innerWidth, root.scrollWidth);
    if (vx || vy) win.scrollBy(vx, vy);
  }

  // `delta` cut down to what the page can move: a page pushed past its top or end would go into the overscroll of an
  // iOS web view instead (an unknown extent, as in a document without layout, sets no upper limit).
  function withinPage(delta, offset, viewport, extent) {
    offset = offset || 0;
    var max = extent > 0 ? Math.max(0, extent - viewport) : Infinity;
    return Math.min(max, Math.max(0, offset + delta)) - offset;
  }

  // ===== Commands from the host =====

  // `revealed`: the current hit was just brought into view, so where it sits in this viewport is worth reporting
  // (a host that embeds this frame uses it to bring the frame's own hit on screen).
  function reply(seq, revealed) {
    var message = {
      type: "ah-html-find-result",
      nonce: NONCE,
      seq: typeof seq === "number" ? seq : 0,
      total: matches.length,
      current: current
    };
    var rect = revealed && current >= 0 ? firstRect(matches[current]) : null;
    if (rect) message.rect = { top: rect.top, left: rect.left, width: rect.width, height: rect.height };
    post(message);
  }

  function runFind(msg) {
    var query = typeof msg.query === "string" ? msg.query : "";
    var caseSensitive = !!msg.caseSensitive;
    unpaint();
    matches = [];
    current = -1;
    if (query) {
      matches = buildMatches(collectRuns(), normalizeQuery(query, caseSensitive), caseSensitive);
      if (matches.length) {
        var want = typeof msg.current === "number" && isFinite(msg.current) ? Math.floor(msg.current) : 0;
        // A negative index shows every hit with none of them current.
        current = want < 0 ? -1 : Math.min(want, matches.length - 1);
      }
    }
    paint();
    var revealed = false;
    if (msg.navigate && current >= 0) {
      reveal(matches[current]);
      revealed = true;
    }
    reply(msg.seq, revealed);
  }

  function runGo(msg) {
    var n = matches.length;
    var revealed = false;
    var delta = typeof msg.delta === "number" && isFinite(msg.delta) ? Math.round(msg.delta) : 0;
    if (n && (current >= 0 || delta !== 0)) {
      // With no current hit, forward steps start before the first hit and backward steps after the last.
      var from = current >= 0 ? current : delta > 0 ? -1 : n;
      current = (((from + delta) % n) + n) % n;
      paintCurrent();
      reveal(matches[current]);
      revealed = true;
    }
    reply(msg.seq, revealed);
  }

  // Moves the current hit to an absolute index (negative: none) among the hits the last search found.
  function runSelect(msg) {
    var n = matches.length;
    var revealed = false;
    if (n) {
      var index = typeof msg.index === "number" && isFinite(msg.index) ? Math.floor(msg.index) : -1;
      current = index < 0 ? -1 : Math.min(index, n - 1);
      paintCurrent();
      if (msg.navigate && current >= 0) {
        reveal(matches[current]);
        revealed = true;
      }
    }
    reply(msg.seq, revealed);
  }

  function runClear() {
    unpaint();
    matches = [];
    current = -1;
  }

  function handleCommand(msg) {
    if (!msg || typeof msg !== "object") return;
    if (msg.type === "ah-html-find") runFind(msg);
    else if (msg.type === "ah-html-find-go") runGo(msg);
    else if (msg.type === "ah-html-find-select") runSelect(msg);
    else if (msg.type === "ah-html-find-clear") runClear();
  }

  win.addEventListener("message", function (event) {
    if (event.source !== win.parent) return;
    var data = event.data;
    if (!data || typeof data !== "object" || data.nonce !== NONCE) return;
    handleCommand(data);
  });

  // ===== Reports to the host =====

  // Keep the host's copy of the selection current so a find can start from it.
  function reportSelection() {
    selectionTimer = 0;
    var sel = nativeGetSelection();
    var text = sel ? String(sel).replace(/\s+/g, " ").trim() : "";
    if (text.length > SELECTION_MAX) text = text.slice(0, SELECTION_MAX);
    if (text === lastSelection) return;
    lastSelection = text;
    post({ type: "ah-html-find-selection", nonce: NONCE, text: text });
  }

  doc.addEventListener("selectionchange", function () {
    if (!selectionTimer) selectionTimer = nativeSetTimeout(reportSelection, SELECTION_DELAY_MS);
  });

  // Keys typed inside the iframe never reach the host document: hand over the find shortcuts.
  function onKeydown(event) {
    if (!event.isTrusted || event.isComposing) return;
    var key = event.key && event.key.length === 1 ? event.key.toLowerCase() : event.key;
    // Only the modifier the platform advertises; the other one is the page's own (Ctrl+F moves a caret on macOS).
    var primary = MAC ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
    var isFind = primary && !event.altKey && (key === "f" || key === "g");
    if (!isFind && key !== "Escape") return;
    if (isFind) event.preventDefault();
    // Messages arrive in order: a selection made an instant ago must reach the host before the key that reads it.
    if (selectionTimer) {
      nativeClearTimeout(selectionTimer);
      reportSelection();
    }
    post({
      type: "ah-html-find-key",
      nonce: NONCE,
      key: key,
      metaKey: !!event.metaKey,
      ctrlKey: !!event.ctrlKey,
      shiftKey: !!event.shiftKey,
      altKey: !!event.altKey
    });
  }

  // On the window, which runs this before any other capture listener the page registers later.
  win.addEventListener("keydown", onKeydown, true);

  if (!useCssHighlights) {
    win.addEventListener("scroll", scheduleOverlay, true);
    win.addEventListener("resize", scheduleOverlay);
  }

  function announceReady() {
    post({ type: "ah-html-find-ready", nonce: NONCE });
  }

  if (doc.readyState === "loading") doc.addEventListener("DOMContentLoaded", announceReady);
  else announceReady();

  return {
    handleCommand: handleCommand,
    onKeydown: onKeydown,
    count: function () { return matches.length; },
    rangeAt: function (index) { return matches[index] || null; },
    setTheme: setTheme
  };
}
