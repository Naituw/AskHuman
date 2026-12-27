/* Shared zero-dependency HTML sandbox annotator runtime (spec docs/specs/html-annotations.md).
 * Injected into <head> before author scripts on both Desktop (<iframe sandbox="allow-scripts">)
 * and iOS (SandboxedHtmlWebView WKWebView).
 *
 * Exposes `initAskHumanHtmlAnnotator(config)` inside a private IIFE closure; never leaks globals
 * when wrapped by the host loader.
 */
function initAskHumanHtmlAnnotator(config) {
  "use strict";

  var NONCE = config.nonce;
  var post = config.post;
  var IS_IOS = !!config.isIos;
  var IS_TOUCH = IS_IOS || !!config.isAndroid || navigator.maxTouchPoints > 0;
  var doc = document;
  var win = window;

  // Snapshot native DOM APIs before author scripts can tamper with them.
  var nativeAttachShadow = Element.prototype.attachShadow;
  var nativeElementsFromPoint = doc.elementsFromPoint
    ? doc.elementsFromPoint.bind(doc)
    : function () { return []; };
  var nativeGetSelection = win.getSelection
    ? win.getSelection.bind(win)
    : function () { return null; };
  var nativeCreateTreeWalker = doc.createTreeWalker
    ? doc.createTreeWalker.bind(doc)
    : null;
  var nativeCreateRange = doc.createRange
    ? doc.createRange.bind(doc)
    : null;
  var nativeGetComputedStyle = win.getComputedStyle
    ? win.getComputedStyle.bind(win)
    : function () { return {}; };
  var nativeQuerySelector = doc.querySelector
    ? doc.querySelector.bind(doc)
    : function () { return null; };
  var nativeQuerySelectorAll = doc.querySelectorAll
    ? doc.querySelectorAll.bind(doc)
    : function () { return []; };
  var nativeRAF = win.requestAnimationFrame
    ? win.requestAnimationFrame.bind(win)
    : function (fn) { return win.setTimeout(fn, 16); };

  var OVERLAY_TAG = "ah-annotator-root";
  var STYLE_ATTR = "data-ah-annotator-style";
  var TOOL_ATTR = "data-ah-tool";

  var currentTool = "browse";
  var isReadonly = false;
  var entries = [];
  var activeId = null;
  var draftHighlight = null;
  var pulseId = null;
  var pulseTimer = null;

  var overlayHost = null;
  var shadow = null;
  var styleEl = null;
  var hoverBox = null;
  var hoverLabel = null;
  var dragBox = null;
  var dragCount = null;
  var dragLeavesLayer = null;
  var textRectLayer = null;
  var marksLayer = null;
  var rafScheduled = false;

  // Drag state for "area" tool and touch-tap state for "element" tool on iOS.
  var dragActive = false;
  var dragStart = null;
  var dragCurrent = null;
  var lastAreaSampleAt = 0;
  var elementTouch = null;
  var lastTouchPickAt = 0;
  var lastReportedHasSelection = false;

  var SEMANTIC_TAGS = {
    BUTTON: 1, A: 1, INPUT: 1, SELECT: 1, TEXTAREA: 1, IMG: 1, SVG: 1, CANVAS: 1,
    P: 1, H1: 1, H2: 1, H3: 1, H4: 1, H5: 1, H6: 1, LI: 1, LABEL: 1, TD: 1, TH: 1,
    SUMMARY: 1, FIGCAPTION: 1, BLOCKQUOTE: 1, CODE: 1, PRE: 1
  };
  var CONTAINER_TAGS = {
    SECTION: 1, ARTICLE: 1, ASIDE: 1, NAV: 1, HEADER: 1, FOOTER: 1, MAIN: 1,
    FORM: 1, UL: 1, OL: 1, TABLE: 1, DIALOG: 1, FIGURE: 1, DIV: 1
  };
  var PRIORITY_ATTRS = [
    "id", "data-testid", "role", "aria-label", "name", "type", "href", "src",
    "class", "placeholder"
  ];
  var UTILITY_CLASS_RE = /^(?:(?:sm|md|lg|xl|2xl|hover|focus|active|dark|group-hover):)?(?:p|px|py|pt|pr|pb|pl|m|mx|my|mt|mr|mb|ml|w|h|min-w|max-w|min-h|max-h|text|bg|border|rounded|flex|grid|col|row|gap|space|items|justify|self|place|overflow|z|top|right|bottom|left|inset|opacity|shadow|font|leading|tracking|transition|duration|ease|translate|scale|rotate|cursor|select|pointer-events|block|inline|hidden|relative|absolute|fixed|sticky|sr-only|truncate)(?:-|$)/;
  var HASH_CLASS_RE = /^(?:css|sc|svelte|astro|tw|jsx|emotion|styled)-[a-z0-9_-]{4,}$|^_[a-f0-9]{5,}$/i;

  function foldWs(text) {
    return String(text || "").replace(/\s+/g, " ").trim();
  }

  function truncate(text, max) {
    if (!text || text.length <= max) return text || "";
    return text.slice(0, Math.max(1, max - 1)) + "\u2026";
  }

  function isOverlayNode(node) {
    if (!node) return false;
    var cur = node;
    while (cur) {
      if (cur === overlayHost) return true;
      if (cur.nodeType === 1 && cur.tagName && cur.tagName.toLowerCase() === OVERLAY_TAG) {
        return true;
      }
      cur = cur.parentNode || (cur.host ? cur.host : null);
    }
    return false;
  }

  function getParentCrossingShadow(el) {
    if (!el) return null;
    if (el.parentElement) return el.parentElement;
    var root = el.getRootNode ? el.getRootNode() : null;
    if (root && root !== doc && root.host) return root.host;
    return null;
  }

  function isCleanId(id) {
    if (!id || id.length > 64) return false;
    if (/^:r[0-9a-z]+:$/i.test(id)) return false;
    if (/^[0-9a-f]{8}-[0-9a-f]{4}-/i.test(id)) return false;
    return /^[a-zA-Z_][a-zA-Z0-9_:-]*$/.test(id);
  }

  function cssEscapeIdent(value) {
    if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
      return CSS.escape(value);
    }
    return String(value).replace(/([^\w-])/g, "\\$1");
  }

  function semanticClasses(el) {
    if (!el || !el.classList) return [];
    var out = [];
    for (var i = 0; i < el.classList.length && out.length < 2; i++) {
      var cls = el.classList[i];
      if (!cls || cls.length > 40) continue;
      if (UTILITY_CLASS_RE.test(cls) || HASH_CLASS_RE.test(cls)) continue;
      if (!/^[a-zA-Z_-][a-zA-Z0-9_-]*$/.test(cls)) continue;
      out.push(cls);
    }
    return out;
  }

  function directText(el) {
    if (!el) return "";
    var parts = [];
    var child = el.firstChild;
    while (child) {
      if (child.nodeType === 3) {
        var t = foldWs(child.nodeValue);
        if (t) parts.push(t);
      }
      child = child.nextSibling;
    }
    return parts.join(" ");
  }

  function visibleText(el) {
    if (!el) return "";
    return foldWs(el.innerText || el.textContent || "");
  }

  function identifyElementLabel(el) {
    if (!el || el.nodeType !== 1) return "element";
    var tag = el.tagName.toLowerCase();
    var aria = foldWs(el.getAttribute("aria-label") || "");
    if (tag === "input" || tag === "textarea" || tag === "select") {
      var type = tag === "input" ? (el.getAttribute("type") || "text").toLowerCase() : "";
      var head = type ? tag + '[type="' + type + '"]' : tag;
      var hint = aria || foldWs(el.getAttribute("placeholder") || "") || foldWs(el.getAttribute("name") || "");
      return truncate(hint ? head + ' "' + truncate(hint, 32) + '"' : head, 80);
    }
    if (tag === "img") {
      var alt = aria || foldWs(el.getAttribute("alt") || "");
      return truncate(alt ? 'img "' + truncate(alt, 40) + '"' : "img", 80);
    }
    if (tag === "canvas") {
      var cr = el.getBoundingClientRect();
      return "canvas (" + Math.round(cr.width) + "\u00d7" + Math.round(cr.height) + ")";
    }
    if (tag === "svg") {
      var titleNode = el.querySelector ? el.querySelector("title") : null;
      var svgHint = aria || (titleNode ? foldWs(titleNode.textContent) : "") || foldWs(el.id || "");
      if (!svgHint) {
        var sc = semanticClasses(el);
        svgHint = sc.length ? sc[0] : "";
      }
      return truncate(svgHint ? "svg (" + truncate(svgHint, 36) + ")" : "svg", 80);
    }
    if (tag === "button" || tag === "a" || tag === "summary" || tag === "label" || /^h[1-6]$/.test(tag) || tag === "p" || tag === "li" || tag === "td" || tag === "th") {
      var text = aria || visibleText(el);
      if (text) return truncate(tag + ' "' + truncate(text, 36) + '"', 80);
    }
    if (isCleanId(el.id)) return truncate(tag + "#" + el.id, 80);
    var classes = semanticClasses(el);
    if (classes.length) return truncate(tag + "." + classes[0], 80);
    var dt = aria || directText(el);
    if (dt) return truncate(tag + ' "' + truncate(dt, 36) + '"', 80);
    return tag;
  }

  function selectorSegment(el) {
    var tag = el.tagName.toLowerCase();
    if (isCleanId(el.id)) {
      return { part: tag + "#" + cssEscapeIdent(el.id), anchor: true };
    }
    var testId = foldWs(el.getAttribute("data-testid") || "");
    if (testId && testId.length <= 48 && !/["\\]/.test(testId)) {
      return { part: tag + '[data-testid="' + testId + '"]', anchor: true };
    }
    var classes = semanticClasses(el);
    var base = classes.length ? tag + "." + classes.map(cssEscapeIdent).join(".") : tag;
    var parent = getParentCrossingShadow(el);
    if (parent && parent.children) {
      var sameTag = 0;
      var index = 0;
      for (var i = 0; i < parent.children.length; i++) {
        var sib = parent.children[i];
        if (sib.tagName === el.tagName) {
          sameTag++;
          if (sib === el) index = sameTag;
        }
      }
      if (sameTag > 1 && index > 0 && !classes.length) {
        base += ":nth-of-type(" + index + ")";
      } else if (sameTag > 1 && index > 0 && classes.length) {
        var sameClass = 0;
        for (var j = 0; j < parent.children.length; j++) {
          var s2 = parent.children[j];
          if (s2.tagName === el.tagName && s2.classList && s2.classList.contains(classes[0])) {
            sameClass++;
          }
        }
        if (sameClass > 1) {
          base += ":nth-of-type(" + index + ")";
        }
      }
    }
    return { part: base, anchor: false };
  }

  function buildSemanticSelector(el) {
    if (!el || el.nodeType !== 1) return "document";
    var parts = [];
    var cur = el;
    while (cur && cur.nodeType === 1 && parts.length < 4) {
      var tag = cur.tagName.toLowerCase();
      if (tag === "html" || (tag === "body" && parts.length > 0)) break;
      var seg = selectorSegment(cur);
      parts.unshift(seg.part);
      if (seg.anchor || tag === "body") break;
      cur = getParentCrossingShadow(cur);
    }
    return truncate(parts.join(" > ") || "document", 256);
  }

  function escapeAttrVal(val) {
    return String(val).replace(/&/g, "&amp;").replace(/"/g, "&quot;");
  }

  function buildInlineHtmlSnippet(el) {
    if (!el || el.nodeType !== 1) return "";
    var tag = el.tagName.toLowerCase();
    var attrs = [];
    for (var i = 0; i < PRIORITY_ATTRS.length; i++) {
      var name = PRIORITY_ATTRS[i];
      if (!el.hasAttribute(name)) continue;
      var raw = foldWs(el.getAttribute(name) || "");
      if (!raw) continue;
      if (name === "class") {
        var tokens = raw.split(" ").filter(Boolean).slice(0, 4);
        raw = tokens.join(" ");
        if (!raw) continue;
      } else if (name === "src" && /^data:/i.test(raw)) {
        raw = "data:...";
      } else if (name === "href" || name === "src") {
        raw = truncate(raw, 40);
      } else {
        raw = truncate(raw, 48);
      }
      attrs.push(name + '="' + escapeAttrVal(raw) + '"');
      if (attrs.length >= 5) break;
    }
    if (tag === "input" && el.hasAttribute("value")) {
      var inputType = (el.getAttribute("type") || "").toLowerCase();
      var val = inputType === "password" ? "***" : truncate(foldWs(el.getAttribute("value") || ""), 24);
      if (val) attrs.push('value="' + escapeAttrVal(val) + '"');
    }
    var open = "<" + tag + (attrs.length ? " " + attrs.join(" ") : "") + ">";
    var voidTags = { img: 1, input: 1, br: 1, hr: 1, meta: 1, link: 1 };
    if (voidTags[tag]) return truncate(open, 200);
    var childCount = el.children ? el.children.length : 0;
    var inner = "";
    if (childCount === 0) {
      inner = truncate(visibleText(el), 60);
    } else {
      var dt = directText(el);
      if (dt) {
        inner = truncate(dt, 44) + " \u2026";
      } else {
        var fullText = visibleText(el);
        inner = fullText && fullText.length <= 48
          ? fullText
          : "\u2026(" + childCount + (childCount === 1 ? " child)" : " children)");
      }
    }
    return truncate(open + inner + "</" + tag + ">", 200);
  }

  function viewportSize() {
    return {
      width: Math.max(1, Math.round(win.innerWidth || doc.documentElement.clientWidth || 1)),
      height: Math.max(1, Math.round(win.innerHeight || doc.documentElement.clientHeight || 1))
    };
  }

  function scrollOffset() {
    return {
      x: win.scrollX || doc.documentElement.scrollLeft || 0,
      y: win.scrollY || doc.documentElement.scrollTop || 0
    };
  }

  function overlayOrigin() {
    if (overlayHost && overlayHost.getBoundingClientRect) {
      var r = overlayHost.getBoundingClientRect();
      if (isFinite(r.left) && isFinite(r.top)) {
        return { x: r.left, y: r.top };
      }
    }
    var sc = scrollOffset();
    return { x: -sc.x, y: -sc.y };
  }

  function toOverlayPos(clientLeft, clientTop) {
    var o = overlayOrigin();
    return { left: clientLeft - o.x, top: clientTop - o.y };
  }

  function toDocRect(clientRect) {
    var pos = toOverlayPos(clientRect.left, clientRect.top);
    return {
      x: Math.round(pos.left),
      y: Math.round(pos.top),
      w: Math.max(1, Math.round(clientRect.width)),
      h: Math.max(1, Math.round(clientRect.height))
    };
  }

  function toAnchorRect(clientRect) {
    return {
      left: Math.round(clientRect.left),
      top: Math.round(clientRect.top),
      width: Math.max(1, Math.round(clientRect.width)),
      height: Math.max(1, Math.round(clientRect.height))
    };
  }

  function isElementVisible(el) {
    if (!el || el.nodeType !== 1 || isOverlayNode(el)) return false;
    var style = nativeGetComputedStyle(el);
    if (style && (style.display === "none" || style.visibility === "hidden" || style.opacity === "0")) {
      return false;
    }
    var r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }

  function pickElementAtPoint(clientX, clientY) {
    var stack = nativeElementsFromPoint(clientX, clientY);
    for (var i = 0; i < stack.length; i++) {
      var el = stack[i];
      if (!el || el.nodeType !== 1 || isOverlayNode(el)) continue;
      var tag = el.tagName.toLowerCase();
      if (tag === "html" || tag === "body") continue;
      return el;
    }
    return null;
  }

  function isMeaningfulAreaLeaf(el, vp) {
    if (!el || el.nodeType !== 1 || isOverlayNode(el)) return false;
    var tag = el.tagName;
    if (tag === "HTML" || tag === "BODY" || tag === "SCRIPT" || tag === "STYLE") return false;
    if (!isElementVisible(el)) return false;
    var r = el.getBoundingClientRect();
    if (r.width < 8 || r.height < 8) return false;
    if (r.width > vp.width * 0.8 && r.height > vp.height * 0.5) return false;
    if (SEMANTIC_TAGS[tag]) return true;
    if (tag === "DIV" || tag === "SPAN") {
      var hasDirect = directText(el).length > 0;
      var role = el.getAttribute("role");
      var interactive = role === "button" || role === "link" || el.hasAttribute("tabindex");
      if ((hasDirect || interactive) && !(el.querySelector && el.querySelector("button, a, input, p, h1, h2, h3, h4, h5, h6, li, img, svg, canvas"))) {
        return true;
      }
    }
    return false;
  }

  function findNearestCommonContainer(elements, fallbackPoint) {
    if (!elements || !elements.length) {
      if (fallbackPoint) {
        var stack = nativeElementsFromPoint(fallbackPoint.x, fallbackPoint.y);
        for (var k = 0; k < stack.length; k++) {
          var cand = stack[k];
          if (!cand || cand.nodeType !== 1 || isOverlayNode(cand)) continue;
          var t = cand.tagName;
          if (t === "HTML" || t === "BODY") continue;
          if (CONTAINER_TAGS[t] || cand.id || semanticClasses(cand).length) {
            return buildSemanticSelector(cand);
          }
        }
      }
      return undefined;
    }
    var chain = [];
    var cur = elements.length === 1 ? getParentCrossingShadow(elements[0]) : elements[0];
    while (cur && cur.nodeType === 1) {
      var tag = cur.tagName.toLowerCase();
      if (tag === "html") break;
      chain.push(cur);
      if (tag === "body") break;
      cur = getParentCrossingShadow(cur);
    }
    for (var i = 0; i < chain.length; i++) {
      var ancestor = chain[i];
      var allInside = true;
      for (var j = 0; j < elements.length; j++) {
        if (ancestor !== elements[j] && !ancestor.contains(elements[j])) {
          allInside = false;
          break;
        }
      }
      if (allInside) {
        var atag = ancestor.tagName.toLowerCase();
        if (atag === "body" && elements.length > 1) return "body";
        if (atag !== "body") return buildSemanticSelector(ancestor);
      }
    }
    return undefined;
  }

  function collectAreaMatches(left, top, right, bottom) {
    var vp = viewportSize();
    var seen = [];
    var seenSet = typeof Set !== "undefined" ? new Set() : null;
    function addCandidate(el) {
      if (!el || el.nodeType !== 1) return;
      if (seenSet) {
        if (seenSet.has(el)) return;
        seenSet.add(el);
      } else if (seen.indexOf(el) >= 0) {
        return;
      }
      seen.push(el);
    }

    var midX = (left + right) / 2;
    var midY = (top + bottom) / 2;
    var samplePoints = [
      [left, top], [right, top], [left, bottom], [right, bottom],
      [midX, midY], [midX, top], [midX, bottom], [left, midY], [right, midY]
    ];
    for (var p = 0; p < samplePoints.length; p++) {
      var hits = nativeElementsFromPoint(samplePoints[p][0], samplePoints[p][1]);
      for (var h = 0; h < hits.length; h++) addCandidate(hits[h]);
    }
    var queried = nativeQuerySelectorAll(
      "button, a, input, select, textarea, img, svg, canvas, p, h1, h2, h3, h4, h5, h6, li, label, td, th, div, span"
    );
    for (var q = 0; q < queried.length; q++) addCandidate(queried[q]);

    var matched = [];
    for (var i = 0; i < seen.length; i++) {
      var el = seen[i];
      if (!isMeaningfulAreaLeaf(el, vp)) continue;
      var r = el.getBoundingClientRect();
      if (r.left < right && r.right > left && r.top < bottom && r.bottom > top) {
        matched.push({ el: el, rect: r });
      }
    }

    // Ancestor deduplication: keep the most specific semantic leaves.
    var leaves = matched.filter(function (item) {
      for (var j = 0; j < matched.length; j++) {
        var other = matched[j].el;
        if (other !== item.el && item.el.contains(other)) return false;
      }
      return true;
    });

    leaves.sort(function (a, b) {
      if (Math.abs(a.rect.top - b.rect.top) > 8) return a.rect.top - b.rect.top;
      return a.rect.left - b.rect.left;
    });

    var container = findNearestCommonContainer(
      leaves.map(function (l) { return l.el; }),
      { x: midX, y: midY }
    );
    return { leaves: leaves, container: container };
  }

  function collectTextNodes(root) {
    var nodes = [];
    if (!nativeCreateTreeWalker || !root) return nodes;
    var walker = nativeCreateTreeWalker(root, 4 /* NodeFilter.SHOW_TEXT */, {
      acceptNode: function (node) {
        if (!node.nodeValue || !node.nodeValue.trim()) return 2 /* FILTER_REJECT */;
        var p = node.parentNode;
        if (!p || isOverlayNode(p)) return 2;
        var tag = p.tagName ? p.tagName.toUpperCase() : "";
        if (tag === "SCRIPT" || tag === "STYLE" || tag === "NOSCRIPT") return 2;
        return 1 /* FILTER_ACCEPT */;
      }
    });
    var cur;
    while ((cur = walker.nextNode())) nodes.push(cur);
    return nodes;
  }

  function buildTextStream(root) {
    var nodes = collectTextNodes(root);
    var chunks = [];
    var full = "";
    for (var i = 0; i < nodes.length; i++) {
      var raw = nodes[i].nodeValue || "";
      var start = full.length;
      full += raw;
      chunks.push({ node: nodes[i], start: start, end: full.length });
    }
    return { full: full, chunks: chunks };
  }

  function extractTextContext(range) {
    if (!doc.body) return { prefix: undefined, suffix: undefined };
    var stream = buildTextStream(doc.body);
    var startOffset = -1;
    var endOffset = -1;
    for (var i = 0; i < stream.chunks.length; i++) {
      var c = stream.chunks[i];
      if (c.node === range.startContainer) startOffset = c.start + range.startOffset;
      if (c.node === range.endContainer) endOffset = c.start + range.endOffset;
    }
    if (startOffset < 0 || endOffset < 0 || endOffset < startOffset) {
      return { prefix: undefined, suffix: undefined };
    }
    var rawPrefix = stream.full.slice(Math.max(0, startOffset - 48), startOffset);
    var rawSuffix = stream.full.slice(endOffset, Math.min(stream.full.length, endOffset + 48));
    var prefix = foldWs(rawPrefix);
    var suffix = foldWs(rawSuffix);
    if (prefix.length > 32) prefix = prefix.slice(prefix.length - 32);
    if (suffix.length > 32) suffix = suffix.slice(0, 32);
    return {
      prefix: prefix || undefined,
      suffix: suffix || undefined
    };
  }

  function normalizeWithMap(raw) {
    var norm = "";
    var map = [];
    var inWs = true;
    for (var i = 0; i < raw.length; i++) {
      var ch = raw.charAt(i);
      if (/\s/.test(ch)) {
        if (!inWs) {
          norm += " ";
          map.push(i);
          inWs = true;
        }
      } else {
        norm += ch;
        map.push(i);
        inWs = false;
      }
    }
    if (norm.endsWith(" ")) {
      norm = norm.slice(0, -1);
      map.pop();
    }
    return { norm: norm, map: map };
  }

  function relocateTextQuote(selector, quote, prefix, suffix) {
    if (!quote || !nativeCreateRange || !doc.body) return null;
    var roots = [];
    if (selector && selector !== "document") {
      try {
        var el = nativeQuerySelector(selector);
        if (el && !isOverlayNode(el)) roots.push(el);
      } catch (_) {}
    }
    roots.push(doc.body);

    var targetQuote = foldWs(quote);
    var targetPrefix = foldWs(prefix || "");
    var targetSuffix = foldWs(suffix || "");

    for (var rIdx = 0; rIdx < roots.length; rIdx++) {
      var stream = buildTextStream(roots[rIdx]);
      if (!stream.full) continue;
      var mapped = normalizeWithMap(stream.full);
      var idx = -1;
      var bestIdx = -1;
      var bestScore = -1;
      var searchFrom = 0;
      while ((idx = mapped.norm.indexOf(targetQuote, searchFrom)) >= 0) {
        var score = 0;
        if (targetPrefix) {
          var before = mapped.norm.slice(Math.max(0, idx - targetPrefix.length - 4), idx);
          if (before.indexOf(targetPrefix) >= 0) score += 2;
        }
        if (targetSuffix) {
          var after = mapped.norm.slice(idx + targetQuote.length, idx + targetQuote.length + targetSuffix.length + 4);
          if (after.indexOf(targetSuffix) >= 0) score += 2;
        }
        if (score > bestScore) {
          bestScore = score;
          bestIdx = idx;
          if (score === 4) break;
        }
        searchFrom = idx + 1;
      }
      if (bestIdx >= 0) {
        var rawStart = mapped.map[bestIdx];
        var rawEnd = mapped.map[bestIdx + targetQuote.length - 1] + 1;
        var range = nativeCreateRange();
        var setStart = false;
        var setEnd = false;
        for (var cIdx = 0; cIdx < stream.chunks.length; cIdx++) {
          var chunk = stream.chunks[cIdx];
          if (!setStart && rawStart >= chunk.start && rawStart <= chunk.end) {
            range.setStart(chunk.node, rawStart - chunk.start);
            setStart = true;
          }
          if (!setEnd && rawEnd >= chunk.start && rawEnd <= chunk.end) {
            range.setEnd(chunk.node, rawEnd - chunk.start);
            setEnd = true;
            break;
          }
        }
        if (setStart && setEnd) return range;
      }
    }
    return null;
  }

  function ensureStyle() {
    var hostHead = doc.head || doc.documentElement;
    if (!hostHead) return;
    if (styleEl && styleEl.parentNode) return;
    styleEl = doc.createElement("style");
    styleEl.setAttribute(STYLE_ATTR, "1");
    styleEl.textContent = [
      ':root { --ah-ann: #af52de; }',
      ':root[data-theme="dark"] { --ah-ann: #bf5af2; }',
      'html[' + TOOL_ATTR + '="text"], html[' + TOOL_ATTR + '="text"] *, html[' + TOOL_ATTR + '="text"] *::before, html[' + TOOL_ATTR + '="text"] *::after {',
      '  user-select: text !important; -webkit-user-select: text !important; -webkit-touch-callout: default !important;',
      '}',
      IS_IOS
        ? 'html[' + TOOL_ATTR + '="element"] * { cursor: pointer !important; -webkit-tap-highlight-color: transparent !important; }'
        : 'html[' + TOOL_ATTR + '="element"] * { cursor: crosshair !important; }',
      'html[' + TOOL_ATTR + '="area"], html[' + TOOL_ATTR + '="area"] * {',
      '  user-select: none !important; -webkit-user-select: none !important; -webkit-touch-callout: none !important; touch-action: none !important; cursor: crosshair !important;',
      '}',
      '::highlight(ah-html-text) { background-color: rgba(175, 82, 222, 0.22); }',
      '::highlight(ah-html-text-active) { background-color: rgba(175, 82, 222, 0.40); }'
    ].join("\n");
    hostHead.appendChild(styleEl);
  }

  function ensureOverlay() {
    if (overlayHost && overlayHost.parentNode) return true;
    var root = doc.documentElement;
    if (!root) return false;
    overlayHost = doc.createElement(OVERLAY_TAG);
    overlayHost.setAttribute("aria-hidden", "true");
    overlayHost.style.cssText = "position:absolute;top:0;left:0;width:0;height:0;overflow:visible;pointer-events:none;z-index:2147483647;";
    if (nativeAttachShadow) {
      shadow = nativeAttachShadow.call(overlayHost, { mode: "closed" });
    } else {
      shadow = overlayHost;
    }
    var css = doc.createElement("style");
    css.textContent = [
      ":host{all:initial;position:absolute;top:0;left:0;width:0;height:0;overflow:visible;pointer-events:none;z-index:2147483647;--ann:var(--ah-ann,#af52de);}",
      ".layer{position:absolute;top:0;left:0;width:0;height:0;pointer-events:none;overflow:visible;}",
      ".hover-box{position:absolute;display:none;box-sizing:border-box;border:1.5px solid var(--ann);background:rgba(175,82,222,0.10);border-radius:4px;box-shadow:0 0 0 1px rgba(255,255,255,0.85);pointer-events:none;}",
      ".hover-label{position:absolute;display:none;max-width:260px;padding:2px 7px;border-radius:5px;background:rgba(24,24,27,0.92);color:#fff;font:600 11px/1.4 -apple-system,BlinkMacSystemFont,'SF Pro Text',sans-serif;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;box-shadow:0 2px 8px rgba(0,0,0,0.22);pointer-events:none;}",
      ".drag-box{position:absolute;display:none;box-sizing:border-box;border:1.5px dashed var(--ann);background:rgba(175,82,222,0.12);border-radius:4px;box-shadow:0 0 0 1px rgba(255,255,255,0.75);pointer-events:none;}",
      ".drag-count{position:absolute;display:none;padding:2px 7px;border-radius:999px;background:var(--ann);color:#fff;font:600 11px/1.3 -apple-system,BlinkMacSystemFont,sans-serif;box-shadow:0 2px 6px rgba(0,0,0,0.24);pointer-events:none;}",
      ".drag-leaf{position:absolute;box-sizing:border-box;border:1px solid rgba(175,82,222,0.58);background:rgba(175,82,222,0.08);border-radius:3px;pointer-events:none;}",
      ".text-rect{position:absolute;background:rgba(175,82,222,0.22);border-radius:2px;pointer-events:none;}",
      ".text-rect.is-active{background:rgba(175,82,222,0.40);}",
      ".mark-box{position:absolute;box-sizing:border-box;border:1.5px solid var(--ann);background:rgba(175,82,222,0.08);border-radius:4px;box-shadow:0 0 0 1px rgba(255,255,255,0.85);pointer-events:none;transition:box-shadow 140ms ease;}",
      ".mark-box.is-area{border-style:dashed;background:rgba(175,82,222,0.07);}",
      ".mark-box.is-draft{border-style:dashed;background:rgba(175,82,222,0.16);}",
      ".mark-box.is-active{border-width:2px;background:rgba(175,82,222,0.16);box-shadow:0 0 0 2px rgba(255,255,255,0.95),0 0 0 4px rgba(175,82,222,0.38);}",
      ".mark-box.is-pulse{animation:ah-pulse 1.1s ease-out 1;}",
      "@keyframes ah-pulse{0%{box-shadow:0 0 0 2px #fff,0 0 0 10px rgba(175,82,222,0.55);}100%{box-shadow:0 0 0 1px rgba(255,255,255,0.85),0 0 0 0 rgba(175,82,222,0);}}",
      ".badge{position:absolute;display:flex;align-items:center;justify-content:center;min-width:" + (IS_TOUCH ? "24px" : "20px") + ";height:" + (IS_TOUCH ? "24px" : "20px") + ";padding:0 5px;box-sizing:border-box;border-radius:999px;border:1.5px solid #fff;background:var(--ann);color:#fff;font:700 11px/1 -apple-system,BlinkMacSystemFont,sans-serif;box-shadow:0 2px 6px rgba(0,0,0,0.28);pointer-events:auto;cursor:pointer;transform:translate(-50%,-50%);-webkit-tap-highlight-color:transparent;}",
      ".badge::after{content:'';position:absolute;inset:-10px;}",
      ".badge.is-active{transform:translate(-50%,-50%) scale(1.14);box-shadow:0 0 0 3px rgba(175,82,222,0.38),0 2px 8px rgba(0,0,0,0.32);}"
    ].join("");
    shadow.appendChild(css);

    textRectLayer = doc.createElement("div");
    textRectLayer.className = "layer";
    dragLeavesLayer = doc.createElement("div");
    dragLeavesLayer.className = "layer";
    marksLayer = doc.createElement("div");
    marksLayer.className = "layer";

    hoverBox = doc.createElement("div");
    hoverBox.className = "hover-box";
    hoverLabel = doc.createElement("div");
    hoverLabel.className = "hover-label";
    dragBox = doc.createElement("div");
    dragBox.className = "drag-box";
    dragCount = doc.createElement("div");
    dragCount.className = "drag-count";

    shadow.appendChild(textRectLayer);
    shadow.appendChild(dragLeavesLayer);
    shadow.appendChild(marksLayer);
    shadow.appendChild(hoverBox);
    shadow.appendChild(hoverLabel);
    shadow.appendChild(dragBox);
    shadow.appendChild(dragCount);

    root.appendChild(overlayHost);
    return true;
  }

  function hideHover() {
    if (hoverBox) hoverBox.style.display = "none";
    if (hoverLabel) hoverLabel.style.display = "none";
  }

  function hideDrag() {
    if (dragBox) dragBox.style.display = "none";
    if (dragCount) dragCount.style.display = "none";
    if (dragLeavesLayer) dragLeavesLayer.innerHTML = "";
  }

  function docRectToClient(rect) {
    var o = overlayOrigin();
    return {
      left: rect.x + o.x,
      top: rect.y + o.y,
      width: rect.w,
      height: rect.h
    };
  }

  function resolveEntryClientRect(entry) {
    if (entry.kind === "element" && entry.selector) {
      try {
        var el = nativeQuerySelector(entry.selector);
        if (el && isElementVisible(el)) {
          var r = el.getBoundingClientRect();
          if (r.width > 0 && r.height > 0) {
            return { left: r.left, top: r.top, width: r.width, height: r.height, range: null, element: el };
          }
        }
      } catch (_) {}
    }
    if (entry.kind === "text") {
      var range = relocateTextQuote(entry.selector, entry.quote, entry.prefix, entry.suffix);
      if (range) {
        var rRect = range.getBoundingClientRect();
        if (rRect.width > 0 || rRect.height > 0) {
          return { left: rRect.left, top: rRect.top, width: rRect.width, height: rRect.height, range: range, element: null };
        }
      }
    }
    if (entry.bbox) {
      var c = docRectToClient(entry.bbox);
      return { left: c.left, top: c.top, width: c.width, height: c.height, range: null, element: null };
    }
    return null;
  }

  function renderMarks() {
    rafScheduled = false;
    if (!ensureOverlay()) return;
    marksLayer.innerHTML = "";
    textRectLayer.innerHTML = "";

    var useCssHighlight = typeof CSS !== "undefined" && CSS.highlights && typeof Highlight !== "undefined";
    var normalRanges = [];
    var activeRanges = [];

    function appendBox(rect, cls) {
      var pos = toOverlayPos(rect.left, rect.top);
      var box = doc.createElement("div");
      box.className = "mark-box " + cls;
      box.style.left = pos.left + "px";
      box.style.top = pos.top + "px";
      box.style.width = Math.max(2, rect.width) + "px";
      box.style.height = Math.max(2, rect.height) + "px";
      marksLayer.appendChild(box);
    }

    for (var i = 0; i < entries.length; i++) {
      var entry = entries[i];
      var resolved = resolveEntryClientRect(entry);
      if (!resolved) continue;
      var isActive = activeId !== null && entry.id === activeId;
      var isPulse = pulseId !== null && entry.id === pulseId;

      if (entry.kind === "text" && resolved.range) {
        if (useCssHighlight) {
          if (isActive) activeRanges.push(resolved.range);
          else normalRanges.push(resolved.range);
        } else {
          var rects = resolved.range.getClientRects ? resolved.range.getClientRects() : [];
          for (var j = 0; j < rects.length; j++) {
            var rr = rects[j];
            if (rr.width <= 0 || rr.height <= 0) continue;
            var rpos = toOverlayPos(rr.left, rr.top);
            var tr = doc.createElement("div");
            tr.className = "text-rect" + (isActive ? " is-active" : "");
            tr.style.left = rpos.left + "px";
            tr.style.top = rpos.top + "px";
            tr.style.width = rr.width + "px";
            tr.style.height = rr.height + "px";
            textRectLayer.appendChild(tr);
          }
        }
      } else {
        var boxCls = (entry.kind === "area" ? "is-area" : "") +
          (isActive ? " is-active" : "") +
          (isPulse ? " is-pulse" : "");
        appendBox(resolved, boxCls);
      }

      var badge = doc.createElement("button");
      badge.type = "button";
      badge.className = "badge" + (isActive ? " is-active" : "");
      badge.textContent = String(entry.number || (i + 1));
      var bpos = toOverlayPos(
        entry.kind === "text" ? (resolved.left + resolved.width) : resolved.left,
        resolved.top
      );
      var docW = Math.max(viewportSize().width, doc.documentElement ? doc.documentElement.scrollWidth : 0);
      badge.style.left = Math.max(12, Math.min(docW - 12, bpos.left)) + "px";
      badge.style.top = Math.max(12, bpos.top) + "px";
      (function (capturedEntry) {
        var badgeTouch = null;
        var lastBadgeTouchAt = 0;
        function emitBadgeClick() {
          var fresh = resolveEntryClientRect(capturedEntry);
          post({
            type: "ah-html-badge-click",
            nonce: NONCE,
            id: capturedEntry.id,
            anchorRect: toAnchorRect(fresh || { left: 20, top: 20, width: 20, height: 20 })
          });
        }
        badge.addEventListener("touchstart", function (ev) {
          ev.stopPropagation();
          if (ev.touches && ev.touches.length === 1) {
            var bt = ev.touches[0];
            badgeTouch = { x: bt.clientX, y: bt.clientY, time: Date.now(), moved: false };
          } else {
            badgeTouch = null;
          }
        }, { passive: true });
        badge.addEventListener("touchmove", function (ev) {
          if (!badgeTouch) return;
          if (!ev.touches || ev.touches.length !== 1) {
            badgeTouch.moved = true;
            return;
          }
          var mt = ev.touches[0];
          if (Math.abs(mt.clientX - badgeTouch.x) > 12 || Math.abs(mt.clientY - badgeTouch.y) > 12) {
            badgeTouch.moved = true;
          }
        }, { passive: true });
        badge.addEventListener("touchend", function (ev) {
          if (!badgeTouch) return;
          var started = badgeTouch;
          badgeTouch = null;
          if (!started.moved && (Date.now() - started.time) < 500) {
            ev.preventDefault();
            ev.stopPropagation();
            lastBadgeTouchAt = Date.now();
            emitBadgeClick();
          }
        }, { passive: false });
        badge.addEventListener("click", function (ev) {
          ev.preventDefault();
          ev.stopPropagation();
          if (Date.now() - lastBadgeTouchAt < 600) return;
          emitBadgeClick();
        });
      })(entry);
      marksLayer.appendChild(badge);
    }

    if (draftHighlight && draftHighlight.bbox) {
      var dc = docRectToClient(draftHighlight.bbox);
      appendBox(dc, "is-draft" + (draftHighlight.kind === "area" ? " is-area" : ""));
    }

    if (useCssHighlight) {
      try {
        if (normalRanges.length) {
          var h1 = new Highlight();
          for (var n1 = 0; n1 < normalRanges.length; n1++) h1.add(normalRanges[n1]);
          CSS.highlights.set("ah-html-text", h1);
        } else {
          CSS.highlights.delete("ah-html-text");
        }
        if (activeRanges.length) {
          var h2 = new Highlight();
          for (var n2 = 0; n2 < activeRanges.length; n2++) h2.add(activeRanges[n2]);
          CSS.highlights.set("ah-html-text-active", h2);
        } else {
          CSS.highlights.delete("ah-html-text-active");
        }
      } catch (_) {}
    }
  }

  function scheduleRender() {
    if (rafScheduled) return;
    rafScheduled = true;
    nativeRAF(renderMarks);
  }

  function setTool(tool, readonly) {
    var prevTool = currentTool;
    currentTool = readonly ? "browse" : (tool || "browse");
    isReadonly = !!readonly;
    ensureStyle();
    if (doc.documentElement) {
      if (currentTool === "browse") {
        doc.documentElement.removeAttribute(TOOL_ATTR);
      } else {
        doc.documentElement.setAttribute(TOOL_ATTR, currentTool);
      }
    }
    if (IS_IOS && prevTool === "text" && currentTool !== "text") {
      try {
        var sel = nativeGetSelection();
        if (sel && !sel.isCollapsed) sel.removeAllRanges();
      } catch (_) {}
    }
    hideHover();
    hideDrag();
    dragActive = false;
    dragStart = null;
    dragCurrent = null;
    elementTouch = null;
    reportSelectionState();
  }

  function focusAnnotation(id) {
    for (var i = 0; i < entries.length; i++) {
      if (entries[i].id !== id) continue;
      var entry = entries[i];
      var resolved = resolveEntryClientRect(entry);
      if (resolved && resolved.element && typeof resolved.element.scrollIntoView === "function") {
        resolved.element.scrollIntoView({ behavior: "smooth", block: "center", inline: "nearest" });
      } else if (entry.bbox) {
        var vp = viewportSize();
        win.scrollTo({
          top: Math.max(0, entry.bbox.y - Math.round(vp.height * 0.35)),
          behavior: "smooth"
        });
      }
      pulseId = id;
      if (pulseTimer) win.clearTimeout(pulseTimer);
      pulseTimer = win.setTimeout(function () {
        pulseId = null;
        scheduleRender();
      }, 1200);
      scheduleRender();
      win.setTimeout(function () {
        var updated = resolveEntryClientRect(entry);
        if (updated) {
          post({
            type: "ah-html-badge-click",
            nonce: NONCE,
            id: entry.id,
            anchorRect: toAnchorRect(updated)
          });
        }
      }, 220);
      return;
    }
  }

  function selectedText() {
    if (isReadonly || (currentTool !== "browse" && currentTool !== "text")) return null;
    var sel = nativeGetSelection();
    if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return null;
    var range = sel.getRangeAt(0);
    var container = range.commonAncestorContainer;
    var el = container.nodeType === 1 ? container : container.parentElement;
    if (isOverlayNode(container) || isEditing(el) || isEditing(doc.activeElement)) return null;
    var quote = foldWs(sel.toString());
    return quote ? { selection: sel, range: range, element: el, quote: quote } : null;
  }

  function isEditing(el) {
    return el && (el.isContentEditable || el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT");
  }

  // Report geometry only. Copy and adjusting the selection must never open an editor.
  function reportSelectionState() {
    var text = !selecting && (IS_IOS || currentTool === "browse") && selectedText();
    if (!text && !lastReportedHasSelection) return;
    if (IS_IOS && !!text === lastReportedHasSelection) return;
    lastReportedHasSelection = !!text;
    post({
      type: "ah-html-selection-state",
      nonce: NONCE,
      hasSelection: !!text,
      anchorRect: text && !IS_IOS ? toAnchorRect(text.range.getBoundingClientRect()) : null
    });
  }

  function emitTextSelectionIfAny(clearAfter) {
    var text = selectedText();
    if (!text) return false;
    var rect = text.range.getBoundingClientRect();
    if (rect.width <= 0 && rect.height <= 0) return false;
    var ctx = extractTextContext(text.range);
    post({
      type: "ah-html-pick-text",
      nonce: NONCE,
      quote: text.quote,
      prefix: ctx.prefix,
      suffix: ctx.suffix,
      label: text.element ? identifyElementLabel(text.element) : "text",
      selector: text.element ? buildSemanticSelector(text.element) : "document",
      bbox: toDocRect(rect),
      anchorRect: toAnchorRect(rect),
      viewport: viewportSize()
    });
    if (clearAfter) {
      text.selection.removeAllRanges();
      reportSelectionState();
    }
    return true;
  }

  // The expanded viewer may wrap the same text at a different width. Keep the original
  // quote and context even when an interactive page has changed since it was selected.
  function openInlineText(pick) {
    var range = relocateTextQuote(pick.selector, pick.quote, pick.prefix, pick.suffix);
    var rect = range && range.getBoundingClientRect();
    if (rect && rect.height > 0) {
      if (!IS_IOS && (rect.top < 0 || rect.bottom > win.innerHeight)) {
        win.scrollBy(0, rect.top - win.innerHeight / 3);
        rect = range.getBoundingClientRect();
      }
      pick.bbox = toDocRect(rect);
      pick.anchorRect = toAnchorRect(rect);
      pick.viewport = viewportSize();
    }
    pick.type = "ah-html-pick-text";
    pick.nonce = NONCE;
    post(pick);
  }

  function pickAndEmitElement(clientX, clientY) {
    var el = pickElementAtPoint(clientX, clientY);
    if (!el) return false;
    hideHover();
    var rect = el.getBoundingClientRect();
    post({
      type: "ah-html-pick-element",
      nonce: NONCE,
      label: identifyElementLabel(el),
      selector: buildSemanticSelector(el),
      htmlSnippet: buildInlineHtmlSnippet(el),
      bbox: toDocRect(rect),
      anchorRect: toAnchorRect(rect),
      viewport: viewportSize()
    });
    return true;
  }

  var selecting = false;
  doc.addEventListener("selectionchange", reportSelectionState);
  if (!IS_IOS) {
    doc.addEventListener("mousedown", function () {
      selecting = true;
      reportSelectionState();
    }, true);
    doc.addEventListener("mouseup", function () {
      selecting = false;
      reportSelectionState();
    }, true);
    win.addEventListener("blur", function () {
      selecting = false;
      if (lastReportedHasSelection) {
        lastReportedHasSelection = false;
        post({ type: "ah-html-selection-state", nonce: NONCE, hasSelection: false });
      }
    });
    win.addEventListener("scroll", reportSelectionState, { passive: true, capture: true });
    win.addEventListener("resize", reportSelectionState);
  }
  win.addEventListener("message", function (event) {
    if (event.source !== win.parent && event.source !== win) return;
    handleHostCommand(event.data);
  });
  // Inline cards only offer text capture. They have no overlay, tool gestures or badges.
  if (config.selectionOnly) return;

  // Capture-phase event handlers registered before author scripts.
  doc.addEventListener("selectstart", function (event) {
    if (currentTool === "text" && !isReadonly) {
      // Stop author scripts from blocking text selection while allowing browser default selection.
      event.stopImmediatePropagation();
    }
  }, true);

  doc.addEventListener("copy", function (event) {
    if (currentTool === "text" && !isReadonly) {
      event.stopImmediatePropagation();
    }
  }, true);

  doc.addEventListener("mousemove", function (event) {
    if (isReadonly) return;
    if (currentTool === "element") {
      if (!ensureOverlay()) return;
      var el = pickElementAtPoint(event.clientX, event.clientY);
      if (!el) {
        hideHover();
        return;
      }
      var r = el.getBoundingClientRect();
      var hpos = toOverlayPos(r.left, r.top);
      hoverBox.style.display = "block";
      hoverBox.style.left = hpos.left + "px";
      hoverBox.style.top = hpos.top + "px";
      hoverBox.style.width = r.width + "px";
      hoverBox.style.height = r.height + "px";
      hoverLabel.style.display = "block";
      hoverLabel.textContent = identifyElementLabel(el) + " \u00b7 " + Math.round(r.width) + "\u00d7" + Math.round(r.height);
      var labelTop = r.top >= 26 ? (r.top - 24) : (r.bottom + 6);
      var lpos = toOverlayPos(Math.max(6, Math.min(viewportSize().width - 200, r.left)), Math.max(6, labelTop));
      hoverLabel.style.left = lpos.left + "px";
      hoverLabel.style.top = lpos.top + "px";
      return;
    }
    if (currentTool === "area" && dragActive && dragStart) {
      updateAreaDrag(event.clientX, event.clientY);
    }
  }, true);

  function startAreaDrag(x, y) {
    dragActive = true;
    dragStart = { x: x, y: y };
    dragCurrent = { x: x, y: y };
    ensureOverlay();
  }

  function updateAreaDrag(x, y) {
    if (!dragActive || !dragStart) return;
    dragCurrent = { x: x, y: y };
    var left = Math.min(dragStart.x, x);
    var top = Math.min(dragStart.y, y);
    var right = Math.max(dragStart.x, x);
    var bottom = Math.max(dragStart.y, y);
    var w = right - left;
    var h = bottom - top;
    if (w < 6 && h < 6) {
      hideDrag();
      return;
    }
    var dpos = toOverlayPos(left, top);
    dragBox.style.display = "block";
    dragBox.style.left = dpos.left + "px";
    dragBox.style.top = dpos.top + "px";
    dragBox.style.width = w + "px";
    dragBox.style.height = h + "px";

    var now = Date.now();
    if (now - lastAreaSampleAt < 45) return;
    lastAreaSampleAt = now;
    var res = collectAreaMatches(left, top, right, bottom);
    dragLeavesLayer.innerHTML = "";
    for (var i = 0; i < res.leaves.length && i < 12; i++) {
      var lr = res.leaves[i].rect;
      var lp = toOverlayPos(lr.left, lr.top);
      var hl = doc.createElement("div");
      hl.className = "drag-leaf";
      hl.style.left = lp.left + "px";
      hl.style.top = lp.top + "px";
      hl.style.width = lr.width + "px";
      hl.style.height = lr.height + "px";
      dragLeavesLayer.appendChild(hl);
    }
    dragCount.style.display = "block";
    dragCount.textContent = res.leaves.length > 0
      ? res.leaves.length + (res.leaves.length === 1 ? " element" : " elements")
      : "Empty area";
    var cpos = toOverlayPos(Math.min(viewportSize().width - 96, right + 6), Math.max(6, bottom + 6));
    dragCount.style.left = cpos.left + "px";
    dragCount.style.top = cpos.top + "px";
  }

  function finishAreaDrag(x, y) {
    if (!dragActive || !dragStart) return;
    var left = Math.min(dragStart.x, x);
    var top = Math.min(dragStart.y, y);
    var right = Math.max(dragStart.x, x);
    var bottom = Math.max(dragStart.y, y);
    dragActive = false;
    dragStart = null;
    dragCurrent = null;
    hideDrag();

    var w = right - left;
    var h = bottom - top;
    if (w < 12 || h < 12) return;
    var res = collectAreaMatches(left, top, right, bottom);
    var clientRect = { left: left, top: top, width: w, height: h };
    post({
      type: "ah-html-pick-area",
      nonce: NONCE,
      bbox: toDocRect(clientRect),
      container: res.container,
      elements: res.leaves.slice(0, 5).map(function (item) {
        return {
          label: identifyElementLabel(item.el),
          selector: buildSemanticSelector(item.el)
        };
      }),
      totalElements: res.leaves.length,
      anchorRect: toAnchorRect(clientRect),
      viewport: viewportSize()
    });
  }

  doc.addEventListener("mousedown", function (event) {
    if (isReadonly || isOverlayNode(event.target)) return;
    if (currentTool === "text") {
      event.stopImmediatePropagation();
      return;
    }
    if (currentTool === "area") {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      startAreaDrag(event.clientX, event.clientY);
    }
  }, true);

  doc.addEventListener("mouseup", function (event) {
    if (isReadonly || isOverlayNode(event.target)) return;
    if (currentTool === "area" && dragActive) {
      event.preventDefault();
      event.stopImmediatePropagation();
      finishAreaDrag(event.clientX, event.clientY);
      return;
    }
    if (currentTool === "text" && !IS_IOS) {
      win.setTimeout(function () {
        if (currentTool !== "text" || emitTextSelectionIfAny()) return;
        // Layer 3 fallback: detect clicks on non-selectable elements or unselectable buttons.
        var el = pickElementAtPoint(event.clientX, event.clientY);
        if (!el) return;
        var tag = el.tagName.toLowerCase();
        if (tag === "canvas" || tag === "img" || (tag === "svg" && !el.querySelector("text"))) {
          post({ type: "ah-html-hint", nonce: NONCE, code: "non_selectable_canvas" });
          return;
        }
        var interactive = el.closest ? el.closest("button, a, label") : null;
        if (interactive) {
          var text = visibleText(interactive);
          if (text) {
            var r = interactive.getBoundingClientRect();
            post({
              type: "ah-html-hint",
              nonce: NONCE,
              code: "button_text_fallback",
              fallbackPayload: {
                quote: text,
                label: identifyElementLabel(interactive),
                selector: buildSemanticSelector(interactive),
                bbox: toDocRect(r),
                anchorRect: toAnchorRect(r),
                viewport: viewportSize()
              }
            });
          }
        }
      }, 10);
    }
  }, true);

  // Touch support on iOS: marquee drag for "area" tool and direct tap picking for "element" tool
  // (Mobile WebKit does not dispatch synthetic `click` on non-interactive elements like div/p/h3/svg).
  doc.addEventListener("touchstart", function (event) {
    if (isReadonly || isOverlayNode(event.target)) return;
    if (currentTool === "area") {
      if (event.touches.length !== 1) return;
      var t = event.touches[0];
      event.preventDefault();
      event.stopImmediatePropagation();
      startAreaDrag(t.clientX, t.clientY);
      return;
    }
    if (currentTool === "element") {
      if (event.touches.length === 1) {
        var et = event.touches[0];
        elementTouch = { x: et.clientX, y: et.clientY, time: Date.now(), moved: false };
      } else {
        elementTouch = null;
      }
    }
  }, { capture: true, passive: false });

  doc.addEventListener("touchmove", function (event) {
    if (dragActive && currentTool === "area") {
      if (event.touches.length !== 1) return;
      var t = event.touches[0];
      event.preventDefault();
      event.stopImmediatePropagation();
      updateAreaDrag(t.clientX, t.clientY);
      return;
    }
    if (elementTouch && currentTool === "element") {
      if (event.touches.length !== 1) {
        elementTouch.moved = true;
        return;
      }
      var mt = event.touches[0];
      if (Math.abs(mt.clientX - elementTouch.x) > 10 || Math.abs(mt.clientY - elementTouch.y) > 10) {
        elementTouch.moved = true;
      }
    }
  }, { capture: true, passive: false });

  doc.addEventListener("touchend", function (event) {
    if (dragActive && currentTool === "area") {
      event.preventDefault();
      event.stopImmediatePropagation();
      var pt = event.changedTouches && event.changedTouches[0]
        ? { x: event.changedTouches[0].clientX, y: event.changedTouches[0].clientY }
        : (dragCurrent || dragStart);
      finishAreaDrag(pt.x, pt.y);
      return;
    }
    if (elementTouch && currentTool === "element" && !isReadonly) {
      var started = elementTouch;
      elementTouch = null;
      if (!started.moved && (Date.now() - started.time) < 500) {
        var ct = event.changedTouches && event.changedTouches[0];
        var px = ct ? ct.clientX : started.x;
        var py = ct ? ct.clientY : started.y;
        event.preventDefault();
        event.stopImmediatePropagation();
        lastTouchPickAt = Date.now();
        pickAndEmitElement(px, py);
      }
    }
  }, { capture: true, passive: false });

  doc.addEventListener("touchcancel", function () {
    elementTouch = null;
    if (dragActive) {
      dragActive = false;
      dragStart = null;
      dragCurrent = null;
      hideDrag();
    }
  }, { capture: true, passive: true });

  doc.addEventListener("click", function (event) {
    if (isOverlayNode(event.target)) return;
    if (currentTool === "browse") return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (isReadonly || currentTool !== "element") return;
    if (Date.now() - lastTouchPickAt < 600) return;
    pickAndEmitElement(event.clientX, event.clientY);
  }, true);

  doc.addEventListener("mouseleave", function () {
    hideHover();
  }, true);

  var scrollTimer = null;
  function onScrollOrResize() {
    scheduleRender();
    if (scrollTimer) return;
    scrollTimer = win.setTimeout(function () {
      scrollTimer = null;
      var sc = scrollOffset();
      var activeAnchorRect = null;
      if (draftHighlight && draftHighlight.kind === "text") {
        activeAnchorRect = toAnchorRect(docRectToClient(draftHighlight.bbox));
      } else if (activeId !== null) {
        for (var i = 0; i < entries.length; i++) {
          if (entries[i].id === activeId) {
            var res = resolveEntryClientRect(entries[i]);
            if (res) activeAnchorRect = toAnchorRect(res);
            break;
          }
        }
      }
      post({
        type: "ah-html-scroll",
        nonce: NONCE,
        scrollX: Math.round(sc.x),
        scrollY: Math.round(sc.y),
        activeAnchorRect: activeAnchorRect
      });
    }, 32);
  }
  win.addEventListener("scroll", onScrollOrResize, { passive: true, capture: true });
  win.addEventListener("resize", onScrollOrResize, { passive: true });

  function handleHostCommand(msg) {
    if (!msg || typeof msg !== "object" || msg.nonce !== NONCE) return;
    if (msg.type === "ah-html-capture-selection") {
      emitTextSelectionIfAny(true);
      return;
    }
    if (config.selectionOnly) return;
    if (msg.type === "ah-html-open-selection" && !isReadonly) {
      openInlineText(msg.pick);
      return;
    }
    if (msg.type === "ah-html-set-tool") {
      setTool(msg.tool, msg.readonly);
      return;
    }
    if (msg.type === "ah-html-sync-annotations") {
      entries = Array.isArray(msg.entries) ? msg.entries : [];
      activeId = typeof msg.activeId === "string" ? msg.activeId : null;
      draftHighlight = msg.draft || null;
      scheduleRender();
      return;
    }
    if (msg.type === "ah-html-focus-annotation") {
      if (typeof msg.id === "string") focusAnnotation(msg.id);
      return;
    }
    if (msg.type === "ah-html-set-theme") {
      if (doc.documentElement && (msg.theme === "light" || msg.theme === "dark")) {
        doc.documentElement.setAttribute("data-theme", msg.theme);
      }
      return;
    }
  }

  // Protect our injected style and overlay host against author DOM resets.
  function startProtection() {
    ensureStyle();
    ensureOverlay();
    if (typeof MutationObserver !== "undefined" && doc.documentElement) {
      var mo = new MutationObserver(function () {
        if (!styleEl || !styleEl.parentNode) ensureStyle();
        if (!overlayHost || !overlayHost.parentNode) {
          ensureOverlay();
          scheduleRender();
        }
      });
      mo.observe(doc.documentElement, { childList: true, subtree: true });
    }
    post({
      type: "ah-html-ready",
      nonce: NONCE,
      viewport: viewportSize(),
      scrollHeight: doc.body ? Math.ceil(doc.body.scrollHeight || 0) : 0
    });
  }

  if (doc.readyState === "loading") {
    doc.addEventListener("DOMContentLoaded", startProtection, { once: true });
  } else {
    startProtection();
  }

  return {
    handleCommand: handleHostCommand,
    captureSelection: emitTextSelectionIfAny,
    identifyElementLabel: identifyElementLabel,
    buildSemanticSelector: buildSemanticSelector,
    buildInlineHtmlSnippet: buildInlineHtmlSnippet,
    collectAreaMatches: collectAreaMatches,
    relocateTextQuote: relocateTextQuote
  };
}
