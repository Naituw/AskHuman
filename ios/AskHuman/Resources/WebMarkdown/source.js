/* AHSource.render(text, { filename, language, lines, wrap, fontSize, annotatable, notes, pending }).
   Lines in the host API and data-line are one-based. Internally, lines and Find results are zero-based.
   All offsets refer to the original UTF-16 text, including its exact line terminators. */
(function () {
  'use strict';

  const core = window.AHCodeHighlight;
  const chunkSize = core.SOURCE_CHUNK_LINES;
  const root = document.getElementById('source-root');
  const viewport = div('ah-source-viewport');
  const list = div('ah-src-list');
  const before = div('ah-src-spacer');
  const after = div('ah-src-spacer');
  viewport.append(list);
  const mounted = new Map();
  let file = null;
  let frame = 0;

  function div(className) {
    const el = document.createElement('div');
    el.className = className;
    return el;
  }

  function post(name, payload) {
    if (window.AHHost) window.AHHost.post(name, payload);
    else window.webkit?.messageHandlers?.[name]?.postMessage(payload);
  }

  function height() {
    const base = viewport.offsetHeight || viewport.clientHeight || window.innerHeight;
    const visual = window.visualViewport?.height;
    return visual && visual > 0 ? Math.min(base, visual) : base;
  }

  function estimate() {
    const { index, fontSize, wrap, layout, lengths } = file;
    const digits = String(index.lines.length).length;
    root.classList.toggle('is-wrapped', wrap);
    root.style.fontSize = fontSize + 'px';
    root.style.setProperty('--gutter-ch', (digits + 1) + 'ch');
    file.lineHeight = fontSize * 1.45;
    const width = viewport.offsetWidth || viewport.clientWidth || window.innerWidth;
    const cols = Math.floor(width / (fontSize * 0.6)) - Math.max(3, digits + 1) - 3;
    layout.estimate(lengths.length, lengths, file.lineHeight, wrap, cols);
  }

  function draw(row, tokensOnly = false) {
    const { index, highlighter, notes, pending } = file;
    const { line, code } = row;
    const text = index.lines[line];
    const start = index.lineStarts[line], end = index.lineEnds[line];
    if (tokensOnly && row.tokens !== undefined) return false;
    if (highlighter && row.tokens === undefined) {
      row.tokens = highlighter.getLineTokens(line);
      if (!row.tokens && text.length && text.length < core.SOURCE_MAX_TOKENIZED_LINE_LENGTH) {
        // A new live line has no records yet. Only these rows need work on the next batch.
        row.tokens = undefined;
        file.needsTokenize = true;
      }
      if (tokensOnly && !row.tokens) return false;
    }
    const draft = pending && pending.start < end && start < pending.end
      ? { start: Math.max(0, pending.start - start), end: Math.min(pending.end, end) - start }
      : null;
    const html = core.renderDecoratedLineHtml(text, row.tokens, {
      finds: core.findsOnSourceLine(file.hits, file.current, start, end), notes: notes.get(line), draft,
    });
    if (html === row.html) return false;
    if (tokensOnly && core.selectionIntersectsNode(code)) {
      file.selectionDeferred = true;
      return false;
    }
    code.innerHTML = html;
    row.html = html;
    return true;
  }

  function makeChunk(chunk) {
    const el = div('ah-src-chunk');
    const rows = [];
    const end = Math.min(file.lengths.length, (chunk + 1) * chunkSize);
    const target = file.target;
    for (let line = chunk * chunkSize; line < end; line++) {
      const row = div('ah-src-row');
      row.dataset.line = line + 1;
      if (target && line + 1 >= target.start && line + 1 <= target.end) row.classList.add('is-target-line');
      const gutter = div('ah-src-gutter');
      gutter.setAttribute('aria-hidden', 'true');
      gutter.dataset.line = line + 1;
      const code = div('ah-src-code');
      row.append(gutter, code);
      el.append(row);
      rows.push({ line, code });
    }
    return { el, rows };
  }

  function selectionChunks() {
    const selected = window.getSelection();
    if (!selected || selected.isCollapsed || !selected.rangeCount) return null;
    const range = selected.getRangeAt(0);
    const startEl = range.startContainer.nodeType === Node.TEXT_NODE ? range.startContainer.parentElement : range.startContainer;
    const endEl = range.endContainer.nodeType === Node.TEXT_NODE ? range.endContainer.parentElement : range.endContainer;
    const firstRow = startEl?.closest?.('.ah-src-row');
    const lastRow = endEl?.closest?.('.ah-src-row');
    if (!firstRow || !lastRow || !list.contains(firstRow) || !list.contains(lastRow)) return null;
    const a = Math.floor((Number(firstRow.dataset.line) - 1) / chunkSize);
    const b = Math.floor((Number(lastRow.dataset.line) - 1) / chunkSize);
    return { startChunk: Math.min(a, b), endChunk: Math.max(a, b) + 1 };
  }

  // Retain overlapping chunks so scrolling leaves existing DOM ranges and text nodes intact.
  function paint(top = viewport.scrollTop, mode = 'scroll') {
    const { layout, wrap, highlighter, lengths } = file;
    const requestedTop = top;
    const range = layout.visibleChunks(top, height(), height(), selectionChunks());
    const { startChunk, endChunk } = range;
    file.needsTokenize = false;
    for (const [i, chunk] of mounted) {
      if (i < startChunk || i >= endChunk) {
        chunk.el.remove();
        mounted.delete(i);
      }
    }
    before.style.height = range.topSpacer + 'px';
    after.style.height = range.bottomSpacer + 'px';
    let next = after;
    let measure = mode === 'layout';
    for (let i = endChunk - 1; i >= startChunk; i--) {
      let chunk = mounted.get(i);
      if (!chunk) {
        chunk = makeChunk(i);
        mounted.set(i, chunk);
        for (const row of chunk.rows) draw(row);
        list.insertBefore(chunk.el, next);
        measure = true;
      } else if (mode === 'draw' || mode === 'tokens' || mode === 'jump') {
        for (const row of chunk.rows) {
          if (draw(row, mode === 'tokens')) measure = true;
        }
      }
      next = chunk.el;
    }
    if (highlighter && file.needsTokenize && !file.ensureFrame && lengths.length > 0) {
      const currentFile = file;
      const targetLine = Math.min(lengths.length - 1, endChunk * chunkSize - 1);
      file.ensureFrame = requestAnimationFrame(() => {
        if (file !== currentFile) return;
        file.ensureFrame = 0;
        file.highlighter?.ensureLine(targetLine);
        paint(viewport.scrollTop, 'tokens');
      });
    }
    let adjusted = false;
    if (wrap && measure) {
      for (let i = startChunk; i < endChunk; i++) {
        const measured = mounted.get(i).el.getBoundingClientRect().height;
        if (!measured) continue;
        const above = layout.scrollTopForLine((i + 1) * chunkSize) <= top;
        const delta = layout.updateChunkHeight(i, measured);
        if (above && delta) {
          top += delta;
          adjusted = true;
        }
      }
    }
    // Never write scrollTop during passive scrolling unless a chunk above shifted height;
    // writing scrollTop unconditionally cancels inertial momentum scrolling on iOS WKWebView.
    if (mode === 'jump' || mode === 'layout' || adjusted) {
      if (viewport.scrollTop !== top) viewport.scrollTop = top;
    } else if (requestedTop !== viewport.scrollTop && mode === 'init') {
      viewport.scrollTop = requestedTop;
    }
  }

  function center(line, selector) {
    const middle = (height() - file.lineHeight) / 2;
    const top = Math.max(0, file.layout.scrollTopForLine(line) - middle);
    paint(top, 'jump');
    const row = list.querySelector('[data-line="' + (line + 1) + '"]');
    if (!row) return null;
    const target = (selector && row.querySelector(selector)) || row;
    const box = target.getBoundingClientRect();
    const view = viewport.getBoundingClientRect();
    if (box.height) viewport.scrollTop += box.top - view.top - (height() - Math.min(box.height, height())) / 2;
    if (target === row) viewport.scrollLeft = 0;
    else if (box.left < view.left || box.right > view.right) {
      viewport.scrollLeft += box.left - view.left - (view.width - Math.min(view.width, box.width)) / 2;
    }
    return target;
  }

  function readingAnchor(top) {
    const viewTop = viewport.getBoundingClientRect().top;
    for (const row of list.querySelectorAll('.ah-src-row')) {
      const rect = row.getBoundingClientRect();
      if (rect.height && rect.top <= viewTop && viewTop < rect.bottom) {
        return { line: Number(row.dataset.line) - 1, offset: viewTop - rect.top };
      }
    }
    const layout = file.layout;
    let lo = 0, hi = file.lengths.length;
    while (lo + 1 < hi) {
      const mid = (lo + hi) >>> 1;
      if (layout.scrollTopForLine(mid) <= top) lo = mid;
      else hi = mid;
    }
    return { line: lo, offset: Math.max(0, top - layout.scrollTopForLine(lo)) };
  }

  // Preserve the reading position across a wrap, font-size or viewport change.
  function reflow() {
    if (!file) return;
    const { line, offset } = readingAnchor(viewport.scrollTop);
    estimate();
    const clampedOffset = file.wrap ? offset : Math.min(offset, Math.max(0, file.lineHeight - 1));
    paint(file.layout.scrollTopForLine(line) + clampedOffset, 'layout');
  }

  function onResize() {
    if (!file) return;
    reflow();
    // If a keyboard slide-up or split resize covered the active Find match, re-center it in the visible area.
    if (file.current >= 0 && file.hits[file.current]) {
      const hit = file.hits[file.current];
      const row = list.querySelector('[data-line="' + (hit.line + 1) + '"]');
      const mark = row?.querySelector('.popup-find-hit-current') || row;
      const view = viewport.getBoundingClientRect();
      const visibleBottom = view.top + height();
      const box = mark?.getBoundingClientRect();
      if (!box || !box.height || box.top < view.top || box.bottom > visibleBottom) {
        center(hit.line, '.popup-find-hit-current');
      }
    }
  }

  function placeNotes(notes) {
    const found = core.relocateSourceNotes(file.index.fullText, notes);
    file.placed = found.filter(p => p.located).sort((a, b) => a.start - b.start);
    file.notes = core.sliceNotesByLine(file.index, file.placed.map((p, i) => ({ ...p, n: i + 1 })));
  }

  function reset() {
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    if (file?.ensureFrame) cancelAnimationFrame(file.ensureFrame);
    file?.unsubscribe?.();
    file?.highlighter?.dispose();
    file = null;
    window.getSelection().removeAllRanges();
    mounted.clear();
    list.replaceChildren(before, after);
    viewport.scrollLeft = viewport.scrollTop = 0;
    root.replaceChildren();
    return 1;
  }

  function render(text, options = {}) {
    reset();
    const index = core.splitSourceLines(text);
    file = {
      index, lengths: index.lines.map(line => line.length), layout: new core.ChunkVirtualizer(),
      fontSize: options.fontSize || 14, wrap: !!options.wrap, target: options.lines,
      annotatable: !!options.annotatable, pending: options.pending, hits: [], current: -1,
    };
    placeNotes(options.notes || []);
    root.append(viewport);
    estimate();
    const start = options.lines?.start;
    if (start > 0 && start <= index.lines.length) center(start - 1);
    else paint(0, 'init');
    const language = options.language || core.filenameLanguageHint(options.filename);
    if (language) {
      const currentFile = file;
      file.unsubscribe = core.onCodeHighlightReady(() => {
        if (file !== currentFile) return;
        file.highlighter = core.createSourceHighlighter(text, language, {
          onDefer: () => { if (file === currentFile) paint(viewport.scrollTop, 'tokens'); },
        });
        if (file.highlighter) {
          paint(viewport.scrollTop, 'tokens');
        }
      });
      void core.ensureCodeHighlightLoaded();
    }
    return 1;
  }

  window.AHSource = {
    render, reset,
    setWrap(wrap) {
      if (!file) return 0;
      file.wrap = wrap;
      reflow();
      return 1;
    },
    setFontSize(size) {
      if (!file) return 0;
      file.fontSize = size;
      reflow();
      return 1;
    },
    setNotes(notes) {
      if (!file) return 0;
      placeNotes(notes);
      paint(viewport.scrollTop, 'draw');
      return 1;
    },
    setPending(anchor) {
      if (!file) return 0;
      file.pending = anchor;
      paint(viewport.scrollTop, 'draw');
      return 1;
    },
    scrollToLine(number) {
      if (!file || number < 1 || number > file.lengths.length) return 0;
      center(number - 1);
      return 1;
    },
    scrollToNote(id) {
      if (!file) return 0;
      const note = file.placed.find(p => p.id === id);
      if (!note) return 0;
      center(core.lineIndexForOffset(file.index.lineStarts, note.start), '[data-annotation-id="' + id + '"]');
      return 1;
    },
  };

  viewport.addEventListener('scroll', () => {
    if (!file || frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      paint();
    });
  });
  window.addEventListener('resize', onResize);
  window.visualViewport?.addEventListener('resize', onResize);

  function pointOffset(node, offset) {
    const el = node.nodeType === Node.TEXT_NODE ? node.parentElement : node;
    const row = el.closest('.ah-src-row');
    if (!row) return null;
    const line = Number(row.dataset.line) - 1;
    const base = file.index.lineStarts[line];
    const code = row.lastElementChild;
    if (!code.contains(node)) return node === row && offset === row.childNodes.length ? file.index.lineEnds[line] : base;
    const prefix = document.createRange();
    prefix.selectNodeContents(code);
    prefix.setEnd(node, offset);
    return base + prefix.toString().length;
  }

  function selection() {
    const selected = window.getSelection();
    if (!file || selected.isCollapsed || !selected.rangeCount) return null;
    const range = selected.getRangeAt(0);
    const start = pointOffset(range.startContainer, range.startOffset);
    const end = pointOffset(range.endContainer, range.endOffset);
    if (start === null || end === null || end <= start) return null;
    return { start, end, text: file.index.fullText.slice(start, end) };
  }

  document.addEventListener('copy', event => {
    const selected = selection();
    if (!selected) return;
    event.clipboardData.setData('text/plain', selected.text);
    event.preventDefault();
  });

  document.addEventListener('selectionchange', () => {
    if (!file) return;
    const selected = selection();
    if (!selected && file.selectionDeferred) {
      file.selectionDeferred = false;
      paint(viewport.scrollTop, 'draw');
    }
    if (!file.annotatable) return;
    if (!selected || !selected.text.trim()) {
      post('source', { type: 'selection', quote: null });
      return;
    }
    const { start, end, text } = selected;
    const starts = file.index.lineStarts;
    const overlap = file.placed.find(p => p.start < end && start < p.end);
    post('source', {
      type: 'selection', start, end, quote: core.sourceQuote(text),
      lineStart: core.lineIndexForOffset(starts, start) + 1,
      lineEnd: core.lineIndexForOffset(starts, end - 1) + 1,
      overlapId: overlap?.id ?? null,
    });
  });

  root.addEventListener('click', event => {
    if (!file?.annotatable || !window.getSelection().isCollapsed) return;
    const mark = event.target.closest('[data-annotation-id]');
    if (mark) post('source', { type: 'noteTap', id: Number(mark.dataset.annotationId) });
  });

  function publish(seq, target) {
    const result = { type: 'result', seq, total: file.hits.length, current: file.current };
    if (target) {
      const { left, top, width, height } = target.getBoundingClientRect();
      result.rect = { left, top, width, height };
    }
    post('find', result);
  }

  // Same command signatures and result numbering as WebMarkdown/find.js.
  window.AHFind = {
    start(query, caseSensitive, seq) {
      if (!file) {
        post('find', { type: 'result', seq, total: 0, current: -1 });
        return;
      }
      file.hits = core.findSourceMatches(file.index, query, caseSensitive);
      file.current = -1;
      paint(viewport.scrollTop, 'draw');
      publish(seq);
    },
    select(index, navigate, seq) {
      if (!file) {
        post('find', { type: 'result', seq, total: 0, current: -1 });
        return;
      }
      const hit = file.hits[index];
      file.current = hit ? index : -1;
      if (hit && navigate) publish(seq, center(hit.line, '.popup-find-hit-current'));
      else {
        paint(viewport.scrollTop, 'draw');
        publish(seq);
      }
    },
    stop() {
      if (!file) return;
      file.hits = [];
      file.current = -1;
      paint(viewport.scrollTop, 'draw');
    },
    selection() {
      return selection()?.text.trim().slice(0, 200) || '';
    },
  };

  document.addEventListener('keydown', event => {
    const { metaKey, ctrlKey, shiftKey, altKey } = event;
    const key = event.key === 'Escape' ? 'Escape' : event.key.toLowerCase();
    if (key !== 'Escape' && !((metaKey || ctrlKey) && (key === 'f' || key === 'g'))) return;
    event.preventDefault();
    post('find', { type: 'key', key, metaKey, ctrlKey, shiftKey, altKey });
  });

  post('source', { type: 'ready' });
})();
