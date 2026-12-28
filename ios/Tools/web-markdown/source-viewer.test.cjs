const { test } = require('node:test');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { JSDOM } = require('jsdom');

const directory = path.resolve(__dirname, '../../AskHuman/Resources/WebMarkdown');
const read = file => fs.readFileSync(path.join(directory, file), 'utf8');

test('the bundle fingerprint covers both the highlighter and the pure source model', () => {
  const hash = createHash('sha256');
  for (const file of ['codeHighlight.ts', 'sourceModel.ts']) {
    hash.update(fs.readFileSync(path.resolve(__dirname, '../../../src/lib', file)));
  }
  assert.ok(read('codeHighlight.js').split('\n', 1)[0].includes(hash.digest('hex')));
});

function page(t) {
  const dom = new JSDOM(read('source.html'), { runScripts: 'outside-only', pretendToBeVisual: true });
  const { window } = dom;
  const { document } = window;
  t.after(() => {
    window.AHSource.reset();
    window.close();
  });
  for (const name of ['TextEncoder', 'TextDecoder', 'TransformStream', 'WebAssembly']) {
    window[name] ??= globalThis[name];
  }
  const style = document.createElement('style');
  style.textContent = read('style.css');
  document.head.append(style);
  const messages = [];
  window.AHHost = { post: (name, payload) => messages.push({ name, ...payload }) };
  for (const script of document.scripts) window.eval(read(script.getAttribute('src')));
  const root = document.getElementById('source-root');
  return {
    window, document, root, messages, source: window.AHSource, find: window.AHFind, core: window.AHCodeHighlight,
    row: line => root.querySelector('.ah-src-row[data-line="' + line + '"]'),
    frame: () => new Promise(resolve => window.requestAnimationFrame(resolve)),
  };
}

function select(window, first, from, last, to) {
  const { document } = window;
  function point(el, at) {
    const walker = document.createTreeWalker(el, window.NodeFilter.SHOW_TEXT);
    for (let text; (text = walker.nextNode()); ) {
      if (at <= text.length) return [text, at];
      at -= text.length;
    }
    assert.fail('selection point past end of line');
  }
  const range = document.createRange();
  range.setStart(...point(first.querySelector('.ah-src-code'), from));
  range.setEnd(...point(last.querySelector('.ah-src-code'), to));
  window.getSelection().removeAllRanges();
  window.getSelection().addRange(range);
  document.dispatchEvent(new window.Event('selectionchange'));
}

test('10,000 lines mount immediately, upgrade in place and navigate an off-screen Find result', async t => {
  const { source, root, core, find, messages, row, window } = page(t);
  const lines = Array.from({ length: 10_000 }, (_, i) => 'const item = ' + i + ';');
  lines[9499] = 'const farAway = 42;';
  source.render(lines.join('\n'), { filename: 'index.ts' });
  const viewport = root.querySelector('.ah-source-viewport');
  const first = row(1);
  assert.equal(first.querySelector('.ah-src-code').textContent, lines[0]);
  assert.equal(root.querySelector('.ah-hl'), null);
  assert.equal(row(9500), null);
  assert.ok(root.querySelectorAll('.ah-src-row').length < 400);
  assert.equal(await core.ensureCodeHighlightLoaded(), true);
  assert.equal(row(1), first);
  // LiveTokenizer budgets 1ms synchronously on construction; under CPU load line 1 can arrive via onDeferTokenize.
  if (!first.querySelector('.ah-hl')) {
    await new Promise(resolve => {
      const observer = new window.MutationObserver(() => {
        if (first.querySelector('.ah-hl')) {
          observer.disconnect();
          resolve();
        }
      });
      observer.observe(first, { childList: true, subtree: true });
    });
  }
  assert.match(first.querySelector('.ah-hl').getAttribute('style'), /--hl-l:.*--hl-d:/);
  find.start('faraway', false, 123);
  assert.deepEqual(messages.at(-1), { name: 'find', type: 'result', seq: 123, total: 1, current: -1 });
  find.select(0, true, 124);
  const result = messages.at(-1);
  assert.deepEqual({ ...result, rect: { ...result.rect } }, {
    name: 'find', type: 'result', seq: 124, total: 1, current: 0,
    rect: { left: 0, top: 0, width: 0, height: 0 },
  });
  assert.ok(viewport.scrollTop > 180_000);
  assert.equal(row(9500).querySelector('.popup-find-hit-current').textContent, 'farAway');
  assert.equal(row(1), null);
  // The jump precedes the background tokenizer. Its eventual upgrade must keep the current hit.
  const distant = row(9500);
  assert.equal(distant.querySelector('.ah-hl'), null);
  await new Promise(resolve => {
    const observer = new window.MutationObserver(() => {
      if (distant.querySelector('.ah-hl')) {
        observer.disconnect();
        resolve();
      }
    });
    observer.observe(distant, { childList: true, subtree: true });
  });
  assert.equal(distant.querySelector('.popup-find-hit-current .ah-hl').textContent, 'farAway');
  source.setWrap(true);
  assert.ok(root.classList.contains('is-wrapped'));
  assert.ok(row(9500).querySelector('.popup-find-hit-current'));
  source.setFontSize(18);
  assert.equal(root.style.fontSize, '18px');
  assert.ok(row(9500));
  source.setWrap(false);
  assert.ok(!root.classList.contains('is-wrapped'));
  find.stop();
  assert.equal(root.querySelector('mark'), null);
  assert.equal(row(9500).querySelector('.ah-src-code').textContent, lines[9499]);
  assert.ok(root.querySelectorAll('.ah-src-row').length < 400);
});

test('target lines, scroll frames, full-file notes and draft ranges survive chunk changes', async t => {
  const { source, root, row, frame, window } = page(t);
  const lines = Array(10_000).fill('one');
  lines[79] = 'first part';
  lines[80] = 'second part';
  const text = lines.join('\r\n');
  source.render(text, { filename: 'example.txt', lines: { start: 9500, end: 9502 }, annotatable: true });
  const viewport = root.querySelector('.ah-source-viewport');
  assert.ok(Math.abs(viewport.scrollTop + window.innerHeight / 2 - 9499.5 * 14 * 1.45) < 1);
  assert.deepEqual(Array.from(root.querySelectorAll('.is-target-line'), el => el.dataset.line), ['9500', '9501', '9502']);
  const start = text.indexOf('first');
  const end = text.indexOf('second') + 6;
  source.setNotes([{ id: 3, start: 0, end: 1, quote: 'first part second' }]);
  assert.equal(root.querySelector('.an-mark'), null);
  assert.equal(source.scrollToNote(3), 1);
  assert.equal(row(80).querySelector('.an-mark').textContent, 'first part');
  assert.equal(row(81).querySelector('.an-last').dataset.annotationN, '1');
  source.setPending({ start: start + 6, end });
  assert.equal(row(80).querySelector('.an-draft').textContent, 'part');
  source.setPending(null);
  assert.equal(root.querySelector('.an-draft'), null);
  assert.equal(source.scrollToLine(9500), 1);
  const retained = row(9500);
  viewport.scrollTop += 100;
  viewport.dispatchEvent(new window.Event('scroll'));
  await frame();
  assert.equal(row(9500), retained);
  viewport.scrollTop = 0;
  viewport.dispatchEvent(new window.Event('scroll'));
  viewport.dispatchEvent(new window.Event('scroll'));
  await frame();
  assert.equal(row(9500), null);
  assert.ok(row(1));
  assert.ok(row(80).querySelector('.an-mark'));
  source.reset();
  assert.equal(root.childElementCount, 0);
});

test('selection, copy and mark taps use original UTF-16 offsets across tokens, CRLF and empty lines', async t => {
  const { source, root, find, core, row, window, document, messages } = page(t);
  await core.ensureCodeHighlightLoaded();
  const text = '📝\rconst one = 1;\r\n\nconst two = 2;';
  const start = text.indexOf('one');
  const end = text.indexOf('two') + 3;
  source.render(text, { filename: 'source.ts', annotatable: true });
  source.setNotes([{ id: 42, start, end, quote: 'one = 1; const two' }]);
  assert.equal(root.querySelectorAll('.an-last').length, 1);
  assert.equal(row(3).querySelector('.ah-src-code').textContent, '');
  const mark = row(2).querySelector('mark.an-mark .ah-hl');
  mark.click();
  assert.deepEqual(messages.at(-1), { name: 'source', type: 'noteTap', id: 42 });
  select(window, row(2), 6, row(4), 9);
  assert.deepEqual(messages.at(-1), {
    name: 'source', type: 'selection', start, end, quote: 'one = 1; const two',
    lineStart: 2, lineEnd: 4, overlapId: 42,
  });
  assert.equal(find.selection(), text.slice(start, end));
  const copy = new window.Event('copy', { cancelable: true });
  let copied;
  copy.clipboardData = { setData: (type, value) => { copied = { type, value }; } };
  document.dispatchEvent(copy);
  assert.equal(copy.defaultPrevented, true);
  assert.deepEqual(copied, { type: 'text/plain', value: text.slice(start, end) });
  source.setPending({ start, end });
  assert.ok(row(2).querySelector('.an-draft'));
  source.setPending(null);
  window.getSelection().removeAllRanges();
  document.dispatchEvent(new window.Event('selectionchange'));
  find.start('1;\r\n\nconst', true, 1);
  find.select(0, true, 2);
  assert.equal(messages.at(-1).total, 1);
  assert.equal(messages.at(-1).current, 0);
  assert.ok(row(2).querySelector('.popup-find-hit-current'));
  assert.ok(row(4).querySelector('.popup-find-hit-current'));
  assert.equal(root.querySelectorAll('.an-last').length, 1);
});

test('late highlighting preserves a selection, then finishes after it clears', async t => {
  const { source, core, window, document, row } = page(t);
  source.render('let selected = true;\rlet other = 42;', { filename: 'app.ts' });
  select(window, row(1), 4, row(1), 12);
  await core.ensureCodeHighlightLoaded();
  assert.equal(window.getSelection().toString(), 'selected');
  assert.equal(row(1).querySelector('.ah-hl'), null);
  assert.ok(row(2).querySelector('.ah-hl'));
  window.getSelection().removeAllRanges();
  document.dispatchEvent(new window.Event('selectionchange'));
  assert.ok(row(1).querySelector('.ah-hl'));
});

test('all 100,000 lines are searchable without WASM, and commands forward to WebKit', t => {
  const { source, find, row, window, document, messages, core } = page(t);
  delete window.AHHost;
  window.webkit = { messageHandlers: { find: { postMessage: msg => messages.push({ ...msg }) } } };
  source.render('a\n'.repeat(99_999) + 'END', { filename: 'example.log' });
  assert.equal(core.isCodeHighlightReady(), false);
  find.start('END', true, 13);
  find.select(0, true, 14);
  assert.equal(row(100_000).querySelector('.popup-find-hit-current').textContent, 'END');
  assert.equal(messages.at(-1).seq, 14);
  for (const [key, modifiers] of [['f', { metaKey: true }], ['g', { ctrlKey: true }],
    ['G', { metaKey: true, shiftKey: true }], ['Escape', {}]]) {
    const event = new window.KeyboardEvent('keydown', { key, ...modifiers, cancelable: true });
    document.dispatchEvent(event);
    assert.equal(event.defaultPrevented, true);
    assert.deepEqual(messages.at(-1), {
      type: 'key', key: key === 'G' ? 'g' : key, metaKey: false, ctrlKey: false, altKey: false,
      shiftKey: false, ...modifiers,
    });
  }
});

test('wrapped chunk measurements above the viewport compensate scrollTop exactly once', async t => {
  const { source, root, window, frame } = page(t);
  const proto = window.HTMLElement.prototype;
  const rect = proto.getBoundingClientRect;
  proto.getBoundingClientRect = function () {
    if (this.matches('.ah-src-chunk')) {
      return { height: this.children.length * 14 * 1.45 + 100 };
    }
    return rect.call(this);
  };
  source.render('a\n'.repeat(1000), { wrap: true });
  const viewport = root.querySelector('.ah-source-viewport');
  // Chunk zero already measured. Scrolling to chunk two mounts and measures chunk one above it.
  const initial = 160 * 14 * 1.45 + 100;
  viewport.scrollTop = initial;
  viewport.dispatchEvent(new window.Event('scroll'));
  await frame();
  assert.ok(Math.abs(viewport.scrollTop - initial - 100) < 0.01);
  viewport.dispatchEvent(new window.Event('scroll'));
  await frame();
  assert.ok(Math.abs(viewport.scrollTop - initial - 100) < 0.01);
});

test('reset detaches a pending WASM listener before a second file is rendered', async t => {
  const { source, root, core } = page(t);
  source.render('let x = 1;', { filename: 'app.ts' });
  source.render('plain <markup> & text', { filename: 'app.txt' });
  await core.ensureCodeHighlightLoaded();
  assert.equal(root.querySelector('.ah-hl'), null);
  assert.equal(root.querySelector('.ah-src-code').textContent, 'plain <markup> & text');
});

test('disabling wrap clamps within-line offset and scrolling keeps a nearby selection mounted', async t => {
  const { source, root, row, window, frame } = page(t);
  const lines = ['x'.repeat(18_000), ...Array.from({ length: 600 }, (_, i) => 'line ' + (i + 2))];
  source.render(lines.join('\n'), { filename: 'wide.txt', wrap: true });
  const viewport = root.querySelector('.ah-source-viewport');
  viewport.scrollTop = 2500;
  source.setWrap(false);
  assert.ok(viewport.scrollTop < 25, 'expected unwrapped offset to stay on line 1, got ' + viewport.scrollTop);
  assert.ok(row(1));
  source.scrollToLine(90);
  select(window, row(70), 0, row(104), 4);
  viewport.scrollTop = 160 * 14 * 1.45;
  viewport.dispatchEvent(new window.Event('scroll'));
  await frame();
  assert.ok(row(70), 'selection start chunk should remain mounted');
  assert.equal(window.getSelection().isCollapsed, false);
});

test('viewport resize re-centers the current Find hit when a keyboard covers it', t => {
  const { source, root, find, row, window } = page(t);
  const lines = Array.from({ length: 400 }, (_, i) => i === 99 ? 'target needle here' : 'filler ' + i);
  source.render(lines.join('\n'), { filename: 'log.txt' });
  const viewport = root.querySelector('.ah-source-viewport');
  find.start('needle', false, 1);
  find.select(0, true, 2);
  const beforeTop = viewport.scrollTop;
  Object.defineProperty(window, 'innerHeight', { configurable: true, value: 300 });
  window.dispatchEvent(new window.Event('resize'));
  assert.ok(viewport.scrollTop > beforeTop, 'expected resize to scroll down so hit stays above keyboard');
  assert.ok(row(100).querySelector('.popup-find-hit-current'));
});
