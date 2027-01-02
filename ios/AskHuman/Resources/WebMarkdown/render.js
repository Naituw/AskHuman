/* The Markdown renderer of the phone: the same markdown-it setup as the desktop popup (src/lib/markdown.ts:
   allowlisted HTML, linkify on, breaks on), code blocks with a copy button, and SVGs drawn in a separate view.

   The app drives the page with `AH.render(source, { strings })` and hears back through script messages:
     ready     the page can render
     height    the content's height in points, whenever it changes
     rendered  the content's height once the text is laid out and every diagram is drawn (or given up on)
     copy      the text of a code block whose button was tapped
     expand    a block to open in the fullscreen reader
     drawDiagram  request one SVG, with a promise for the reply
     failed    the page cannot be used; the app draws the text itself
   The page has no other way to reach the app. */
(function () {
  'use strict';

  // Android injects the bridge and local origins at document start. WebKit reply handlers return a Promise.
  var config = window.AHConfig || {};
  var inlineImageBase = config.inlineImageBase || 'ah-inline://img/';
  var htmlSandboxBase = config.htmlSandboxBase || 'ah-html://sandbox/';
  function webkitMessage(name, payload) {
    return window.webkit.messageHandlers[name].postMessage(payload);
  }
  var host = window.AHHost || { post: webkitMessage, invoke: webkitMessage };
  function hasHandler(name) {
    return !!window.AHHost || !!window.webkit?.messageHandlers?.[name];
  }
  function post(name, payload) {
    try { host.post(name, payload); } catch (e) { /* not in the app */ }
  }

  if (typeof window.markdownit !== 'function') {
    window.addEventListener('DOMContentLoaded', function () { post('failed', 'markdown-it is missing'); });
    return;
  }

  var codeHighlight = window.AHCodeHighlight || null;
  var codeHighlightReady = codeHighlight && typeof codeHighlight.ensureCodeHighlightLoaded === 'function'
    ? codeHighlight.ensureCodeHighlightLoaded()
    : Promise.resolve(false);
  var DOCUMENT_HIGHLIGHT_SPAN_BUDGET = (codeHighlight && codeHighlight.MAX_DOCUMENT_HIGHLIGHT_SPANS) || 30000;
  var activeHighlightBudget = null;

  var md = window.markdownit({
    html: false,
    linkify: true,
    breaks: true,
    highlight: function (str, lang) {
      if (codeHighlight && typeof codeHighlight.highlightCodeHtml === 'function') {
        var html = codeHighlight.highlightCodeHtml(str, lang, activeHighlightBudget || undefined);
        if (html !== null) return html;
      }
      return '';
    }
  });
  window.AHMarkdownHtml.install(md);

  var pendingHighlightSelection = false;
  var highlightMarkObserver = null;
  var deferredSelectionBlocks = [];
  var deferredMarkBlocks = [];
  var lateUpgradeBudget = null;

  function stopHighlightWatchers() {
    if (pendingHighlightSelection) {
      pendingHighlightSelection = false;
      document.removeEventListener('selectionchange', retryDeferredHighlights);
    }
    if (highlightMarkObserver) {
      highlightMarkObserver.disconnect();
      highlightMarkObserver = null;
    }
    deferredSelectionBlocks = [];
    deferredMarkBlocks = [];
    lateUpgradeBudget = null;
  }

  function processHighlightTargets(targets) {
    if (!content || !codeHighlight || typeof codeHighlight.highlightCodeElement !== 'function') {
      stopHighlightWatchers();
      return;
    }
    if (!lateUpgradeBudget) {
      lateUpgradeBudget = { remaining: Math.max(0, DOCUMENT_HIGHLIGHT_SPAN_BUDGET - content.querySelectorAll('.ah-hl').length) };
    }
    if (lateUpgradeBudget.remaining <= 0) {
      stopHighlightWatchers();
      return;
    }
    var nextSelection = [];
    var nextMarks = [];
    for (var i = 0; i < targets.length; i++) {
      var item = targets[i];
      var code = item.code;
      var lang = item.lang;
      if (!content.contains(code)) continue;
      if (code.getAttribute('data-ah-highlighted') === '1' || code.querySelector('.ah-hl')) continue;
      if (code.querySelector('mark.an-mark')) continue;
      if (code.querySelector('mark.popup-find-hit, .an-draft')) {
        nextMarks.push(item);
        continue;
      }
      if (typeof codeHighlight.selectionIntersectsNode === 'function' && codeHighlight.selectionIntersectsNode(code)) {
        nextSelection.push(item);
        continue;
      }
      codeHighlight.highlightCodeElement(code, lang, lateUpgradeBudget);
    }
    deferredSelectionBlocks = nextSelection;
    deferredMarkBlocks = nextMarks;

    if (deferredSelectionBlocks.length > 0) {
      if (!pendingHighlightSelection) {
        pendingHighlightSelection = true;
        document.addEventListener('selectionchange', retryDeferredHighlights);
      }
    } else if (pendingHighlightSelection) {
      pendingHighlightSelection = false;
      document.removeEventListener('selectionchange', retryDeferredHighlights);
    }

    if (highlightMarkObserver) {
      highlightMarkObserver.disconnect();
      highlightMarkObserver = null;
    }
    if (deferredMarkBlocks.length > 0 && typeof MutationObserver !== 'undefined') {
      highlightMarkObserver = new MutationObserver(retryDeferredHighlights);
      for (var j = 0; j < deferredMarkBlocks.length; j++) {
        highlightMarkObserver.observe(deferredMarkBlocks[j].code, { childList: true, subtree: true });
      }
    }
  }

  function retryDeferredHighlights() {
    var pending = deferredSelectionBlocks.concat(deferredMarkBlocks);
    deferredSelectionBlocks = [];
    deferredMarkBlocks = [];
    if (pending.length === 0) {
      stopHighlightWatchers();
      return;
    }
    processHighlightTargets(pending);
  }

  function upgradeUnhighlightedCodeBlocks() {
    if (!content || !codeHighlight || typeof codeHighlight.highlightCodeElement !== 'function') {
      stopHighlightWatchers();
      return;
    }
    var blocks = content.querySelectorAll('.code-block:not(.mermaid-block)');
    var targets = [];
    for (var i = 0; i < blocks.length; i++) {
      var lang = blocks[i].getAttribute('data-lang');
      if (!lang) continue;
      var code = blocks[i].querySelector('pre > code');
      if (!code || code.getAttribute('data-ah-highlighted') === '1' || code.querySelector('.ah-hl')) continue;
      targets.push({ code: code, lang: lang });
    }
    if (targets.length === 0) return;
    lateUpgradeBudget = { remaining: Math.max(0, DOCUMENT_HIGHLIGHT_SPAN_BUDGET - content.querySelectorAll('.ah-hl').length) };
    processHighlightTargets(targets);
  }
  if (codeHighlight && typeof codeHighlight.onCodeHighlightReady === 'function') {
    codeHighlight.onCodeHighlightReady(upgradeUnhighlightedCodeBlocks);
  }

  // A link and its label are one item even when the label contains code. Look through
  // emphasis, but never through a break. Mark only one side of adjacent items.
  const renderInline = md.renderer.renderInline;
  md.renderer.renderInline = function (tokens, options, env) {
    let list = tokens;
    for (let i = 0; i < list.length; i++) {
      if (list[i].type !== 'link_open') continue;
      const target = agentRefTarget(list[i].attrGet('href') || '');
      if (!target) continue;
      let close = i + 1;
      while (close < list.length && list[close].type !== 'link_close') close++;
      if (close >= list.length) break;
      // Render the authored fallback once, before applying any live title.
      const hasLabel = list.slice(i + 1, close).some(child => child.type === 'image' ||
        ((child.type === 'text' || child.type === 'code_inline') && child.content.trim()));
      if (!hasLabel) {
        if (list === tokens) list = tokens.slice();
        const textToken = new list[i].constructor('text', '', 0);
        textToken.content = shortAgentFallbackId(target.id);
        list.splice(i + 1, close - i - 1, textToken);
        i += 2;
      } else {
        i = close;
      }
    }
    let previous = null;
    for (let i = 0; i < list.length; i++) {
      const token = list[i];
      if (token.type === 'link_open' || token.type === 'code_inline') {
        if (token.type === 'link_open') {
          let image = false;
          while (list[++i].type !== 'link_close') {
            if (list[i].type === 'image') image = true;
          }
          if (image) { previous = null; continue; }
        }
        if (previous && (previous.type !== 'text' || /[\p{L}\p{M}\p{N}]$/u.test(previous.content))) {
          token.attrSet('data-md-before', '');
        }
        previous = token;
      } else if (token.type === 'text') {
        if (!token.content) continue;
        if (previous && previous.type !== 'text' && /^[\p{L}\p{N}]/u.test(token.content)) {
          previous.attrSet('data-md-after', '');
        }
        previous = token;
      } else if (!token.nesting) {
        previous = null;
      }
    }
    return renderInline.call(this, list, options, env);
  };

  // Synchronous pure-JS SHA-256 + RFC 4648 base32 for `refKey` matching (WKWebView has no crypto.subtle on file://).
  var INLINE_BASE32 = 'abcdefghijklmnopqrstuvwxyz234567';
  var INLINE_SHA_K = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2
  ];
  function utf8Bytes(str) {
    if (typeof TextEncoder !== 'undefined') return new TextEncoder().encode(str);
    var out = [];
    for (var i = 0; i < str.length; i++) {
      var c = str.charCodeAt(i);
      if (c < 0x80) out.push(c);
      else if (c < 0x800) { out.push(0xc0 | (c >> 6), 0x80 | (c & 0x3f)); }
      else if (c >= 0xd800 && c <= 0xdbff && i + 1 < str.length) {
        var c2 = str.charCodeAt(++i);
        var cp = 0x10000 + (((c & 0x3ff) << 10) | (c2 & 0x3ff));
        out.push(0xf0 | (cp >> 18), 0x80 | ((cp >> 12) & 0x3f), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
      } else { out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 0x3f), 0x80 | (c & 0x3f)); }
    }
    return new Uint8Array(out);
  }
  function sha256Sync(data) {
    var bitLen = data.length * 8;
    var paddedLen = Math.ceil((data.length + 9) / 64) * 64;
    var buf = new Uint8Array(paddedLen);
    buf.set(data);
    buf[data.length] = 0x80;
    var view = new DataView(buf.buffer);
    view.setUint32(paddedLen - 8, Math.floor(bitLen / 0x100000000), false);
    view.setUint32(paddedLen - 4, bitLen >>> 0, false);
    var h0 = 0x6a09e667, h1 = 0xbb67ae85, h2 = 0x3c6ef372, h3 = 0xa54ff53a;
    var h4 = 0x510e527f, h5 = 0x9b05688c, h6 = 0x1f83d9ab, h7 = 0x5be0cd19;
    var w = new Uint32Array(64);
    for (var offset = 0; offset < paddedLen; offset += 64) {
      for (var i = 0; i < 16; i++) w[i] = view.getUint32(offset + i * 4, false);
      for (var i = 16; i < 64; i++) {
        var s0 = ((w[i - 15] >>> 7) | (w[i - 15] << 25)) ^ ((w[i - 15] >>> 18) | (w[i - 15] << 14)) ^ (w[i - 15] >>> 3);
        var s1 = ((w[i - 2] >>> 17) | (w[i - 2] << 15)) ^ ((w[i - 2] >>> 19) | (w[i - 2] << 13)) ^ (w[i - 2] >>> 10);
        w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
      }
      var a = h0, b = h1, c = h2, d = h3, e = h4, f = h5, g = h6, h = h7;
      for (var i = 0; i < 64; i++) {
        var S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
        var ch = (e & f) ^ (~e & g);
        var t1 = (h + S1 + ch + INLINE_SHA_K[i] + w[i]) >>> 0;
        var S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
        var maj = (a & b) ^ (a & c) ^ (b & c);
        var t2 = (S0 + maj) >>> 0;
        h = g; g = f; f = e; e = (d + t1) >>> 0;
        d = c; c = b; b = a; a = (t1 + t2) >>> 0;
      }
      h0 = (h0 + a) >>> 0; h1 = (h1 + b) >>> 0; h2 = (h2 + c) >>> 0; h3 = (h3 + d) >>> 0;
      h4 = (h4 + e) >>> 0; h5 = (h5 + f) >>> 0; h6 = (h6 + g) >>> 0; h7 = (h7 + h) >>> 0;
    }
    var out = new Uint8Array(32);
    var ov = new DataView(out.buffer);
    ov.setUint32(0, h0, false); ov.setUint32(4, h1, false); ov.setUint32(8, h2, false); ov.setUint32(12, h3, false);
    ov.setUint32(16, h4, false); ov.setUint32(20, h5, false); ov.setUint32(24, h6, false); ov.setUint32(28, h7, false);
    return out;
  }
  function base32Lower(bytes) {
    var out = '', acc = 0, bits = 0;
    for (var i = 0; i < bytes.length; i++) {
      acc = (acc << 8) | bytes[i];
      bits += 8;
      while (bits >= 5) { bits -= 5; out += INLINE_BASE32[(acc >> bits) & 31]; }
    }
    if (bits > 0) out += INLINE_BASE32[(acc << (5 - bits)) & 31];
    return out;
  }
  function pctDecodeLossy(s) {
    var decoder = typeof TextDecoder !== 'undefined' ? new TextDecoder('utf-8', { fatal: true }) : null;
    var out = '', i = 0;
    while (i < s.length) {
      if (s[i] === '%' && i + 2 < s.length && /^[0-9a-fA-F]{2}$/.test(s.slice(i + 1, i + 3))) {
        var bytes = [], j = i;
        while (j + 2 < s.length && s[j] === '%' && /^[0-9a-fA-F]{2}$/.test(s.slice(j + 1, j + 3))) {
          bytes.push(parseInt(s.slice(j + 1, j + 3), 16));
          j += 3;
        }
        try {
          if (decoder) out += decoder.decode(Uint8Array.from(bytes));
          else out += decodeURIComponent(s.slice(i, j));
        } catch (e) {
          out += s.slice(i, j);
        }
        i = j;
        continue;
      }
      out += s[i++];
    }
    return out;
  }
  function inlineRefKey(rawDest) {
    var t = String(rawDest || '').trim();
    if (!t) return null;
    var hIdx = t.indexOf('#');
    var beforeHash = hIdx >= 0 ? t.slice(0, hIdx) : t;
    var qIdx = beforeHash.indexOf('?');
    var beforeQ = qIdx >= 0 ? beforeHash.slice(0, qIdx) : beforeHash;
    var noLine = beforeQ.replace(/:(?:\d+:\d+|\d+-\d+|\d+)$/, '');
    if (!noLine) return null;
    var canonical = pctDecodeLossy(noLine);
    if (!canonical) return null;
    var digest = sha256Sync(utf8Bytes('askhuman.inline.ref\0' + canonical));
    return base32Lower(digest.subarray(0, 12));
  }

  var inlineMap = {};
  var attachmentLinks = false;
  var projectFileLinks = false;
  var darkImages = false;
  var imageViewport = [0, 0];
  var pendingImages = [];
  var thumbnails = new Map();
  var inlineAutoUpgrade = false;
  var inlineImageObserver = null;
  var inlineLinkStack = [];
  var requestedInlineImages = {};

  // Links to a todo, `[label](askhuman://todo/<id>)` (docs/specs/todo-collaboration.md D7, D8): drawn as a chip whose
  // look follows the todo's state, which the app passes in the render options. The page never opens the todo itself:
  // a tap is an ordinary link activation that the app routes (it is never handed to the system). The rules of the
  // target are those of src-tauri/src/todo_refs.rs, checked against ios/Fixtures/wire-v1/todo_refs.json.
  var TODO_REF_PREFIX = 'askhuman://todo/';
  var TODO_STATES = { pending: 1, claimed: 1, waiting: 1, done: 1, gone: 1 };
  var todoRefs = {};
  function asciiLower(s) {
    return s.replace(/[A-Z]/g, function (c) {
      return String.fromCharCode(c.charCodeAt(0) + 32);
    });
  }
  function todoRefId(href) {
    var value = String(href || '').trim();
    if (value.length <= TODO_REF_PREFIX.length) return null;
    // Only the ASCII letters fold: the scheme and host match without regard to case, and nothing else does.
    var head = asciiLower(value.slice(0, TODO_REF_PREFIX.length));
    if (head !== TODO_REF_PREFIX) return null;
    var id = value.slice(TODO_REF_PREFIX.length);
    return /^[A-Za-z0-9_-]{1,64}$/.test(id) ? id : null;
  }

  // Links to an Agent session, `[label](askhuman://agent/<kind>:<id_or_prefix>)` (docs/specs/agent-refs.md §2, §7):
  // drawn as an inline chip with the Agent's brand badge, tiny live status dot, and live latest session title.
  // Checked against ios/Fixtures/wire-v1/agent_refs.json on every side.
  var AGENT_REF_PREFIX = 'askhuman://agent/';
  var AGENT_KINDS = { claude: 1, codex: 1, cursor: 1, grok: 1, pi: 1, antigravity: 1, dsh: 1 };
  var AGENT_STATES = { working: 1, waiting: 1, idle: 1, ended: 1, gone: 1 };
  var agentRefs = {};
  function agentRefTarget(href) {
    var value = String(href || '').trim();
    if (value.length <= AGENT_REF_PREFIX.length) return null;
    if (asciiLower(value.slice(0, AGENT_REF_PREFIX.length)) !== AGENT_REF_PREFIX) return null;
    var rest = value.slice(AGENT_REF_PREFIX.length);
    var colon = rest.indexOf(':');
    if (colon <= 0) return null;
    var kind = asciiLower(rest.slice(0, colon));
    if (!Object.prototype.hasOwnProperty.call(AGENT_KINDS, kind)) return null;
    var id = rest.slice(colon + 1);
    if (!/^[A-Za-z0-9_.-]{4,128}$/.test(id) || id.indexOf('..') !== -1) return null;
    return { kind: kind, id: id, key: kind + ':' + id };
  }
  function isUuidV7(id) {
    return /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-7[0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$/.test(id);
  }
  function shortAgentFallbackId(id) {
    if (isUuidV7(id)) return id.slice(0, 18);
    return id.length > 18 ? id.slice(0, 8) : id;
  }

  var agentLabels = new WeakMap();

  function agentChip(target) {
    const entry = Object.prototype.hasOwnProperty.call(agentRefs, target.key) ? agentRefs[target.key] : null;
    const ambiguous = !!entry?.ambiguous;
    const state = !ambiguous && typeof entry?.state === 'string' && Object.prototype.hasOwnProperty.call(AGENT_STATES, entry.state)
      ? entry.state : 'gone';
    const kind = typeof entry?.agentKind === 'string' && Object.prototype.hasOwnProperty.call(AGENT_KINDS, entry.agentKind)
      ? entry.agentKind : target.kind;
    return {
      liveTitle: !ambiguous && typeof entry?.title === 'string' ? entry.title.replace(/[\r\n]+/g, ' ').trim() : '',
      attrs: {
        class: 'md-agent-ref is-' + state + (ambiguous ? ' is-ambiguous' : '') + (state === 'gone' ? ' is-unavailable' : ''),
        href: state === 'gone' ? null : AGENT_REF_PREFIX + target.key,
        'data-agent-kind': kind,
        'data-agent-resolved': !ambiguous && typeof entry?.resolvedId === 'string' && entry.resolvedId || null,
        'aria-disabled': state === 'gone' ? 'true' : null,
        title: ambiguous ? word('agentAmbiguous') : word('agent' + state.charAt(0).toUpperCase() + state.slice(1))
      }
    };
  }

  var INLINE_ICONS = {
    image: '<svg class="md-inline-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="8.5" cy="8.5" r="1.5"/><polyline points="21 15 16 10 5 21"/></svg>',
  };

  var defaultValidateLink = md.validateLink.bind(md);
  md.validateLink = function (url) {
    // Parse file citations as labels. Only the sidecar can give them a native action.
    return defaultValidateLink(url) || /^file:/i.test(url);
  };

  // Words the page shows itself. The app passes them in the phone's language; these are the fallback.
  var DEFAULT_STRINGS = {
    imageUnavailable: 'Image could not be displayed',
    copy: 'Copy', wrap: 'Wrap', expand: 'Expand', card: 'Card', table: 'Table',
    code: 'Code', tableSize: '%lld × %lld',
    showSource: 'Show Mermaid source',
    showDiagram: 'Show diagram',
    drawing: 'Rendering diagram\u2026',
    tooMany: 'Diagram limit reached; showing source',
    tooLarge: 'Diagram exceeds the safety limit; showing source',
    failed: 'Diagram could not be rendered; showing source',
    unavailable: 'Diagrams cannot be drawn here; showing source',
    retry: 'Try again',
    htmlPreview: 'HTML preview',
    annotateHtml: 'Annotate',
    previewHtml: 'Preview HTML',
    showHtmlSource: 'Show HTML source',
    showHtmlPreview: 'Show HTML preview',
    htmlTooLarge: 'HTML preview exceeds the 256 KB safety limit; showing source',
    htmlTooMany: 'Auto-preview limit reached; tap Preview to render',
    todoPending: 'To do', todoClaimed: 'In progress', todoWaiting: 'Waiting for your reply',
    todoDone: 'Done', todoGone: 'Not on that device',
    agentWorking: 'Working', agentWaiting: 'Waiting for your reply', agentIdle: 'Idle',
    agentEnded: 'Ended', agentGone: 'Session not found', agentAmbiguous: 'Ambiguous session reference'
  };
  var strings = DEFAULT_STRINGS;
  function word(key) { return (strings && strings[key]) || DEFAULT_STRINGS[key]; }

  var COPY_ICON =
    '<svg class="cc-ico cc-copy" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>';
  var CHECK_ICON =
    '<svg class="cc-ico cc-check" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 6 9 17l-5-5"/></svg>';
  var WRAP_ICON =
    '<svg class="blk-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h18"/><path d="M3 12h15a3 3 0 1 1 0 6h-4"/><path d="m16 16-2 2 2 2"/><path d="M3 18h7"/></svg>';
  var CARDS_ICON =
    '<svg class="blk-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="6" rx="1.5"/><rect x="3" y="14" width="18" height="6" rx="1.5"/></svg>';
  var EXPAND_ICON =
    '<svg class="blk-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M15 3h6v6"/><path d="M9 21H3v-6"/><path d="M21 3l-7 7"/><path d="M3 21l7-7"/></svg>';
  var SOURCE_ICON =
    '<svg class="blk-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>';
  var PREVIEW_ICON =
    '<svg class="blk-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M2 12s3-7 10-7 10 7 10 7-3 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/></svg>';
  var ANNOTATE_ICON =
    '<svg class="blk-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 11.5a8.4 8.4 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.4 8.4 0 0 1-3.8-.9L3 21l1.9-5.7a8.4 8.4 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.4 8.4 0 0 1 3.8-.9h.5a8.5 8.5 0 0 1 8 8z"/><path d="M12 8.5v6M9 11.5h6"/></svg>';
  var BAR_COPY_ICON =
    '<svg class="blk-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>';
  var BAR_CHECK_ICON =
    '<svg class="blk-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 6 9 17l-5-5"/></svg>';

  // BMP East_Asian_Width W/F ranges (the ICU character property used by WideBlockHeuristic).
  // Supplementary CJK already takes two UTF-16 columns. ES5 regular expressions have no EAW property.
  var wideCharacter = new RegExp('[\u1100-\u115F\u231A-\u231B\u2329-\u232A\u23E9-\u23EC\u23F0\u23F3\u25FD-\u25FE\u2614-\u2615' +
    '\u2630-\u2637\u2648-\u2653\u267F\u268A-\u268F\u2693\u26A1\u26AA-\u26AB\u26BD-\u26BE\u26C4-\u26C5' +
    '\u26CE\u26D4\u26EA\u26F2-\u26F3\u26F5\u26FA\u26FD\u2705\u270A-\u270B\u2728\u274C\u274E' +
    '\u2753-\u2755\u2757\u2795-\u2797\u27B0\u27BF\u2B1B-\u2B1C\u2B50\u2B55\u2E80-\u2E99\u2E9B-\u2EF3' +
    '\u2F00-\u2FD5\u2FF0-\u303E\u3041-\u3096\u3099-\u30FF\u3105-\u312F\u3131-\u318E\u3190-\u31E5' +
    '\u31EF-\u321E\u3220-\u3247\u3250-\uA48C\uA490-\uA4C6\uA960-\uA97C\uAC00-\uD7A3\uF880-\uF881' +
    '\uF8A1-\uF8D6\uF900-\uFAFF\uFE10-\uFE19\uFE30-\uFE52\uFE54-\uFE66\uFE68-\uFE6B\uFF01-\uFF60' +
    '\uFFE0-\uFFE6]', 'g');
  function isTextLanguage(lang) {
    return !lang || /^(text|txt|plain|plaintext|markdown|md|log|output|prompt|quote|note|doc)$/.test(lang);
  }
  function shouldDefaultWrap(language, text) {
    if (!isTextLanguage(language)) return false;
    if (/[\u2500-\u257f]/.test(text)) return false;
    var counts = {};
    var borders = 0;
    var pipeRows = 0;
    return !text.split(/\r\n|[\n\r\v\f\u0085\u2028\u2029]/).some(function (line) {
      if (/^\s*\+[-=+]+\+\s*$/.test(line) && ++borders === 2) return true;
      if (/^\s*\|.*\|\s*$/.test(line) && ++pipeRows === 2) return true;
      if (line.indexOf('   ') < 0) return false;
      var columns = line.replace(wideCharacter, '$&$&');
      var seen = {};
      var gaps = /\S( {3,})(?=\S)/g;
      var match;
      while ((match = gaps.exec(columns))) {
        var start = gaps.lastIndex;
        for (var col = start - 2; col <= start + 2; col++) {
          if (seen[col]) continue;
          seen[col] = true;
          counts[col] = (counts[col] || 0) + 1;
          if (counts[col] === 3) return true;
        }
      }
      return false;
    });
  }

  function htmlFenceMode(info) {
    var tokens = (info || '').trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (!tokens.length) return null;
    if (tokens[0] !== 'html' && tokens[0] !== 'htm') return null;
    return tokens.slice(1).indexOf('preview') >= 0 ? 'auto' : 'manual';
  }

  function wrapCodeBlock(rendered, lang, text, htmlMode) {
    var wrap = shouldDefaultWrap(lang, text);
    var mermaid = lang === 'mermaid';
    var isAutoHtml = htmlMode === 'auto';
    var isManualHtml = htmlMode === 'manual';
    var classes = 'code-block' +
      (mermaid ? ' mermaid-block' : '') +
      (isAutoHtml ? ' html-preview-block' : '') +
      (isManualHtml ? ' html-code-block' : '') +
      (!mermaid && !isAutoHtml && wrap ? ' is-wrapped' : '');
    return '<div class="' + classes + '" data-lang="' + md.utils.escapeHtml(lang) +
      '" data-default-wrap="' + wrap + '"' +
      (mermaid ? ' data-mermaid-pending' : '') +
      (htmlMode ? ' data-html-preview="' + htmlMode + '"' : '') + '>' + rendered +
      '<button class="code-copy" type="button" aria-label="' + md.utils.escapeHtml(word('copy')) + '">' +
      COPY_ICON + CHECK_ICON + '</button></div>';
  }

  var defaultFence = md.renderer.rules.fence.bind(md.renderer);
  md.renderer.rules.fence = function (tokens, idx, options, env, self) {
    var info = md.utils.unescapeAll(tokens[idx].info || '');
    var lang = info.trim().toLowerCase().split(/\s+/, 1)[0];
    return wrapCodeBlock(defaultFence(tokens, idx, options, env, self), lang, tokens[idx].content, htmlFenceMode(info));
  };
  var defaultCodeBlock = md.renderer.rules.code_block.bind(md.renderer);
  md.renderer.rules.code_block = function (tokens, idx, options, env, self) {
    return wrapCodeBlock(defaultCodeBlock(tokens, idx, options, env, self), '', tokens[idx].content, null);
  };

  function fileIcon(href, entry) {
    var path = pctDecodeLossy(href.split(/[?#]/, 1)[0]).replace(/:\d+(?::\d+|-\d+)?$/, '');
    if ((entry && entry.status === 'directory') || /[\\/]$/.test(path)) return 'folder';
    var ext = /\.([a-z0-9]+)$/i.exec(path);
    return ext ? ext[1].toLowerCase() : 'file';
  }

  function normalizeFilePath(path) {
    return path.replace(/\\/g, '/').replace(/^\.\//, '').replace(/\/+$/, '');
  }

  function parseHashPosition(hash) {
    var match = /^#l(\d+)(?:c(\d+)|-l?(\d+))?$/i.exec(hash);
    if (!match) return null;
    return {
      line: Number(match[1]),
      column: match[2] !== undefined ? Number(match[2]) : undefined,
      endLine: match[3] !== undefined ? Number(match[3]) : undefined
    };
  }

  function splitColonPosition(raw) {
    var match = /:(\d+)(?::(\d+)|-(\d+))?$/.exec(raw);
    if (!match) return { path: raw };
    return {
      path: raw.slice(0, match.index),
      line: Number(match[1]),
      column: match[2] !== undefined ? Number(match[2]) : undefined,
      endLine: match[3] !== undefined ? Number(match[3]) : undefined
    };
  }

  // Mirror src/lib/markdownLinks.ts isFileLinkLabel so `[`plan.md`](...)` renders like `[plan.md](...)`.
  function isFileLinkLabel(label, href) {
    var value = String(href || '').trim();
    var trimmed = String(label || '').trim();
    if (!value || !trimmed) return false;
    var hashIndex = value.indexOf('#');
    var hash = hashIndex >= 0 ? value.slice(hashIndex) : '';
    var beforeHash = hashIndex >= 0 ? value.slice(0, hashIndex) : value;
    var queryIndex = beforeHash.indexOf('?');
    var rawPath = queryIndex >= 0 ? beforeHash.slice(0, queryIndex) : beforeHash;
    if (/^file:/i.test(rawPath)) {
      rawPath = rawPath.replace(/^file:\/\/(?:localhost)?/i, '');
      if (/^\/[a-z]:(?:[\\/]|%2f|%5c)/i.test(rawPath)) rawPath = rawPath.slice(1);
    }
    var colonPos = splitColonPosition(rawPath);
    var hashPos = colonPos.line === undefined ? parseHashPosition(hash) : null;
    var destPath = normalizeFilePath(pctDecodeLossy(colonPos.path));
    if (!destPath) return false;
    var windows = /^[a-z]:\//i.test(destPath);
    var targetPath = windows ? destPath.toLowerCase() : destPath;
    var destLine = colonPos.line !== undefined ? colonPos.line : (hashPos ? hashPos.line : undefined);
    var destCol = colonPos.column !== undefined ? colonPos.column : (hashPos ? hashPos.column : undefined);
    var destEnd = colonPos.endLine !== undefined ? colonPos.endLine : (hashPos ? hashPos.endLine : undefined);

    function matches(candidate) {
      if (
        (candidate.line !== undefined && destLine !== undefined && candidate.line !== destLine) ||
        (candidate.column !== undefined && destCol !== undefined && candidate.column !== destCol) ||
        (candidate.endLine !== undefined && destEnd !== undefined && candidate.endLine !== destEnd)
      ) {
        return false;
      }
      var labelPath = normalizeFilePath(candidate.path);
      if (!labelPath) return candidate.line !== undefined && candidate.line === destLine;
      if (windows) labelPath = labelPath.toLowerCase();
      return targetPath === labelPath || targetPath.endsWith('/' + labelPath);
    }

    var labelHash = trimmed.lastIndexOf('#');
    if (labelHash >= 0) {
      var labelHashPos = parseHashPosition(trimmed.slice(labelHash));
      if (labelHashPos && matches({
        path: trimmed.slice(0, labelHash),
        line: labelHashPos.line,
        column: labelHashPos.column,
        endLine: labelHashPos.endLine
      })) {
        return true;
      }
    }
    return matches(splitColonPosition(trimmed));
  }

  function markFileLinkCodeLabel(tokens, openIdx, href) {
    var code = null;
    for (var i = openIdx + 1; i < tokens.length && tokens[i].type !== 'link_close'; i++) {
      var token = tokens[i];
      if (token.type === 'code_inline') {
        if (code) return;
        code = token;
      } else if (token.type === 'text') {
        if (token.content.trim()) return;
      } else if (!token.nesting) {
        return;
      }
    }
    if (code && isFileLinkLabel(code.content, href)) {
      code.attrSet('data-md-file-label', '');
    }
  }

  // Inline local links matched against the host-provided sidecar map render with a subtle file-type icon
  // and optional purple annotation count badge, opening the native previewer directly on tap.
  var drivePath = /^[a-z]:(?:[\\/]|%5c)(?![\\/]|%5c)/i;
  var defaultLinkOpen = md.renderer.rules.link_open || function (tokens, idx, options, env, self) {
    return self.renderToken(tokens, idx, options);
  };
  var defaultLinkClose = md.renderer.rules.link_close || function (tokens, idx, options, env, self) {
    return self.renderToken(tokens, idx, options);
  };
  md.renderer.rules.link_open = function (tokens, idx, options, env, self) {
    var href = tokens[idx].attrGet('href') || '';
    var todoId = todoRefId(href);
    if (todoId) {
      tokens[idx].attrJoin('class', 'md-todo-ref');
      tokens[idx].attrSet('data-todo-ref', todoId);
      var todoState = Object.prototype.hasOwnProperty.call(todoRefs, todoId) ? todoRefs[todoId] : null;
      if (todoState && Object.prototype.hasOwnProperty.call(TODO_STATES, todoState)) {
        tokens[idx].attrJoin('class', 'is-' + todoState);
        tokens[idx].attrSet('title', word('todo' + todoState.charAt(0).toUpperCase() + todoState.slice(1)));
      }
      inlineLinkStack.push(null);
      return defaultLinkOpen(tokens, idx, options, env, self);
    }
    var agentTarget = agentRefTarget(href);
    if (agentTarget) {
      const { attrs, liveTitle } = agentChip(agentTarget);
      tokens[idx].attrSet('data-agent-ref', agentTarget.key);
      for (const [name, value] of Object.entries(attrs)) {
        if (value !== null) tokens[idx].attrSet(name, value);
        else if (name === 'href') {
          const attrIdx = tokens[idx].attrIndex(name);
          if (attrIdx >= 0) tokens[idx].attrs.splice(attrIdx, 1);
        }
      }
      if (liveTitle) tokens[idx].attrSet('data-live-title', liveTitle);
      inlineLinkStack.push(null);
      return defaultLinkOpen(tokens, idx, options, env, self);
    }
    // Keep document links local until a tap. The computer receives a reference key, never a path.
    var projectPath = projectFileLinks && (/^\/(?!\/)/.test(href) || drivePath.test(href));
    if (attachmentLinks && href && (projectPath || !/^(?:[a-z][a-z\d+.-]*:|[~\\/?#])/i.test(href))) {
      tokens[idx].attrJoin('class', 'md-inline-file');
      tokens[idx].attrSet('data-inline-ref', '');
      tokens[idx].attrSet('data-inline-href', href);
      tokens[idx].attrSet('data-md-file', fileIcon(href));
      markFileLinkCodeLabel(tokens, idx, href);
      // A fragment keeps the standard link appearance and keyboard activation without navigating to a local file.
      tokens[idx].attrSet('href', '#');
      inlineLinkStack.push(null);
      return defaultLinkOpen(tokens, idx, options, env, self);
    }
    var key = inlineRefKey(href);
    var entry = key ? inlineMap[key] : null;
    if (entry) {
      tokens[idx].attrJoin('class', 'md-inline-file');
      if (entry.status !== 'file') tokens[idx].attrJoin('class', 'is-unavailable');
      tokens[idx].attrSet('data-inline-ref', key);
      tokens[idx].attrSet('data-inline-href', href);
      inlineLinkStack.push(entry.status === 'file' ? { key: key, count: entry.annotationCount || 0 } : null);
      tokens[idx].attrSet('data-md-file', fileIcon(href, entry));
      markFileLinkCodeLabel(tokens, idx, href);
      return defaultLinkOpen(tokens, idx, options, env, self);
    }
    // A local path without a sidecar has no phone target. Keep its label selectable
    // without exposing the WebView's resource origin as a navigable destination.
    if (/^file:/i.test(href) || drivePath.test(href) ||
        (href && !/^(?:[a-z][a-z\d+.-]*:|\/\/|[?#])/i.test(href))) {
      tokens[idx].attrs = tokens[idx].attrs.filter(function (pair) { return pair[0] !== 'href'; });
      tokens[idx].attrSet('data-md-file', fileIcon(href));
      markFileLinkCodeLabel(tokens, idx, href);
    }
    inlineLinkStack.push(null);
    return defaultLinkOpen(tokens, idx, options, env, self);
  };
  md.renderer.rules.link_close = function (tokens, idx, options, env, self) {
    var meta = inlineLinkStack.pop();
    var closeTag = defaultLinkClose(tokens, idx, options, env, self);
    if (meta) {
      var badge = meta.count > 0
        ? '<span class="md-inline-badge" data-inline-badge="' + md.utils.escapeHtml(meta.key) + '">' + meta.count + '</span>'
        : '<span class="md-inline-badge" data-inline-badge="' + md.utils.escapeHtml(meta.key) + '" hidden></span>';
      return closeTag + badge;
    }
    return closeTag;
  };

  // Pictures are rendered inline when they are data: URLs or matched against the host-provided inline asset map
  // (served locally by the host). Untrusted remote image URLs never hit the network.
  var defaultImage = md.renderer.rules.image.bind(md.renderer);
  md.renderer.rules.image = function (tokens, idx, options, env, self) {
    var src = tokens[idx].attrGet('src') || '';
    if (/^data:image\//i.test(src)) {
      return defaultImage(tokens, idx, options, env, self);
    }
    var alt = md.utils.escapeHtml(tokens[idx].content || 'Image');
    var picture = tokens[idx].meta;
    var candidate = picture && picture[darkImages ? 'dark' : 'light'];
    if (attachmentLinks && projectFileLinks && localImagePath(src)) {
      var selected = candidate && localImagePath(candidate) ? candidate : src;
      return '<span class="md-document-image" data-image-path="' + md.utils.escapeHtml(selected) +
        '" data-image-fallback="' + md.utils.escapeHtml(src) + '">' + alt + '</span>';
    }
    if (candidate && inlineMap[inlineRefKey(candidate)]?.status === 'file') src = candidate;
    var key = inlineRefKey(src);
    var entry = key ? inlineMap[key] : null;
    if (entry && entry.status === 'file' && entry.assetId) {
      var assetId = md.utils.escapeHtml(entry.assetId);
      var count = entry.annotationCount || 0;
      var badgeText = count > 0 ? String(count) : '';
      var thumb = entry.thumbnail ? 'data:image/jpeg;base64,' + md.utils.escapeHtml(entry.thumbnail)
        : entry.hasThumb ? inlineImageBase + assetId : '';
      var inner = thumb
        ? '<img class="md-inline-img" src="' + thumb + '" alt="' + alt + '" data-inline-asset="' + assetId + '" loading="lazy">'
        : '<span class="md-inline-img-placeholder" data-inline-asset="' + assetId + '">' + INLINE_ICONS.image + alt + '</span>';
      return '<span class="md-inline-figure" data-inline-ref="' + md.utils.escapeHtml(key) +
        '" data-inline-href="' + md.utils.escapeHtml(src) + '" data-inline-asset="' + assetId + '">' +
        inner +
        '<span class="md-inline-img-badge" data-inline-img-badge="' + md.utils.escapeHtml(key) + '">' + badgeText + '</span></span>';
    }
    var label = md.utils.escapeHtml(word('imageUnavailable')) + (tokens[idx].content ? ' · ' + alt : '');
    if (!entry) return '<span class="md-image-missing">' + label + '</span>';
    return '<span class="md-image-missing md-inline-file is-unavailable" data-inline-ref="' +
      md.utils.escapeHtml(key) + '" data-inline-href="' + md.utils.escapeHtml(src) + '">' + label + '</span>';
  };

  // Serialize the inline tokens, which retain Markdown formatting even inside lists and quotes.
  md.renderer.rules.table_open = function (tokens, idx, options, env, self) {
    var rows = [];
    var separators = [];
    var cells;
    for (var i = idx + 1; tokens[i].type !== 'table_close'; i++) {
      var token = tokens[i];
      if (token.type === 'tr_open') cells = [];
      if (token.type === 'inline') cells.push(token.content.replace(/\|/g, '\\|'));
      if (token.type === 'th_open') {
        var align = token.attrGet('style') || '';
        separators.push(/right/.test(align) ? '---:' : /center/.test(align) ? ':---:' : '---');
      }
      if (token.type === 'tr_close') rows.push('| ' + cells.join(' | ') + ' |');
    }
    rows.splice(1, 0, '| ' + separators.join(' | ') + ' |');
    env.tables.push({markdown: rows.join('\n'), lines: tokens[idx].map});
    return '<div class="table-block"><div class="table-scroll">' + self.renderToken(tokens, idx, options);
  };
  md.renderer.rules.table_close = function (tokens, idx, options, env, self) {
    return self.renderToken(tokens, idx, options) + '</div></div>';
  };

  function blockBar(block, label) {
    var bar = document.createElement('div');
    bar.className = 'blk-bar';
    bar.setAttribute('data-find-skip', '');
    var caption = document.createElement('span');
    caption.textContent = label;
    bar.appendChild(caption);
    block.insertBefore(bar, block.firstChild);
    return bar;
  }

  function iconButton(bar, label, svg, action) {
    var el = document.createElement('button');
    el.type = 'button';
    el.innerHTML = svg;
    el.setAttribute('aria-label', label);
    el.addEventListener('click', action);
    bar.appendChild(el);
    return el;
  }

  function copyBarButton(bar, getText) {
    var timer = 0;
    var el = iconButton(bar, word('copy'), BAR_COPY_ICON, function () {
      post('copy', getText());
      clearTimeout(timer);
      el.classList.add('is-copied');
      el.innerHTML = BAR_CHECK_ICON;
      timer = setTimeout(function () {
        el.classList.remove('is-copied');
        el.innerHTML = BAR_COPY_ICON;
      }, 1500);
    });
    return el;
  }

  function installWideBlocks(markdownTables, limit) {
    var codes = [];
    var tables = [];
    function installCode(block) {
      var pre = block.querySelector('pre');
      var lang = block.dataset.lang;
      var bar = blockBar(block, lang);
      function wrapped() { return block.classList.contains('is-wrapped'); }
      function edges() {
        pre.classList.toggle('fade-left', !wrapped() && pre.scrollLeft > 1);
        pre.classList.toggle('fade-right', !wrapped() && pre.scrollWidth - pre.clientWidth - pre.scrollLeft > 1);
      }
      var toggle = iconButton(bar, word('wrap'), WRAP_ICON, function () {
        toggle.setAttribute('aria-pressed', block.classList.toggle('is-wrapped'));
        edges();
        reportHeight();
      });
      toggle.setAttribute('aria-pressed', wrapped());
      var isManualHtml = block.dataset.htmlPreview === 'manual';
      if (isManualHtml) {
        // Keep the Preview icon constant so aria-pressed="true" highlights Preview mode unambiguously.
        var previewToggle = iconButton(bar, word('previewHtml'), PREVIEW_ICON, function () {
          var previewing = toggleManualHtmlPreview(block, pre);
          previewToggle.setAttribute('aria-label', word(previewing ? 'showHtmlSource' : 'previewHtml'));
          previewToggle.setAttribute('aria-pressed', previewing);
          reportHeight();
        });
        previewToggle.setAttribute('aria-pressed', false);
        addHtmlAnnotateButton(bar, block, function () { return pre.textContent; });
      }
      iconButton(bar, word('expand'), EXPAND_ICON, function () {
        if (isManualHtml && block.classList.contains('is-html-previewing')) {
          var rawIdx = block.getAttribute('data-html-block-index');
          var idx = rawIdx !== null ? parseInt(rawIdx, 10) : 0;
          post('expand', htmlExpandPayload(block, {kind: 'html', title: word('htmlPreview'), text: pre.textContent, blockIndex: isNaN(idx) ? 0 : idx}));
          return;
        }
        post('expand', {kind: 'code', title: lang || word('code'), language: lang, text: pre.textContent, wrapped: wrapped()});
      });
      copyBarButton(bar, function () { return pre.textContent; });
      pre.addEventListener('scroll', edges, {passive: true});
      var item = {block: block, pre: pre, edges: edges, alwaysBar: lang !== 'mermaid' && !isTextLanguage(lang)};
      codes.push(item);
      return item;
    }
    var allHtmlBlocks = Array.prototype.slice.call(content.querySelectorAll('[data-html-preview]'));
    allHtmlBlocks.forEach(function (el, idx) {
      el.setAttribute('data-html-block-index', String(idx));
    });
    content.querySelectorAll('.code-block:not(.mermaid-block):not(.html-preview-block)').forEach(installCode);

    var markdownIndex = 0;
    content.querySelectorAll('.table-block').forEach(function (block) {
      var scroll = block.querySelector('.table-scroll');
      var table = scroll.firstElementChild;
      // Keep only the clean HTML, before card labels or annotation marks can inflate it.
      var html = table.outerHTML;
      var source = block.dataset.htmlTable ? {markdown: block.dataset.htmlTable} : markdownTables[markdownIndex++];
      var gridOnly = table.hasAttribute('data-grid-only');
      var headers = table.tHead && table.tHead.rows.length ? Array.from(table.tHead.rows[0].cells, window.AHMarkdownHtml.columnLabel) : [];
      var cols = Number(block.dataset.cols) || headers.length;
      var body = table.tBodies[0];
      var rows = Number(block.dataset.rows) || (body ? body.rows.length : 0);
      if (body && !gridOnly) Array.prototype.forEach.call(body.rows, function (row) {
        Array.prototype.forEach.call(row.cells, function (td, i) { td.dataset.colLabel = headers[i]; });
      });
      block.dataset.cols = cols;
      block.dataset.rows = rows;
      var size = word('tableSize').replace('%lld', cols).replace('%lld', rows);
      var bar = blockBar(block, size);
      var item = {block: block, table: table, scroll: scroll, cols: cols, gridOnly: gridOnly, manual: false};
      if (rows > 0 && !gridOnly) {
        // Keep the Cards icon constant so aria-pressed="true" highlights Card mode unambiguously.
        var toggle = iconButton(bar, word('card'), CARDS_ICON, function () {
          item.manual = true;
          block.classList.toggle('is-card');
          measureWide();
        });
        item.toggle = toggle;
      }
      iconButton(bar, word('expand'), EXPAND_ICON, function () {
        var payload = {kind: 'table', title: word('table'), cols: cols, rows: rows, gridOnly: gridOnly,
          cardView: block.classList.contains('is-card')};
        var remaining = limit - payload.title.length - source.markdown.length;
        if (remaining >= 0) {
          payload.text = source.markdown;
          if (html.length <= remaining) payload.html = html;
        } else {
          payload.lines = source.lines;
        }
        post('expand', payload);
      });
      copyBarButton(bar, function () { return source.markdown; });
      scroll.addEventListener('scroll', function () {
        block.classList.toggle('scrolled', scroll.scrollLeft > 1);
      }, {passive: true});
      tables.push(item);
    });

    var TABLE_COLGROUP_ATTR = 'data-ah-table-cols';
    var FIT_SHORT_COL_MAX_RATIO = 0.28;
    var FIT_SHORT_COL_MIN_CAP_PX = 120;
    var FIT_CAPPED_COL_MIN_PX = 120;

    function removeTableFitColgroup(table) {
      var existing = table.querySelector('colgroup[' + TABLE_COLGROUP_ATTR + ']');
      if (existing && existing.parentNode === table) existing.parentNode.removeChild(existing);
    }

    function resolveCellCapPx(cell) {
      if (!cell || typeof window.getComputedStyle !== 'function') return 256;
      var style = window.getComputedStyle(cell);
      var raw = style.maxWidth || '';
      if (/px$/.test(raw)) {
        var px = parseFloat(raw);
        if (px > 0) return px;
      }
      if (/em$/.test(raw)) {
        var em = parseFloat(raw);
        var fontSize = /px$/.test(style.fontSize) ? parseFloat(style.fontSize) : 16;
        if (em > 0) return em * fontSize;
      }
      return 256;
    }

    function cubeRoot(x) {
      return typeof Math.cbrt === 'function' ? Math.cbrt(x) : Math.pow(x, 1 / 3);
    }

    // Mirror src/lib/wideBlocks.ts computeFitTableColumnWidths: pin uncapped short columns to
    // min(width, max(120, 28% * containerWidth)), and when >= 2 columns hit cellCap allocate the
    // remaining width via cube-root water-filling (<= true uncapped width, >= 120px floor) while
    // leaving only the widest capped column auto.
    function computeFitTableColumnWidths(colWidths, containerWidth, cellCap, uncappedWidths) {
      if (colWidths.length < 2 || containerWidth <= 0 || cellCap <= 0) return null;
      var capThreshold = cellCap - 1;
      var cappedCount = 0;
      var uncappedCount = 0;
      var capped = [];
      for (var i = 0; i < colWidths.length; i++) {
        var width = colWidths[i];
        if (!(width > 0)) return null;
        var hit = width >= capThreshold;
        capped.push(hit);
        if (hit) cappedCount += 1;
        else uncappedCount += 1;
      }
      if (cappedCount === 0) return null;
      var softCap = Math.max(FIT_SHORT_COL_MIN_CAP_PX, Math.floor(containerWidth * FIT_SHORT_COL_MAX_RATIO));
      if (cappedCount === 1) {
        if (uncappedCount === 0) return null;
        return colWidths.map(function (w, index) {
          return capped[index] ? null : Math.ceil(Math.min(w, softCap));
        });
      }

      var result = new Array(colWidths.length);
      var usedUncapped = 0;
      var cappedIndices = [];
      for (var j = 0; j < colWidths.length; j++) {
        if (capped[j]) {
          result[j] = null;
          cappedIndices.push(j);
        } else {
          var pinned = Math.ceil(Math.min(colWidths[j], softCap));
          result[j] = pinned;
          usedUncapped += pinned;
        }
      }
      var remaining = containerWidth - usedUncapped;
      if (remaining <= 0) return null;

      var natural = {};
      var widestIdx = cappedIndices[0];
      for (var m = 0; m < cappedIndices.length; m++) {
        var cIdx = cappedIndices[m];
        var rawUncapped = uncappedWidths && uncappedWidths[cIdx] > colWidths[cIdx] ? uncappedWidths[cIdx] : colWidths[cIdx];
        natural[cIdx] = Math.max(colWidths[cIdx], rawUncapped);
        if (natural[cIdx] >= natural[widestIdx]) widestIdx = cIdx;
      }

      var active = cappedIndices.slice();
      var allocated = {};
      while (active.length > 0) {
        var sumNatural = 0;
        var weights = [];
        var sumWeights = 0;
        for (var a = 0; a < active.length; a++) {
          var u = natural[active[a]] || 1;
          sumNatural += u;
          var wt = cubeRoot(u);
          weights.push(wt);
          sumWeights += wt;
        }
        if (!(sumWeights > 0)) sumWeights = 1;
        var minShare = Math.min(FIT_CAPPED_COL_MIN_PX, Math.floor(remaining / active.length));
        var lockedAny = false;

        if (active.length > 1 && sumNatural > remaining) {
          var nextActive = [];
          for (var b = 0; b < active.length; b++) {
            var idxB = active[b];
            var shareB = (remaining * weights[b]) / sumWeights;
            var capU = natural[idxB];
            if (shareB >= capU) {
              var pxB = Math.ceil(capU);
              allocated[idxB] = pxB;
              remaining -= pxB;
              lockedAny = true;
            } else {
              nextActive.push(idxB);
            }
          }
          if (lockedAny) {
            active = nextActive;
            continue;
          }
        }

        if (active.length > 1) {
          var nextActive2 = [];
          for (var c = 0; c < active.length; c++) {
            var idxC = active[c];
            var shareC = (remaining * weights[c]) / sumWeights;
            var floorPx = Math.min(natural[idxC], minShare);
            if (shareC < floorPx) {
              var pxC = Math.ceil(floorPx);
              allocated[idxC] = pxC;
              remaining -= pxC;
              lockedAny = true;
            } else {
              nextActive2.push(idxC);
            }
          }
          if (lockedAny) {
            active = nextActive2;
            continue;
          }
        }

        for (var d = 0; d < active.length; d++) {
          allocated[active[d]] = Math.max(1, Math.round((remaining * weights[d]) / sumWeights));
        }
        break;
      }

      for (var f = 0; f < cappedIndices.length; f++) {
        var ci = cappedIndices[f];
        result[ci] = ci === widestIdx ? null : allocated[ci];
      }
      return result;
    }

    function formatFitTableColumnWidth(colWidth, containerWidth) {
      if (containerWidth > 0 && isFinite(containerWidth)) {
        var pct = Math.min(100, (colWidth / containerWidth) * 100);
        return Number(pct.toFixed(4)) + '%';
      }
      return colWidth + 'px';
    }

    function applyTableFitColgroup(table, colWidths, containerWidth) {
      removeTableFitColgroup(table);
      if (!colWidths) return;
      var colgroup = document.createElement('colgroup');
      colgroup.setAttribute(TABLE_COLGROUP_ATTR, '');
      for (var i = 0; i < colWidths.length; i++) {
        var col = document.createElement('col');
        if (colWidths[i] !== null) col.style.width = formatFitTableColumnWidth(colWidths[i], containerWidth);
        colgroup.appendChild(col);
      }
      table.insertBefore(colgroup, table.firstChild);
    }

    // Read natural widths in one layout pass, including blocks already displaying soft wraps.
    function measureWide() {
      tables.forEach(function (t) {
        // Measure the table, not a previous automatic card layout. A manual choice survives resize.
        if (!t.manual) t.block.classList.remove('is-card');
        t.block.classList.remove('is-fit-table', 'is-measuring-uncapped');
        removeTableFitColgroup(t.table);
      });
      content.classList.add('measure-unwrapped');
      var wide = codes.map(function (c) { return c.pre.scrollWidth > c.pre.clientWidth + 1; });
      var dimensions = tables.map(function (t) {
        var card = t.block.classList.contains('is-card');
        var containerWidth = t.scroll.clientWidth;
        // List indentation can leave a fractional width that clientWidth rounds away.
        var percentBasis = t.scroll.getBoundingClientRect().width;
        var overflow = !card && t.scroll.scrollWidth > containerWidth + 1;
        if (!t.manual && t.toggle && t.cols >= 4 && containerWidth > 0 && overflow) {
          var bodySize = parseFloat(window.getComputedStyle(t.block).fontSize) || 17;
          card = containerWidth <= 30 * bodySize;
        }
        var fits = !card && !overflow && containerWidth > 0;
        var cells = !t.gridOnly && t.table.tHead && t.table.tHead.rows[0] ? t.table.tHead.rows[0].cells : null;
        var fitCols = null;
        if (fits && cells && cells.length >= 2) {
          var colWidths = Array.prototype.map.call(cells, function (cell) {
            return cell.getBoundingClientRect().width;
          });
          var cellCap = resolveCellCapPx(cells[0]);
          var cappedCount = 0;
          for (var cIdx = 0; cIdx < colWidths.length; cIdx++) {
            if (colWidths[cIdx] >= cellCap - 1) cappedCount += 1;
          }
          var uncappedWidths = null;
          if (cappedCount >= 2) {
            t.block.classList.add('is-measuring-uncapped');
            try {
              uncappedWidths = Array.prototype.map.call(cells, function (cell) {
                return cell.getBoundingClientRect().width;
              });
            } finally {
              t.block.classList.remove('is-measuring-uncapped');
            }
          }
          fitCols = computeFitTableColumnWidths(colWidths, containerWidth, cellCap, uncappedWidths);
        }
        return {
          card: card,
          bar: card || overflow,
          fits: fits,
          fitCols: fitCols,
          percentBasis: percentBasis,
          sticky: !card && overflow && t.cols >= 3 && cells && cells.length > 0 &&
            cells[0].getBoundingClientRect().width <= containerWidth * 0.35
        };
      });
      content.classList.remove('measure-unwrapped');
      codes.forEach(function (c, i) { c.block.classList.toggle('has-bar', c.alwaysBar || wide[i]); });
      tables.forEach(function (t, i) {
        var card = dimensions[i].card;
        t.block.classList.toggle('is-card', card);
        if (t.toggle) {
          t.toggle.setAttribute('aria-label', word(card ? 'table' : 'card'));
          t.toggle.setAttribute('aria-pressed', card);
        }
        t.block.classList.toggle('has-bar', dimensions[i].bar);
        t.block.classList.toggle('has-sticky-col', dimensions[i].sticky);
        t.block.classList.toggle('is-fit-table', dimensions[i].fits);
        applyTableFitColgroup(t.table, dimensions[i].fits ? dimensions[i].fitCols : null, dimensions[i].percentBasis);
        t.block.measuredWidth = t.block.getBoundingClientRect().width;
        t.table.measuredWidth = t.table.getBoundingClientRect().width;
      });
      codes.forEach(function (c) { c.edges(); });
      reportHeight();
    }
    if (!codes.length && !tables.length && !content.querySelector('.mermaid-block')) return;
    measureWide();
    var observer = new ResizeObserver(function (entries) {
      var changed = false;
      entries.forEach(function (entry) {
        if (entry.target.measuredWidth !== entry.contentRect.width) changed = true;
        entry.target.measuredWidth = entry.contentRect.width;
      });
      if (changed) measureWide();
    });
    codes.concat(tables).forEach(function (item) { observer.observe(item.block); });
    tables.forEach(function (t) { observer.observe(t.table); });
    fitters.push(observer);
    return function showFailedSource(block, reason) {
      block.removeAttribute('data-mermaid-pending');
      block.classList.add('mermaid-error');
      status(block, reason);
      var item = installCode(block);
      observer.observe(block);
      measureWide();
      return function removeSourceTools() {
        observer.unobserve(block);
        codes.splice(codes.indexOf(item), 1);
        item.pre.removeEventListener('scroll', item.edges);
        item.pre.classList.remove('fade-left', 'fade-right');
        block.querySelector('.blk-bar').remove();
        block.classList.remove('mermaid-error', 'is-wrapped');
      };
    };
  }

  // ---- height ----
  var content = null;
  var lastHeight = 0;
  var activeLease = 0;
  var activeRev = 0;

  function measure() {
    return Math.ceil(content.getBoundingClientRect().height);
  }

  function heightPayload(height) {
    return activeLease || activeRev ? { height: height, lease: activeLease, rev: activeRev } : height;
  }

  function reportHeight() {
    if (!content || lastSource === null) return;
    loadVisibleImages();
    var height = measure();
    if (height !== lastHeight) {
      lastHeight = height;
      post('height', heightPayload(height));
    }
  }

  // ---- Mermaid ----
  // One outstanding draw per document. A reply belongs to the render that sent it.
  var diagramQueue = Promise.resolve();
  var MAX_DIAGRAMS = 10;       // the same limits as the desktop popup
  var MAX_SOURCE = 40000;
  var diagramSeq = 0;
  var generation = 0;
  var drawing = 0;             // diagrams of this render that are not done yet
  var fitters = [];

  function status(block, text) {
    var old = block.querySelector('.mermaid-status');
    if (old) old.remove();
    if (!text) return;
    var el = document.createElement('div');
    el.className = 'mermaid-status';
    el.textContent = text;
    el.setAttribute('data-find-skip', '');
    block.insertBefore(el, block.querySelector('pre'));
    return el;
  }

  function fit(canvas, svg, natural) {
    var avail = canvas.clientWidth - 16;
    if (avail <= 0) return;
    // Shrink to the width, but not below 75% (about 12 px text): wider diagrams scroll sideways.
    var scale = Math.max(Math.min(1, avail / natural.w), 0.75);
    var width = Math.ceil(natural.w * scale);
    svg.setAttribute('width', width);
    svg.setAttribute('height', Math.ceil(natural.h * scale));
    svg.style.maxWidth = 'none';
    reportHeight();
  }

  // What a screen reader says for a diagram: the words in it (labels are `text` or, in HTML labels,
  // `foreignObject` elements).
  function describe(svg) {
    var seen = {};
    var words = [];
    Array.prototype.forEach.call(svg.querySelectorAll('text, foreignObject'), function (node) {
      var text = (node.textContent || '').replace(/\s+/g, ' ').trim();
      if (text && !seen[text]) { seen[text] = true; words.push(text); }
    });
    return words.slice(0, 16).join(', ');
  }

  function install(block, svgText) {
    var canvas = document.createElement('div');
    canvas.className = 'mermaid-canvas';
    canvas.innerHTML = svgText;
    var svg = canvas.querySelector('svg');
    block.insertBefore(canvas, block.firstChild);
    block.classList.add('mermaid-rendered');
    block.removeAttribute('data-mermaid-pending');
    status(block, '');
    if (svg) {
      canvas.setAttribute('role', 'img');
      canvas.setAttribute('aria-label', describe(svg));
      var vb = (svg.getAttribute('viewBox') || '').split(/[\s,]+/).map(Number);
      var natural = { w: vb[2] || svg.getBoundingClientRect().width, h: vb[3] || svg.getBoundingClientRect().height };
      var refit = function () { fit(canvas, svg, natural); };
      refit();
      if (typeof ResizeObserver !== 'undefined') {
        var ro = new ResizeObserver(refit);
        ro.observe(canvas);
        fitters.push(ro);
      }
    }
    var bar = blockBar(block, 'Mermaid');
    block.classList.add('has-bar');
    var toggle = iconButton(bar, word('showSource'), SOURCE_ICON, function () {
      var showing = block.classList.toggle('show-source');
      toggle.setAttribute('aria-label', word(showing ? 'showDiagram' : 'showSource'));
      toggle.setAttribute('aria-pressed', showing);
      reportHeight();
    });
    toggle.setAttribute('aria-pressed', false);
    var source = block.querySelector('pre').textContent;
    iconButton(bar, word('expand'), EXPAND_ICON, function () {
      post('expand', {kind: 'mermaid', title: 'Mermaid', text: source, svg: svgText,
        width: natural.w, height: natural.h});
    });
    copyBarButton(bar, function () { return source; });
    reportHeight();
  }

  // Posts `rendered` once the text is laid out and no diagram is still being drawn.
  function settleIfDone(token) {
    if (token !== generation || drawing > 0) return;
    requestAnimationFrame(function () {
      if (token !== generation || drawing > 0) return;
      lastHeight = measure();
      post('rendered', heightPayload(lastHeight));
    });
  }

  function diagramDone(token) {
    if (token !== generation) return;
    drawing -= 1;
    settleIfDone(token);
  }

  function renderDiagrams(root, token, showFailedSource) {
    var blocks = Array.prototype.slice.call(root.querySelectorAll('.mermaid-block[data-mermaid-pending]'));
    if (!blocks.length) return;
    if (!hasHandler('drawDiagram')) {
      blocks.forEach(function (block) { showFailedSource(block, word('unavailable')); });
      return;
    }
    var dark = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
    blocks.forEach(function (block, index) {
      if (index >= MAX_DIAGRAMS) { showFailedSource(block, word('tooMany')); return; }
      var source = block.querySelector('pre').textContent;
      if (source.length > MAX_SOURCE) { showFailedSource(block, word('tooLarge')); return; }
      var removeSourceTools;
      function draw() {
        drawing += 1;
        status(block, word('drawing'));
        diagramQueue = diagramQueue.then(async function () {
          if (token !== generation) return;
          try {
            var svg = await host.invoke('drawDiagram', {
              lease: activeLease, rev: activeRev, id: ++diagramSeq, source: source, dark: dark
            });
            if (token !== generation) return;
            if (removeSourceTools) removeSourceTools();
            install(block, svg);
          } catch (error) {
            if (token !== generation) return;
            if (!removeSourceTools) removeSourceTools = showFailedSource(block, '');
            var retry = document.createElement('button');
            retry.type = 'button';
            retry.textContent = word('retry');
            retry.addEventListener('click', draw, {once: true});
            status(block, word('failed')).appendChild(retry);
          } finally {
            diagramDone(token);
          }
        });
      }
      draw();
    });
  }

  // ---- Sandboxed HTML previews ----
  var HTML_MAX_BYTES = 256 * 1024;
  var HTML_MAX_AUTO = 4;
  var HTML_MIN_HEIGHT = 80;
  var HTML_MAX_HEIGHT = 520;
  var HTML_DEFAULT_HEIGHT = 220;
  // A seamless page (an auto ```html preview) has no frame of its own: it may be as small as its content and grows
  // with it up to a cap; a page taller than the cap scrolls inside its block. Keep these in step with
  // src/lib/htmlSandbox.ts, which draws the same page on the desktop.
  var HTML_SEAMLESS_MIN_HEIGHT = 24;
  var HTML_SEAMLESS_MAX_HEIGHT = 1600;
  // Paint margin around a seamless page: the frame reaches this far past the text column on every side, so a shadow
  // or an outline at the page's edge is not clipped; the page's own padding is the same width.
  var HTML_SEAMLESS_GUTTER = 5;
  var HTML_CSP =
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
    "img-src data:; font-src data:; connect-src 'none'; media-src 'none'; " +
    "object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'";
  var htmlCleanups = [];
  var selectedHtml = null;

  function setSelectedHtml(capture) {
    if (selectedHtml === capture) return;
    selectedHtml = capture;
    post('htmlSelection', { lease: activeLease, rev: activeRev, selected: !!capture });
  }
  var pendingHtmlFrames = {};
  var htmlAnnotateButtons = [];
  var allowsHtmlAnnotations = false;
  var htmlAnnotationCounts = {};

  function clearHtmlPreviews() {
    htmlCleanups.forEach(function (fn) { try { fn(); } catch (_) {} });
    htmlCleanups = [];
    setSelectedHtml(null);
    pendingHtmlFrames = {};
    htmlAnnotateButtons = [];
  }

  function updateHtmlAnnotateButtons() {
    htmlAnnotateButtons.forEach(function (item) {
      var n = Number(htmlAnnotationCounts[String(item.idx)] || 0);
      var visible = allowsHtmlAnnotations || n > 0;
      item.btn.hidden = !visible;
      item.btn.classList.toggle('has-count', n > 0);
      var base = word('annotateHtml');
      item.btn.setAttribute('aria-label', n > 0 ? (base + ' (' + n + ')') : base);
      if (n > 0) {
        item.badge.textContent = String(n);
        item.badge.hidden = false;
      } else {
        item.badge.textContent = '';
        item.badge.hidden = true;
      }
    });
  }

  function addHtmlAnnotateButton(bar, block, getSource) {
    var rawIdx = block.getAttribute('data-html-block-index');
    var idx = rawIdx !== null ? parseInt(rawIdx, 10) : 0;
    if (isNaN(idx)) idx = 0;
    var btn = iconButton(bar, word('annotateHtml'), ANNOTATE_ICON, function () {
      post('expand', htmlExpandPayload(block, {
        kind: 'html',
        title: word('htmlPreview'),
        text: getSource(),
        blockIndex: idx,
        initialTool: 'element'
      }));
    });
    btn.classList.add('html-annotate-btn');
    var badge = document.createElement('span');
    badge.className = 'blk-btn-badge';
    badge.hidden = true;
    btn.appendChild(badge);
    htmlAnnotateButtons.push({ btn: btn, badge: badge, idx: idx });
    updateHtmlAnnotateButtons();
    return btn;
  }

  // ---- Theme tokens of the sandboxed pages ----
  // A page written for an agent host that publishes theme variables (--background, --foreground, --primary,
  // --viz-series-1, --font-size-base, ...) draws itself in the app's own colours and type instead of browser
  // defaults. The names are that convention; the values are this page's own, read when a document is built.
  // src/lib/htmlSandboxTokens.ts does the same on the desktop with the same names and meaning (a test keeps them in step).
  // Only plain values travel into the document; nothing inside the sandbox is ever read back.
  var SANDBOX_FONT_SANS = '-apple-system, "SF Pro Text", system-ui, "Segoe UI", "Helvetica Neue", Arial, "PingFang SC", "Microsoft YaHei", sans-serif';
  var SANDBOX_FONT_MONO = 'ui-monospace, "SF Mono", SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace';
  // Where this page cannot be read (a missing property): the static values of each theme.
  var SANDBOX_TOKENS = {
    light: {
      surface: '#ffffff', text: '#303033', textSecondary: 'rgba(60, 60, 67, 0.6)', link: '#1857c8',
      border: 'rgba(0, 0, 0, 0.08)', controlBorder: 'rgba(60, 60, 67, 0.29)',
      cardBg: 'rgba(0, 0, 0, 0.05)', bgElevated: 'rgba(0, 0, 0, 0.045)',
      accent: '#007aff', orange: '#ff9500', green: '#34c759', greenInk: '#1c9b41', purple: '#af52de', teal: '#2fa8bf',
      fontSans: SANDBOX_FONT_SANS, fontMono: SANDBOX_FONT_MONO, fontSize: '17px',
      radiusSm: '6px', radius: '8px', radiusLg: '10px'
    },
    dark: {
      surface: '#1c1c1e', text: '#dedee2', textSecondary: 'rgba(235, 235, 245, 0.6)', link: '#75b2ff',
      border: 'rgba(255, 255, 255, 0.09)', controlBorder: 'rgba(84, 84, 88, 0.65)',
      cardBg: 'rgba(255, 255, 255, 0.085)', bgElevated: 'rgba(255, 255, 255, 0.08)',
      accent: '#0a84ff', orange: '#ff9f0a', green: '#30d158', greenInk: '#30d158', purple: '#bf5af2', teal: '#4cc3d9',
      fontSans: SANDBOX_FONT_SANS, fontMono: SANDBOX_FONT_MONO, fontSize: '17px',
      radiusSm: '6px', radius: '8px', radiusLg: '10px'
    }
  };
  // The system palette this page has no variable for. `redInk` and `orangeInk` are the steps for text and rules (the
  // semantic --red / --orange): on the light surface the vivid system colours are too pale to read as small text.
  var SANDBOX_SYSTEM_COLORS = {
    light: { red: '#ff3b30', redInk: '#e02e2a', orangeInk: '#e25507', yellow: '#ffcc00', pink: '#ff2d55' },
    dark: { red: '#ff453a', redInk: '#ff453a', orangeInk: '#ff9f0a', yellow: '#ffd60a', pink: '#ff375f' }
  };
  // Which custom property of this page fills which token.
  var SANDBOX_HOST_PROPERTIES = [
    ['text', '--fg'], ['textSecondary', '--fg2'], ['link', '--link'], ['border', '--row-line'],
    ['controlBorder', '--border'], ['cardBg', '--code-bg'], ['green', '--ok'], ['purple', '--note'],
    ['orange', '--wait'], ['fontMono', '--mono']
  ];

  // A value goes into a <style> element of a document handed to an agent's page, so only a plain CSS value is let
  // through. Nothing a real token needs (colours, font lists, lengths) uses these characters.
  function isSafeTokenValue(value) {
    return typeof value === 'string' && value.trim().length > 0 && value.length <= 400 && !/[<>{};\\]|\/\*/.test(value);
  }

  // The tokens as they are in effect on this page. Whatever cannot be read keeps the static value of the theme.
  function readHostTokens(theme) {
    var tokens = {};
    Object.keys(SANDBOX_TOKENS[theme]).forEach(function (key) { tokens[key] = SANDBOX_TOKENS[theme][key]; });
    if (!content || typeof getComputedStyle !== 'function') return tokens;
    var style = getComputedStyle(content);
    SANDBOX_HOST_PROPERTIES.forEach(function (pair) {
      var value = style.getPropertyValue(pair[1]).trim();
      if (isSafeTokenValue(value)) tokens[pair[0]] = value;
    });
    // The surface behind the text is what the app paints under this (transparent) page: the card the message sits
    // on, over the base surface. A page that fills itself with --background then blends into it instead of showing
    // a rectangle of another shade. The expression is resolved to a plain colour in place, on the content element,
    // whose inline background is put back at once (find.js watches the children of this element, not its style).
    var inline = content.style.backgroundColor;
    content.style.backgroundColor = 'var(--table-surface, var(--surface))';
    var surface = getComputedStyle(content).backgroundColor;
    content.style.backgroundColor = inline;
    // (An expression that does not resolve paints nothing: the static surface of the theme stays then.)
    if (isSafeTokenValue(surface) && /^(rgba?|color)\(/i.test(surface) && !/^rgba\(\s*0,\s*0,\s*0,\s*0\s*\)$/i.test(surface)) {
      tokens.surface = surface;
    }
    // The type scale is the one of the message text the page sits in (it follows Dynamic Type).
    var size = document.body ? getComputedStyle(document.body).fontSize : '';
    if (/^\d+(\.\d+)?px$/.test(size)) tokens.fontSize = size;
    return tokens;
  }

  // The custom properties (`--name: value;` declarations, no selector) a sandbox document gets on :root.
  function sandboxTokenDeclarations(theme, t) {
    var system = SANDBOX_SYSTEM_COLORS[theme];
    return [
      '--background: ' + t.surface,
      '--foreground: ' + t.text,
      '--card: ' + t.cardBg,
      '--card-foreground: ' + t.text,
      '--popover: ' + t.surface,
      '--popover-foreground: ' + t.text,
      '--primary: ' + t.accent,
      '--primary-foreground: #ffffff',
      '--secondary: ' + t.bgElevated,
      '--secondary-foreground: ' + t.text,
      '--muted: ' + t.bgElevated,
      '--muted-foreground: ' + t.textSecondary,
      '--accent: color-mix(in srgb, ' + t.accent + ' 14%, transparent)',
      '--accent-foreground: ' + t.text,
      '--destructive: ' + system.redInk,
      '--border: ' + t.border,
      '--input: ' + t.controlBorder,
      '--ring: color-mix(in srgb, ' + t.accent + ' 45%, transparent)',
      '--blue: ' + t.accent,
      '--orange: ' + system.orangeInk,
      '--green: ' + t.greenInk,
      '--red: ' + system.redInk,
      '--purple: ' + t.purple,
      '--yellow: ' + system.yellow,
      '--viz-series-1: ' + t.accent,
      '--viz-series-2: ' + t.orange,
      '--viz-series-3: ' + t.green,
      '--viz-series-4: ' + t.purple,
      '--viz-series-5: ' + system.pink,
      '--viz-series-6: ' + t.teal,
      '--link: ' + t.link,
      '--font-sans: ' + t.fontSans,
      '--font-mono: ' + t.fontMono,
      '--font-size-base: ' + t.fontSize,
      '--radius: ' + t.radius,
      '--radius-sm: ' + t.radiusSm,
      '--radius-lg: ' + t.radiusLg
    ].join('; ') + ';';
  }

  // A page's measured height by a cheap digest of its source: a seamless page that is built again (a theme change, the
  // message is drawn again) starts at the height it had instead of jumping from the default.
  var MAX_REMEMBERED_HEIGHTS = 64;
  var rememberedHtmlHeights = {};
  var rememberedHtmlOrder = [];

  function sourceHeightKey(source) {
    var hash = 5381;
    for (var i = 0; i < source.length; i += 1) hash = ((hash << 5) + hash + source.charCodeAt(i)) | 0;
    return source.length + ':' + (hash >>> 0).toString(36);
  }

  function rememberHtmlHeight(key, height) {
    var at = rememberedHtmlOrder.indexOf(key);
    if (at >= 0) rememberedHtmlOrder.splice(at, 1);
    rememberedHtmlOrder.push(key);
    rememberedHtmlHeights[key] = height;
    if (rememberedHtmlOrder.length > MAX_REMEMBERED_HEIGHTS) delete rememberedHtmlHeights[rememberedHtmlOrder.shift()];
  }

  function clampHtmlHeight(value, seamless) {
    var min = seamless ? HTML_SEAMLESS_MIN_HEIGHT : HTML_MIN_HEIGHT;
    var max = seamless ? HTML_SEAMLESS_MAX_HEIGHT : HTML_MAX_HEIGHT;
    return Math.max(min, Math.min(max, Math.ceil(value)));
  }

  // The canvas colour a page reports, as the browser serialises a resolved colour: `rgb(r, g, b)` with channels of
  // 0-255. The value ends up in the host's own style, so anything else is refused and a number is written out again.
  function paperColor(value) {
    var match = /^rgb\((\d{1,3}), (\d{1,3}), (\d{1,3})\)$/.exec(String(value).trim());
    if (!match) return '';
    var channels = [Number(match[1]), Number(match[2]), Number(match[3])];
    for (var i = 0; i < channels.length; i += 1) if (channels[i] > 255) return '';
    return 'rgb(' + channels.join(', ') + ')';
  }

  // What the full-screen reader is told about an html block it is asked to open. The expanded view of an automatic
  // preview keeps the look the message gave it: the app's colours and type, with the very variables the page was
  // published (`tokens`) and the scheme they were read in (`dark`). Anything else opens as the page was written.
  function htmlExpandPayload(block, payload) {
    if (!block || block.getAttribute('data-html-preview') !== 'auto') return payload;
    var dark = !!(window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
    var theme = dark ? 'dark' : 'light';
    payload.preview = 'auto';
    payload.dark = dark;
    payload.tokens = sandboxTokenDeclarations(theme, readHostTokens(theme));
    return payload;
  }

  // `seamless` is the look of an auto preview: no frame of its own, the message's own type and colours, and a height
  // that follows the content. Otherwise (the card of a manual preview) the page is drawn the way it was written: the
  // document sets no colour scheme and no text, link or background colour of its own, so what the page leaves unset is
  // the browser's, whatever the window's theme; a page that brings its own scheme is drawn in it. Both get the tokens.
  // A card is on paper: white, or the dark canvas for a page that declares a dark scheme and leaves its canvas to the
  // browser. This web view is transparent, so the browser paints no canvas for the frame; the page reports the colour
  // its own scheme gives it and the host backs the frame with it (see mountSandboxedHtmlCanvas).
  function buildSandboxedHtml(source, dark, nonce, seamless) {
    var theme = dark ? 'dark' : 'light';
    var tokens = sandboxTokenDeclarations(theme, readHostTokens(theme));
    var vars = dark
      ? '--ah-bg:#1e1e20;--ah-surface:#28282c;--ah-text:rgba(255,255,255,0.92);--ah-muted:rgba(255,255,255,0.58);--ah-border:rgba(255,255,255,0.12);--ah-accent:#0a84ff;'
      : '--ah-bg:#ffffff;--ah-surface:#f5f5f7;--ah-text:rgba(29,29,31,0.92);--ah-muted:rgba(29,29,31,0.58);--ah-border:rgba(0,0,0,0.10);--ah-accent:#007aff;';
    var css = ':root{' + (seamless ? 'color-scheme:' + theme + ';' : '') + vars + ' ' + tokens + '}' + (seamless
      // The page takes the message's own type, colours and link colour; its background stays transparent so the
      // message shows through. `overflow-y` stays hidden until the page outgrows the cap (see the bridge).
      ? ':where(html,body){background:transparent;color:var(--foreground);font-family:var(--font-sans);font-size:var(--font-size-base);line-height:1.5;height:auto;min-height:0;}' +
        ':where(html){overflow-y:hidden;}' +
        ':where(body){display:flow-root;margin:0;padding:' + HTML_SEAMLESS_GUTTER + 'px;}:where(a){color:var(--link);}'
      : ':where(html,body){font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text","PingFang SC",sans-serif;line-height:1.5;height:auto;min-height:0;}' +
        ':where(body){display:flow-root;margin:0;padding:12px;}');
    // A seamless page has no scrollbar of its own until it is taller than its block can grow.
    var scrollCap = seamless
      ? 'if(document.documentElement)document.documentElement.style.overflowY=h>' + HTML_SEAMLESS_MAX_HEIGHT + '?"auto":"hidden";'
      : '';
    // The probe is read from the page's own root, so it answers for the scheme the page ends up with; `important`
    // keeps the page's own rules from recolouring it. A seamless page has no paper, so it has no canvas to report.
    var canvasReport = seamless ? ''
      : 'var lc="";function rc(){if(!document.documentElement)return;var p=document.createElement("ah-canvas-probe");' +
        'p.style.setProperty("display","none","important");p.style.setProperty("color","Canvas","important");' +
        'document.documentElement.appendChild(p);var c=getComputedStyle(p).color;document.documentElement.removeChild(p);' +
        'if(c&&c!==lc){lc=c;P({type:"ah-html-canvas",nonce:N,color:c},"*");}}' +
        'function sc(){rc();if(typeof matchMedia==="function"){var q=matchMedia("(prefers-color-scheme: dark)");' +
        'if(typeof q.addEventListener==="function")q.addEventListener("change",rc);}}' +
        'if(document.readyState==="loading")document.addEventListener("DOMContentLoaded",sc,{once:true});else sc();';
    var bridge = '(function(){"use strict";var N=' + JSON.stringify(nonce) + ';' +
      'var P=window.parent&&window.parent!==window?window.parent.postMessage.bind(window.parent):function(){};' +
      'if(document.documentElement)document.documentElement.setAttribute("data-theme",' + JSON.stringify(theme) + ');' +
      'document.addEventListener("click",function(e){var t=e.target;if(!t||!t.closest)return;var a=t.closest("a[href]");if(!a)return;' +
      'var h=(a.getAttribute("href")||"").trim();if(!h){e.preventDefault();return;}' +
      'if(h.charAt(0)==="#"){e.preventDefault();var id=h.slice(1);try{id=decodeURIComponent(id);}catch(_){}var d=document.getElementById(id);if(d&&d.scrollIntoView)d.scrollIntoView({behavior:"smooth",block:"nearest"});return;}' +
      'e.preventDefault();if(!e.isTrusted)return;if(/^(https?:|mailto:)/i.test(h))P({type:"ah-html-open-link",nonce:N,href:h},"*");},true);' +
      'var lh=0;function rh(){if(!document.body)return;var s=getComputedStyle(document.body);var m=(parseFloat(s.marginTop)||0)+(parseFloat(s.marginBottom)||0);' +
      'var sh=document.compatMode==="CSS1Compat"?(document.body.scrollHeight||0):0;' +
      'var h=Math.ceil(Math.max(document.body.getBoundingClientRect().height+m,sh));' + scrollCap +
      'if(h>0&&h!==lh){lh=h;P({type:"ah-html-height",nonce:N,height:h},"*");}}' +
      'function start(){rh();if(typeof ResizeObserver!=="undefined"&&document.body){new ResizeObserver(rh).observe(document.body);}window.addEventListener("load",rh);setTimeout(rh,50);}' +
      'if(document.readyState==="loading")document.addEventListener("DOMContentLoaded",start,{once:true});else start();' + canvasReport + '})();';
    // The card is searched by the page's find (find.js), through a runtime of its own inside the frame.
    var find = window.AHFind ? '<script>' + window.AHFind.bootstrap(nonce, theme) + '</script>' : '';
    var selection = '';
    if (allowsHtmlAnnotations && window.initAskHumanHtmlAnnotator) {
      selection = '<script>(' + window.initAskHumanHtmlAnnotator.toString() + ')({nonce:' +
        JSON.stringify(nonce) + ',isIos:true,selectionOnly:true,post:function(m){parent.postMessage(m,"*");}});</script>';
    }
    var inject = '<meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="' + HTML_CSP + '">' +
      '<meta name="referrer" content="no-referrer"><meta name="viewport" content="width=device-width,initial-scale=1">' +
      (seamless ? '<meta name="color-scheme" content="' + theme + '">' : '') +
      '<style>' + css + '</style><script>' + bridge + '</script>' + find + selection;
    var headMatch = /<head\b[^>]*>/i.exec(source);
    if (headMatch) {
      var idx = headMatch.index + headMatch[0].length;
      return source.slice(0, idx) + '\n' + inject + '\n' + source.slice(idx);
    }
    var htmlMatch = /<html\b[^>]*>/i.exec(source);
    if (htmlMatch) {
      var hidx = htmlMatch.index + htmlMatch[0].length;
      return source.slice(0, hidx) + '\n<head>' + inject + '</head>\n' + source.slice(hidx);
    }
    return '<!doctype html><html data-theme="' + theme + '"><head>' + inject + '</head><body>' + source + '</body></html>';
  }

  function utf8ToBase64(value) {
    if (typeof TextEncoder !== 'undefined') {
      var bytes = new TextEncoder().encode(value);
      var binary = '';
      var chunk = 0x2000;
      for (var i = 0; i < bytes.length; i += chunk) {
        binary += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
      }
      return btoa(binary);
    }
    return btoa(unescape(encodeURIComponent(value)));
  }

  function mountSandboxedHtmlCanvas(source, dark, block, seamless) {
    var canvas = document.createElement('div');
    canvas.className = 'html-preview-canvas';
    var heightKey = seamless ? sourceHeightKey(source) : '';
    var iframe = null;
    var nonce = '';
    var lastLinkAt = 0;
    var capturing = false;

    function capture() {
      capturing = true;
      iframe.contentWindow.postMessage({ type: 'ah-html-capture-selection', nonce: nonce }, '*');
    }

    function onMessage(event) {
      if (!iframe || event.source !== iframe.contentWindow) return;
      var data = event.data;
      if (!data || typeof data !== 'object' || data.nonce !== nonce) return;
      if (data.type === 'ah-html-selection-state' && allowsHtmlAnnotations) {
        if (data.hasSelection) setSelectedHtml(capture);
        else if (selectedHtml === capture) setSelectedHtml(null);
      } else if (data.type === 'ah-html-pick-text' && capturing && allowsHtmlAnnotations) {
        capturing = false;
        setSelectedHtml(null);
        post('expand', htmlExpandPayload(block, { kind: 'html', title: word('htmlPreview'), text: source,
          blockIndex: Number(block.getAttribute('data-html-block-index')), selection: data }));
      } else if (data.type === 'ah-html-height' && typeof data.height === 'number' && isFinite(data.height) && data.height > 0) {
        var clamped = clampHtmlHeight(data.height, seamless);
        if (seamless) rememberHtmlHeight(heightKey, clamped);
        iframe.style.height = clamped + 'px';
        reportHeight();
      } else if (data.type === 'ah-html-canvas' && !seamless) {
        iframe.style.backgroundColor = paperColor(data.color);
      } else if (data.type === 'ah-html-open-link' && typeof data.href === 'string') {
        var href = data.href.trim();
        var now = Date.now();
        if (/^(https?:|mailto:)/i.test(href) && now - lastLinkAt >= 400) {
          lastLinkAt = now;
          post('openLink', href);
        }
      }
    }

    function ensureFrame() {
      if (iframe) return;
      nonce = 'ah-' + Math.random().toString(36).slice(2) + '-' + Date.now();
      var doc = buildSandboxedHtml(source, dark, nonce, seamless);
      iframe = document.createElement('iframe');
      iframe.className = 'html-preview-frame';
      iframe.setAttribute('sandbox', 'allow-scripts');
      iframe.setAttribute('referrerpolicy', 'no-referrer');
      iframe.setAttribute('title', word('htmlPreview'));
      // A page that was drawn before starts at the height it had; otherwise the default until it reports its own.
      iframe.style.height = (seamless && rememberedHtmlHeights[heightKey] ? rememberedHtmlHeights[heightKey] : HTML_DEFAULT_HEIGHT) + 'px';
      canvas.appendChild(iframe);
      if (window.AHFind) window.AHFind.cardCreated(iframe, nonce);
      window.addEventListener('message', onMessage);
      if (hasHandler('registerHtml')) {
        var token = 'h' + Math.random().toString(36).slice(2) + Date.now().toString(36);
        pendingHtmlFrames[token] = iframe;
        post('registerHtml', { token: token, html: doc });
      } else {
        iframe.src = 'data:text/html;charset=UTF-8;base64,' + utf8ToBase64(doc);
      }
    }

    htmlCleanups.push(function () {
      window.removeEventListener('message', onMessage);
    });
    return { canvas: canvas, ensureFrame: ensureFrame };
  }

  function toggleManualHtmlPreview(block, pre) {
    if (block.classList.contains('is-html-previewing')) {
      block.classList.remove('is-html-previewing');
      return false;
    }
    var existing = block.querySelector('.html-preview-canvas');
    if (existing) {
      block.classList.add('is-html-previewing');
      return true;
    }
    var source = pre ? pre.textContent || '' : '';
    if (!source.trim()) return false;
    var byteLen = typeof TextEncoder !== 'undefined' ? new TextEncoder().encode(source).length : source.length * 2;
    if (byteLen > HTML_MAX_BYTES) {
      if (!block.querySelector('.html-preview-status')) {
        var errEl = document.createElement('div');
        errEl.className = 'html-preview-status';
        errEl.textContent = word('htmlTooLarge');
        block.appendChild(errEl);
      }
      return false;
    }
    var dark = !!(window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
    var mounted = mountSandboxedHtmlCanvas(source, dark, block, false);
    block.insertBefore(mounted.canvas, pre);
    mounted.ensureFrame();
    block.classList.add('is-html-previewing');
    return true;
  }

  function renderHtmlPreviews(root) {
    var blocks = Array.prototype.slice.call(root.querySelectorAll('.html-preview-block[data-html-preview="auto"]'));
    if (!blocks.length) return;
    var dark = !!(window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
    blocks.forEach(function (block, index) {
      var pre = block.querySelector('pre');
      var source = pre ? pre.textContent || '' : '';
      if (!source.trim()) return;
      var byteLen = typeof TextEncoder !== 'undefined' ? new TextEncoder().encode(source).length : source.length * 2;
      if (byteLen > HTML_MAX_BYTES) {
        var errEl = document.createElement('div');
        errEl.className = 'html-preview-status';
        errEl.textContent = word('htmlTooLarge');
        block.appendChild(errEl);
        return;
      }
      var overLimit = index >= HTML_MAX_AUTO;
      var mounted = mountSandboxedHtmlCanvas(source, dark, block, true);

      block.insertBefore(mounted.canvas, block.firstChild);
      block.classList.add('html-preview-rendered', 'is-seamless', 'has-bar');
      var noticeEl = null;
      if (overLimit) {
        block.classList.add('show-source');
        noticeEl = document.createElement('div');
        noticeEl.className = 'html-preview-status';
        noticeEl.textContent = word('htmlTooMany');
        block.appendChild(noticeEl);
      } else {
        mounted.ensureFrame();
      }

      var bar = blockBar(block, word('htmlPreview'));
      // Keep the Source icon constant so aria-pressed="true" highlights Source mode unambiguously.
      var toggle = iconButton(bar, word(overLimit ? 'showHtmlPreview' : 'showHtmlSource'), SOURCE_ICON, function () {
        var showingSource = block.classList.toggle('show-source');
        if (!showingSource) {
          mounted.ensureFrame();
          if (noticeEl) { noticeEl.remove(); noticeEl = null; }
        }
        toggle.setAttribute('aria-label', word(showingSource ? 'showHtmlPreview' : 'showHtmlSource'));
        toggle.setAttribute('aria-pressed', showingSource);
        reportHeight();
      });
      toggle.setAttribute('aria-pressed', overLimit);
      addHtmlAnnotateButton(bar, block, function () { return source; });
      iconButton(bar, word('expand'), EXPAND_ICON, function () {
        var rawIdx = block.getAttribute('data-html-block-index');
        var idx = rawIdx !== null ? parseInt(rawIdx, 10) : 0;
        post('expand', htmlExpandPayload(block, {kind: 'html', title: word('htmlPreview'), text: source, blockIndex: isNaN(idx) ? 0 : idx}));
      });
      copyBarButton(bar, function () { return source; });
      reportHeight();
    });
  }

  function localImagePath(path) {
    return path && (drivePath.test(path) || !/^(?:[a-z][a-z\d+.-]*:|[~\\?#]|\/\/)/i.test(path));
  }

  // A WebView is as tall as the entire document. Its own viewport cannot tell
  // which images the outer native ScrollView actually reveals.
  function loadVisibleImages() {
    if (!pendingImages.length || imageViewport[0] >= imageViewport[1]) return;
    pendingImages = pendingImages.filter(function (node) {
      var r = node.getBoundingClientRect();
      if (!r.height || r.top >= imageViewport[1] || r.bottom <= imageViewport[0]) return true;
      showDocumentImage(node, generation);
      return false;
    });
  }

  function thumbnail(href) {
    if (!thumbnails.has(href)) {
      var request = host.invoke('documentThumbnail', {
        lease: activeLease, rev: activeRev, href: href
      });
      thumbnails.set(href, Promise.resolve(request).catch(function () { return null; }));
    }
    return thumbnails.get(href);
  }

  async function showDocumentImage(node, token) {
    var path = node.dataset.imagePath;
    var fallback = node.dataset.imageFallback;
    var thumb = await thumbnail(path);
    if (token !== generation) return;
    if (!thumb && path !== fallback) {
      path = fallback;
      thumb = await thumbnail(path);
      if (token !== generation) return;
    }
    if (!thumb) {
      node.className = 'md-image-missing';
      node.textContent = word('imageUnavailable') + ' · ' + node.textContent;
    } else {
      var img = document.createElement('img');
      img.className = 'md-inline-img';
      img.alt = node.textContent;
      img.addEventListener('load', function () {
        node.setAttribute('role', 'button');
        node.setAttribute('aria-label', img.alt);
        reportHeight();
      });
      img.src = 'data:image/jpeg;base64,' + thumb;
      node.className = 'md-inline-figure';
      node.dataset.inlineRef = inlineRefKey(path);
      node.dataset.inlineHref = path;
      node.replaceChildren(img);
    }
    reportHeight();
  }

  function clearInlineImages() {
    pendingImages = [];
    thumbnails.clear();
    if (inlineImageObserver) {
      inlineImageObserver.disconnect();
      inlineImageObserver = null;
    }
    requestedInlineImages = {};
    inlineLinkStack = [];
  }

  function installInlineImages(root) {
    pendingImages = Array.from(root.querySelectorAll('.md-document-image'));
    loadVisibleImages();
    var targets = Array.prototype.slice.call(root.querySelectorAll('.md-inline-figure[data-inline-asset]'));
    if (!targets.length) return;
    targets.forEach(function (fig) {
      var img = fig.querySelector('img.md-inline-img');
      if (img) {
        img.addEventListener('load', function () { requestAnimationFrame(reportHeight); });
      }
    });
    if (!inlineAutoUpgrade) return;
    function requestUpgrade(assetId) {
      if (!assetId || requestedInlineImages[assetId]) return;
      requestedInlineImages[assetId] = true;
      post('loadInlineImage', { assetId: assetId, lease: activeLease, rev: activeRev });
    }
    if (typeof IntersectionObserver !== 'undefined') {
      inlineImageObserver = new IntersectionObserver(function (entries) {
        entries.forEach(function (entry) {
          if (!entry.isIntersecting) return;
          var assetId = entry.target.getAttribute('data-inline-asset');
          inlineImageObserver.unobserve(entry.target);
          requestUpgrade(assetId);
        });
      }, { rootMargin: '200px 0px' });
      targets.forEach(function (fig) { inlineImageObserver.observe(fig); });
    } else {
      targets.forEach(function (fig) { requestUpgrade(fig.getAttribute('data-inline-asset')); });
    }
  }

  // ---- the app's entry ----
  var lastSource = null;
  var lastOptions = null;

  window.AH = {
    render: function (source, options) {
      try {
        options = options || {};
        activeLease = typeof options.lease === 'number' ? options.lease : 0;
        activeRev = typeof options.rev === 'number' ? options.rev : 0;
        lastSource = source;
        // Exclude notes/pending from theme-redraw options so notes.js keeps its live annotations.
        allowsHtmlAnnotations = !!options.allowsHtmlAnnotations;
        htmlAnnotationCounts = (options.htmlAnnotationCounts && typeof options.htmlAnnotationCounts === 'object')
          ? options.htmlAnnotationCounts
          : {};
        inlineMap = (options.inlineMap && typeof options.inlineMap === 'object') ? options.inlineMap : {};
        attachmentLinks = !!options.attachmentLinks;
        projectFileLinks = !!options.projectFileLinks;
        imageViewport = options.viewport || [0, 0];
        darkImages = !!options.dark;
        inlineAutoUpgrade = !!options.inlineAutoUpgrade;
        todoRefs = (options.todoRefs && typeof options.todoRefs === 'object') ? options.todoRefs : {};
        agentRefs = (options.agentRefs && typeof options.agentRefs === 'object') ? options.agentRefs : {};
        lastOptions = {
          strings: options.strings,
          tableSurface: options.tableSurface,
          blockLimit: options.blockLimit,
          lease: activeLease,
          rev: activeRev,
          allowsHtmlAnnotations: allowsHtmlAnnotations,
          htmlAnnotationCounts: htmlAnnotationCounts,
          inlineMap: inlineMap,
          attachmentLinks: attachmentLinks,
          projectFileLinks: projectFileLinks,
          viewport: imageViewport,
          dark: darkImages,
          inlineAutoUpgrade: inlineAutoUpgrade,
          todoRefs: todoRefs,
          agentRefs: agentRefs
        };
        strings = options.strings || DEFAULT_STRINGS;
        content = document.getElementById('content');
        content.style.setProperty('--table-surface', options.tableSurface || '');
        generation += 1;
        drawing = 0;
        lastHeight = -1;
        fitters.forEach(function (ro) { ro.disconnect(); });
        fitters = [];
        stopHighlightWatchers();
        clearHtmlPreviews();
        clearInlineImages();
        var env = {tables: []};
        var prevBudget = activeHighlightBudget;
        activeHighlightBudget = { remaining: DOCUMENT_HIGHLIGHT_SPAN_BUDGET };
        try {
          agentLabels = new WeakMap();
          content.innerHTML = md.render(String(source), env);
          content.querySelectorAll('a.md-agent-ref').forEach(el => {
            const liveTitle = el.getAttribute('data-live-title') || '';
            const plainFallback = el.childNodes.length === 1 && el.firstChild.nodeType === 3 ? el.firstChild.nodeValue : null;
            agentLabels.set(el, { fallback: el.innerHTML, plainFallback, liveTitle });
            if (liveTitle) {
              el.removeAttribute('data-live-title');
              if (plainFallback !== liveTitle) el.textContent = liveTitle;
            }
          });
        } finally {
          activeHighlightBudget = prevBudget;
        }
        var showFailedSource = installWideBlocks(env.tables, options.blockLimit || 1000000);
        installInlineImages(content);
        renderHtmlPreviews(content);
        renderDiagrams(content, generation, showFailedSource);
        var token = generation;
        requestAnimationFrame(function () {
          if (token !== generation) return;
          reportHeight();
          // Ordinary Markdown has no pending Mermaid diagrams: settle in this same frame instead of
          // paying a second nested requestAnimationFrame latency.
          if (drawing === 0) {
            lastHeight = measure();
            post('rendered', heightPayload(lastHeight));
          }
        });
      } catch (error) {
        post('failed', String(error));
      }
      return 1;
    },
    refreshInlineImage: function (assetId, version) {
      if (!content || !assetId) return 0;
      var figures = content.querySelectorAll('.md-inline-figure[data-inline-asset]');
      var updated = 0;
      for (var i = 0; i < figures.length; i++) {
        var fig = figures[i];
        if (fig.getAttribute('data-inline-asset') !== assetId) continue;
        var nextSrc = inlineImageBase + encodeURIComponent(assetId) + '?v=' + String(version || 1);
        var img = fig.querySelector('img.md-inline-img');
        if (img) {
          img.src = nextSrc;
        } else {
          var placeholder = fig.querySelector('.md-inline-img-placeholder');
          var newImg = document.createElement('img');
          newImg.className = 'md-inline-img';
          newImg.setAttribute('data-inline-asset', assetId);
          newImg.alt = placeholder ? placeholder.textContent : 'Image';
          newImg.addEventListener('load', function () { requestAnimationFrame(reportHeight); });
          newImg.src = nextSrc;
          if (placeholder) fig.replaceChild(newImg, placeholder);
          else fig.insertBefore(newImg, fig.firstChild);
        }
        updated += 1;
      }
      return updated;
    },
    setInlineBadges: function (counts) {
      counts = (counts && typeof counts === 'object') ? counts : {};
      Object.keys(inlineMap).forEach(function (k) {
        inlineMap[k].annotationCount = counts[k] || 0;
      });
      if (lastOptions) lastOptions.inlineMap = inlineMap;
      if (!content) return 0;
      var linkBadges = content.querySelectorAll('[data-inline-badge]');
      for (var i = 0; i < linkBadges.length; i++) {
        var el = linkBadges[i];
        var key = el.getAttribute('data-inline-badge');
        var c = counts[key] || 0;
        if (c > 0) { el.textContent = String(c); el.hidden = false; }
        else { el.textContent = ''; el.hidden = true; }
      }
      var imgBadges = content.querySelectorAll('[data-inline-img-badge]');
      for (var j = 0; j < imgBadges.length; j++) {
        var iel = imgBadges[j];
        var ikey = iel.getAttribute('data-inline-img-badge');
        var ic = counts[ikey] || 0;
        iel.textContent = ic > 0 ? String(ic) : '';
      }
      return 1;
    },
    imageViewport: function (top, bottom) {
      imageViewport[0] = top;
      imageViewport[1] = bottom;
      loadVisibleImages();
    },
    _inlineRefKey: inlineRefKey,
    _todoRefId: todoRefId,
    _agentRefTarget: agentRefTarget,

    updateAgentRefs: function (next) {
      agentRefs = next && typeof next === 'object' ? next : {};
      if (lastOptions) lastOptions.agentRefs = agentRefs;
      if (!content) return 0;
      let changed = 0;
      let textChanged = false;
      content.querySelectorAll('a.md-agent-ref[data-agent-ref]').forEach(el => {
        const target = agentRefTarget(AGENT_REF_PREFIX + el.getAttribute('data-agent-ref'));
        const { attrs, liveTitle } = agentChip(target);
        const label = agentLabels.get(el);
        let dirty = false;
        for (const [name, value] of Object.entries(attrs)) {
          if (el.getAttribute(name) === value) continue;
          if (value === null) el.removeAttribute(name);
          else el.setAttribute(name, value);
          dirty = true;
        }
        if (label.liveTitle !== liveTitle) {
          const currentPlain = el.childNodes.length === 1 && el.firstChild.nodeType === 3 ? el.firstChild.nodeValue : null;
          if (liveTitle) {
            if (currentPlain !== liveTitle) {
              el.textContent = liveTitle;
              textChanged = true;
              dirty = true;
            }
          } else if (label.plainFallback === null || currentPlain !== label.plainFallback) {
            el.innerHTML = label.fallback;
            textChanged = true;
            dirty = true;
          }
          label.liveTitle = liveTitle;
        }
        if (dirty) changed++;
      });
      if (textChanged && typeof window.AH._syncNotes === 'function') window.AH._syncNotes();
      if (changed) reportHeight();
      return changed;
    },
    mountHtml: function (token) {
      var frame = pendingHtmlFrames[token];
      if (!frame) return 0;
      delete pendingHtmlFrames[token];
      frame.src = htmlSandboxBase + token;
      return 1;
    },
    captureHtmlSelection: function () {
      if (allowsHtmlAnnotations && selectedHtml) selectedHtml();
    },
    setHtmlAnnotationState: function (allows, counts) {
      if (!allows) setSelectedHtml(null);
      allowsHtmlAnnotations = !!allows;
      htmlAnnotationCounts = (counts && typeof counts === 'object') ? counts : {};
      if (lastOptions) {
        lastOptions.allowsHtmlAnnotations = allowsHtmlAnnotations;
        lastOptions.htmlAnnotationCounts = htmlAnnotationCounts;
      }
      updateHtmlAnnotateButtons();
      return 1;
    },
    reset: function () {
      generation += 1;
      stopHighlightWatchers();
      diagramQueue = Promise.resolve();
      drawing = 0;
      lastHeight = -1;
      activeLease = 0;
      activeRev = 0;
      lastSource = null;
      lastOptions = null;
      fitters.forEach(function (ro) { ro.disconnect(); });
      fitters = [];
      clearHtmlPreviews();
      clearInlineImages();
      inlineMap = {};
      attachmentLinks = false;
      projectFileLinks = false;
      inlineAutoUpgrade = false;
      todoRefs = {};
      agentRefs = {};
      agentLabels = new WeakMap();
      content = document.getElementById('content');
      if (content) content.innerHTML = '';
      if ((window.scrollX || window.scrollY) && typeof window.scrollTo === 'function') window.scrollTo(0, 0);
      return 1;
    }
  };

  // Inline local links & inline images open the native viewer directly (bypassing browser link prompt).
  document.addEventListener('click', function (event) {
    var inlineTarget = event.target.closest && event.target.closest('[data-inline-ref]');
    if (inlineTarget) {
      event.preventDefault();
      event.stopPropagation();
      var rect = inlineTarget.getBoundingClientRect ? inlineTarget.getBoundingClientRect() : null;
      post('openInlineAsset', {
        lease: activeLease, rev: activeRev,
        refKey: inlineTarget.getAttribute('data-inline-ref') || '',
        href: inlineTarget.getAttribute('data-inline-href') || '',
        rect: rect ? { x: rect.left, y: rect.top, width: rect.width, height: rect.height } : null
      });
      return;
    }
    var button = event.target.closest && event.target.closest('.code-copy');
    if (!button) return;
    var code = button.closest('.code-block').querySelector('code');
    post('copy', code ? code.textContent : '');
    button.classList.add('copied');
    setTimeout(function () { button.classList.remove('copied'); }, 1500);
  });

  // The page height follows its content (text reflow, images, diagrams).
  window.addEventListener('DOMContentLoaded', function () {
    content = document.getElementById('content');
    if (typeof ResizeObserver !== 'undefined') {
      new ResizeObserver(function () { requestAnimationFrame(reportHeight); }).observe(content);
    }
    // A change of the light or dark look draws everything again (the diagrams' colors are part of them).
    if (window.matchMedia) {
      var query = window.matchMedia('(prefers-color-scheme: dark)');
      var changed = function () { if (lastSource !== null) window.AH.render(lastSource, lastOptions); };
      if (query.addEventListener) query.addEventListener('change', changed);
    }
    // Wait briefly for the bundled WASM syntax highlighter (typically <10 ms) so the first render
    // already paints highlighted code blocks without a flash, while capping wait time on slow devices.
    Promise.race([
      codeHighlightReady,
      new Promise(function (resolve) { setTimeout(resolve, 250); })
    ]).then(function () { post('ready', 1); }, function () { post('ready', 1); });
  });
})();
