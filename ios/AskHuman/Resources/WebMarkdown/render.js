/* The Markdown renderer of the phone: the same markdown-it setup as the Mac popup (src/lib/markdown.ts:
   html off, linkify on, breaks on), code blocks with a copy button, and Mermaid diagrams drawn by the
   bundled library (loaded only when the text has a diagram).

   The app drives the page with `AH.render(source, { strings })` and hears back through script messages:
     ready     the page can render
     height    the content's height in points, whenever it changes
     rendered  the content's height once the text is laid out and every diagram is drawn (or given up on)
     copy      the text of a code block whose button was tapped
     expand    a block to open in the fullscreen reader
     failed    the page cannot be used; the app draws the text itself
   The page has no other way to reach the app. */
(function () {
  'use strict';

  function post(name, payload) {
    try { window.webkit.messageHandlers[name].postMessage(payload); } catch (e) { /* not in the app */ }
  }

  if (typeof window.markdownit !== 'function') {
    window.addEventListener('DOMContentLoaded', function () { post('failed', 'markdown-it is missing'); });
    return;
  }

  var md = window.markdownit({ html: false, linkify: true, breaks: true });

  // Words the page shows itself. The app passes them in the phone's language; these are the fallback.
  var DEFAULT_STRINGS = {
    copy: 'Copy', wrap: 'Wrap', expand: 'Expand', card: 'Card', table: 'Table',
    code: 'Code', tableSize: '%lld × %lld',
    showSource: 'Show Mermaid source',
    showDiagram: 'Show diagram',
    drawing: 'Rendering diagram\u2026',
    tooMany: 'Diagram limit reached; showing source',
    tooLarge: 'Diagram exceeds the safety limit; showing source',
    failed: 'Diagram could not be rendered; showing source',
    unavailable: 'Diagrams cannot be drawn here; showing source',
    htmlPreview: 'HTML preview',
    annotateHtml: 'Annotate',
    previewHtml: 'Preview HTML',
    showHtmlSource: 'Show HTML source',
    showHtmlPreview: 'Show HTML preview',
    htmlTooLarge: 'HTML preview exceeds the 256 KB safety limit; showing source',
    htmlTooMany: 'Auto-preview limit reached; tap Preview to render'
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
  function shouldDefaultWrap(language, text) {
    var lang = (language || '').trim().toLowerCase().split(/\s+/, 1)[0];
    if (lang && !/^(text|txt|plain|plaintext|markdown|md|log|output|prompt|quote|note|doc)$/.test(lang)) return false;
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
    var info = tokens[idx].info || '';
    var lang = info.trim().toLowerCase().split(/\s+/, 1)[0];
    return wrapCodeBlock(defaultFence(tokens, idx, options, env, self), lang, tokens[idx].content, htmlFenceMode(info));
  };
  var defaultCodeBlock = md.renderer.rules.code_block.bind(md.renderer);
  md.renderer.rules.code_block = function (tokens, idx, options, env, self) {
    return wrapCodeBlock(defaultCodeBlock(tokens, idx, options, env, self), '', tokens[idx].content, null);
  };

  // Pictures are only shown when they are in the text (data: URLs). The page never goes to the network
  // for one (the Agent's text is not trusted, and a picture would tell its server who is reading), and
  // pictures that are files on the Mac cannot be shown yet: a pill with the description stands in.
  var defaultImage = md.renderer.rules.image.bind(md.renderer);
  md.renderer.rules.image = function (tokens, idx, options, env, self) {
    var src = tokens[idx].attrGet('src') || '';
    if (!/^data:image\//i.test(src)) {
      var alt = md.utils.escapeHtml(tokens[idx].content || 'Image');
      return '<span class="md-image-missing">\uD83D\uDDBC ' + alt + '</span>';
    }
    return defaultImage(tokens, idx, options, env, self);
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
          post('expand', {kind: 'html', title: word('htmlPreview'), text: pre.textContent, blockIndex: isNaN(idx) ? 0 : idx});
          return;
        }
        post('expand', {kind: 'code', title: lang || word('code'), language: lang, text: pre.textContent, wrapped: wrapped()});
      });
      copyBarButton(bar, function () { return pre.textContent; });
      pre.addEventListener('scroll', edges, {passive: true});
      codes.push({block: block, pre: pre, edges: edges, alwaysBar: isManualHtml});
    }
    var allHtmlBlocks = Array.prototype.slice.call(content.querySelectorAll('[data-html-preview]'));
    allHtmlBlocks.forEach(function (el, idx) {
      el.setAttribute('data-html-block-index', String(idx));
    });
    content.querySelectorAll('.code-block:not(.mermaid-block):not(.html-preview-block)').forEach(installCode);

    content.querySelectorAll('.table-block').forEach(function (block, index) {
      var scroll = block.querySelector('.table-scroll');
      var table = scroll.firstElementChild;
      // Keep only the clean HTML, before card labels or annotation marks can inflate it.
      var html = table.outerHTML;
      var source = markdownTables[index];
      var headers = Array.prototype.map.call(table.tHead.rows[0].cells, function (th) { return th.textContent; });
      var body = table.tBodies[0];
      var rows = body ? body.rows.length : 0;
      if (body) Array.prototype.forEach.call(body.rows, function (row) {
        Array.prototype.forEach.call(row.cells, function (td, i) { td.dataset.colLabel = headers[i]; });
      });
      block.dataset.cols = headers.length;
      block.dataset.rows = rows;
      var size = word('tableSize').replace('%lld', headers.length).replace('%lld', rows);
      var bar = blockBar(block, size);
      if (rows > 0) {
        // Keep the Cards icon constant so aria-pressed="true" highlights Card mode unambiguously.
        var toggle = iconButton(bar, word('card'), CARDS_ICON, function () {
          var card = block.classList.toggle('is-card');
          toggle.setAttribute('aria-label', word(card ? 'table' : 'card'));
          toggle.setAttribute('aria-pressed', card);
          measureWide();
        });
        toggle.setAttribute('aria-pressed', false);
      }
      iconButton(bar, word('expand'), EXPAND_ICON, function () {
        var payload = {kind: 'table', title: word('table'), cols: headers.length, rows: rows,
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
      tables.push({block: block, table: table, scroll: scroll, cols: headers.length});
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
        var fontSize = parseFloat(style.fontSize) || 16;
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

    function applyTableFitColgroup(table, colWidths) {
      removeTableFitColgroup(table);
      if (!colWidths) return;
      var colgroup = document.createElement('colgroup');
      colgroup.setAttribute(TABLE_COLGROUP_ATTR, '');
      for (var i = 0; i < colWidths.length; i++) {
        var col = document.createElement('col');
        if (colWidths[i] !== null) col.style.width = colWidths[i] + 'px';
        colgroup.appendChild(col);
      }
      table.insertBefore(colgroup, table.firstChild);
    }

    // Read natural widths in one layout pass, including blocks already displaying soft wraps.
    function measureWide() {
      tables.forEach(function (t) {
        t.block.classList.remove('is-fit-table', 'is-measuring-uncapped');
        removeTableFitColgroup(t.table);
      });
      content.classList.add('measure-unwrapped');
      var wide = codes.map(function (c) { return c.pre.scrollWidth > c.pre.clientWidth + 1; });
      var dimensions = tables.map(function (t) {
        var card = t.block.classList.contains('is-card');
        var containerWidth = t.scroll.clientWidth;
        var overflow = !card && t.scroll.scrollWidth > containerWidth + 1;
        var fits = !card && !overflow && containerWidth > 0;
        var cells = t.table.tHead && t.table.tHead.rows[0] ? t.table.tHead.rows[0].cells : null;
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
          bar: card || overflow,
          fits: fits,
          fitCols: fitCols,
          sticky: !card && overflow && t.cols >= 3 && cells && cells.length > 0 &&
            cells[0].getBoundingClientRect().width <= containerWidth * 0.35
        };
      });
      content.classList.remove('measure-unwrapped');
      codes.forEach(function (c, i) { c.block.classList.toggle('has-bar', c.alwaysBar || wide[i]); });
      tables.forEach(function (t, i) {
        t.block.classList.toggle('has-bar', dimensions[i].bar);
        t.block.classList.toggle('has-sticky-col', dimensions[i].sticky);
        t.block.classList.toggle('is-fit-table', dimensions[i].fits);
        applyTableFitColgroup(t.table, dimensions[i].fits ? dimensions[i].fitCols : null);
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
      installCode(block);
      observer.observe(block);
      measureWide();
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
    var height = measure();
    if (height !== lastHeight) {
      lastHeight = height;
      post('height', heightPayload(height));
    }
  }

  // ---- Mermaid ----
  var mermaidLoad = null;
  function loadMermaid() {
    if (!mermaidLoad) {
      mermaidLoad = new Promise(function (resolve, reject) {
        var script = document.createElement('script');
        script.src = 'mermaid.min.js';
        script.onload = function () { resolve(window.mermaid); };
        script.onerror = function () { reject(new Error('mermaid failed to load')); };
        document.head.appendChild(script);
      });
    }
    return mermaidLoad;
  }

  var MAX_DIAGRAMS = 10;       // the same limits as the Mac popup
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
    block.appendChild(el);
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
    drawing = blocks.length;
    blocks.forEach(function (block) { status(block, word('drawing')); });
    loadMermaid().then(function (mermaid) {
      if (token !== generation) return;
      var dark = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
      mermaid.initialize({
        startOnLoad: false,
        securityLevel: 'strict',
        suppressErrorRendering: true,
        theme: dark ? 'dark' : 'default',
        fontFamily: '-apple-system, "SF Pro Text", sans-serif',
        flowchart: { htmlLabels: false },
        maxTextSize: MAX_SOURCE,
        maxEdges: 400
      });
      var chain = Promise.resolve();
      blocks.forEach(function (block, index) {
        chain = chain.then(function () {
          if (token !== generation) return null;
          if (index >= MAX_DIAGRAMS) { showFailedSource(block, word('tooMany')); return null; }
          var pre = block.querySelector('pre');
          var source = pre ? pre.textContent || '' : '';
          if (source.length > MAX_SOURCE) { showFailedSource(block, word('tooLarge')); return null; }
          diagramSeq += 1;
          return mermaid.render('mmd' + diagramSeq, source).then(function (result) {
            if (token === generation) install(block, result.svg);
          });
        }).catch(function () {
          if (token === generation) showFailedSource(block, word('failed'));
        }).then(function () { diagramDone(token); });
      });
    }, function () {
      if (token !== generation) return;
      blocks.forEach(function (block) { showFailedSource(block, word('unavailable')); });
      reportHeight();
      drawing = 0;
      settleIfDone(token);
    });
  }

  // ---- Sandboxed HTML previews ----
  var HTML_MAX_BYTES = 256 * 1024;
  var HTML_MAX_AUTO = 4;
  var HTML_MIN_HEIGHT = 80;
  var HTML_MAX_HEIGHT = 520;
  var HTML_DEFAULT_HEIGHT = 220;
  var HTML_CSP =
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
    "img-src data:; font-src data:; connect-src 'none'; media-src 'none'; " +
    "object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'";
  var htmlCleanups = [];
  var pendingHtmlFrames = {};
  var htmlAnnotateButtons = [];
  var allowsHtmlAnnotations = false;
  var htmlAnnotationCounts = {};

  function clearHtmlPreviews() {
    htmlCleanups.forEach(function (fn) { try { fn(); } catch (_) {} });
    htmlCleanups = [];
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
      post('expand', {
        kind: 'html',
        title: word('htmlPreview'),
        text: getSource(),
        blockIndex: idx,
        initialTool: 'element'
      });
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

  function buildSandboxedHtml(source, dark, nonce) {
    var theme = dark ? 'dark' : 'light';
    var vars = dark
      ? '--ah-bg:#1e1e20;--ah-surface:#28282c;--ah-text:rgba(255,255,255,0.92);--ah-muted:rgba(255,255,255,0.58);--ah-border:rgba(255,255,255,0.12);--ah-accent:#0a84ff;'
      : '--ah-bg:#ffffff;--ah-surface:#f5f5f7;--ah-text:rgba(29,29,31,0.92);--ah-muted:rgba(29,29,31,0.58);--ah-border:rgba(0,0,0,0.10);--ah-accent:#007aff;';
    var css = ':root{color-scheme:' + theme + ';' + vars + '}' +
      ':where(html,body){background:transparent;color:var(--ah-text);font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text","PingFang SC",sans-serif;line-height:1.5;height:auto;min-height:0;}' +
      ':where(body){display:flow-root;margin:0;padding:12px;}:where(a){color:var(--ah-accent);}';
    var bridge = '(function(){"use strict";var N=' + JSON.stringify(nonce) + ';' +
      'var P=window.parent&&window.parent!==window?window.parent.postMessage.bind(window.parent):function(){};' +
      'if(document.documentElement)document.documentElement.setAttribute("data-theme",' + JSON.stringify(theme) + ');' +
      'document.addEventListener("click",function(e){var t=e.target;if(!t||!t.closest)return;var a=t.closest("a[href]");if(!a)return;' +
      'var h=(a.getAttribute("href")||"").trim();if(!h){e.preventDefault();return;}' +
      'if(h.charAt(0)==="#"){e.preventDefault();var id=h.slice(1);try{id=decodeURIComponent(id);}catch(_){}var d=document.getElementById(id);if(d&&d.scrollIntoView)d.scrollIntoView({behavior:"smooth",block:"nearest"});return;}' +
      'e.preventDefault();if(!e.isTrusted)return;if(/^(https?:|mailto:)/i.test(h))P({type:"ah-html-open-link",nonce:N,href:h},"*");},true);' +
      'var lh=0;function rh(){if(!document.body)return;var s=getComputedStyle(document.body);var m=(parseFloat(s.marginTop)||0)+(parseFloat(s.marginBottom)||0);' +
      'var sh=document.compatMode==="CSS1Compat"?(document.body.scrollHeight||0):0;' +
      'var h=Math.ceil(Math.max(document.body.getBoundingClientRect().height+m,sh));' +
      'if(h>0&&h!==lh){lh=h;P({type:"ah-html-height",nonce:N,height:h},"*");}}' +
      'function start(){rh();if(typeof ResizeObserver!=="undefined"&&document.body){new ResizeObserver(rh).observe(document.body);}window.addEventListener("load",rh);setTimeout(rh,50);}' +
      'if(document.readyState==="loading")document.addEventListener("DOMContentLoaded",start,{once:true});else start();})();';
    // The card is searched by the page's find (find.js), through a runtime of its own inside the frame.
    var find = window.AHFind ? '<script>' + window.AHFind.bootstrap(nonce, theme) + '</script>' : '';
    var inject = '<meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="' + HTML_CSP + '">' +
      '<meta name="referrer" content="no-referrer"><meta name="viewport" content="width=device-width,initial-scale=1">' +
      '<meta name="color-scheme" content="' + theme + '"><style>' + css + '</style><script>' + bridge + '</script>' + find;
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

  function mountSandboxedHtmlCanvas(source, dark) {
    var canvas = document.createElement('div');
    canvas.className = 'html-preview-canvas';
    var iframe = null;
    var nonce = '';
    var lastLinkAt = 0;

    function onMessage(event) {
      if (!iframe || event.source !== iframe.contentWindow) return;
      var data = event.data;
      if (!data || typeof data !== 'object' || data.nonce !== nonce) return;
      if (data.type === 'ah-html-height' && typeof data.height === 'number' && isFinite(data.height) && data.height > 0) {
        var clamped = Math.max(HTML_MIN_HEIGHT, Math.min(HTML_MAX_HEIGHT, Math.ceil(data.height)));
        iframe.style.height = clamped + 'px';
        reportHeight();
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
      var doc = buildSandboxedHtml(source, dark, nonce);
      iframe = document.createElement('iframe');
      iframe.className = 'html-preview-frame';
      iframe.setAttribute('sandbox', 'allow-scripts');
      iframe.setAttribute('referrerpolicy', 'no-referrer');
      iframe.setAttribute('title', word('htmlPreview'));
      iframe.style.height = HTML_DEFAULT_HEIGHT + 'px';
      canvas.appendChild(iframe);
      if (window.AHFind) window.AHFind.cardCreated(iframe, nonce);
      window.addEventListener('message', onMessage);
      if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.registerHtml) {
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
    var mounted = mountSandboxedHtmlCanvas(source, dark);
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
      var mounted = mountSandboxedHtmlCanvas(source, dark);

      block.insertBefore(mounted.canvas, block.firstChild);
      block.classList.add('html-preview-rendered', 'has-bar');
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
        post('expand', {kind: 'html', title: word('htmlPreview'), text: source, blockIndex: isNaN(idx) ? 0 : idx});
      });
      copyBarButton(bar, function () { return source; });
      reportHeight();
    });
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
        lastOptions = {
          strings: options.strings,
          blockLimit: options.blockLimit,
          lease: activeLease,
          rev: activeRev,
          allowsHtmlAnnotations: allowsHtmlAnnotations,
          htmlAnnotationCounts: htmlAnnotationCounts
        };
        strings = options.strings || DEFAULT_STRINGS;
        content = document.getElementById('content');
        generation += 1;
        drawing = 0;
        lastHeight = -1;
        fitters.forEach(function (ro) { ro.disconnect(); });
        fitters = [];
        clearHtmlPreviews();
        var env = {tables: []};
        content.innerHTML = md.render(String(source), env);
        var showFailedSource = installWideBlocks(env.tables, options.blockLimit || 1000000);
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
    mountHtml: function (token) {
      var frame = pendingHtmlFrames[token];
      if (!frame) return 0;
      delete pendingHtmlFrames[token];
      frame.src = 'ah-html://sandbox/' + token;
      return 1;
    },
    setHtmlAnnotationState: function (allows, counts) {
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
      drawing = 0;
      lastHeight = -1;
      activeLease = 0;
      activeRev = 0;
      lastSource = null;
      lastOptions = null;
      fitters.forEach(function (ro) { ro.disconnect(); });
      fitters = [];
      clearHtmlPreviews();
      content = document.getElementById('content');
      if (content) content.innerHTML = '';
      if ((window.scrollX || window.scrollY) && typeof window.scrollTo === 'function') window.scrollTo(0, 0);
      return 1;
    }
  };

  // The copy button of a code block.
  document.addEventListener('click', function (event) {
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
    post('ready', 1);
  });
})();
