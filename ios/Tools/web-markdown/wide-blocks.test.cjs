// Run with node --test ios/Tools/web-markdown/wide-blocks.test.cjs after installing the repo's JS dependencies.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { JSDOM } = require('jsdom');

function page(t) {
  const dir = path.resolve(__dirname, '../../AskHuman/Resources/WebMarkdown');
  const dom = new JSDOM('<div id="content"></div>', { runScripts: 'outside-only', pretendToBeVisual: true });
  t.after(() => dom.window.close());
  const { window } = dom;
  const style = window.document.createElement('style');
  style.textContent = fs.readFileSync(path.join(dir, 'style.css'), 'utf8');
  window.document.head.appendChild(style);
  const messages = [];
  window.webkit = { messageHandlers: new Proxy({}, {
    get: (handlers, name) => handlers[name] ?? ({ postMessage: body => messages.push({ name, body }) })
  }) };
  const observers = [];
  window.ResizeObserver = class {
    constructor(callback) { this.callback = callback; this.targets = []; observers.push(this); }
    observe(el) { this.targets.push(el); }
    unobserve(el) { this.targets = this.targets.filter(target => target !== el); }
    disconnect() { this.targets = []; }
  };
  for (const file of ['markdown-it.min.js', 'markdownHtml.js', 'render.js', 'annotations.js', 'notes.js']) {
    window.eval(fs.readFileSync(path.join(dir, file), 'utf8'));
  }
  const root = window.document.getElementById('content');
  let width = 200;
  // jsdom has no layout engine. Supply only the dimensions the renderer normally reads from WebKit.
  Object.defineProperties(window.HTMLElement.prototype, {
    clientWidth: { get() { return width; } },
    scrollWidth: { get() {
      if (this.matches('pre')) {
        if (!root.matches('.measure-unwrapped') && this.parentElement.matches('.is-wrapped')) return width;
        return this.textContent.trimEnd().length * 8;
      }
      return this.matches('.table-scroll') ? Number(this.parentElement.dataset.cols) * 80 : width;
    } }
  });
  window.HTMLTableCellElement.prototype.getBoundingClientRect = () => ({ width: 56 });
  return { window, messages, root,
    render: (source, blockLimit) => window.AH.render(source, { blockLimit, strings: { tableSize: '%lld 列 × %lld 行' } }),
    resize(newWidth) {
      width = newWidth;
      observers.forEach(ro => ro.callback(ro.targets.map(target => ({ target, contentRect: { width } }))));
    }
  };
}

test('missing pictures show a localized message without an emoji and keep the original file action', t => {
  const { root, window } = page(t);
  const key = window.AH._inlineRefKey('missing.png');
  window.AH.render('![图片 <1>](missing.png) ![](other.png)', {
    strings: { imageUnavailable: '图片无法显示' },
    inlineMap: { [key]: { status: 'missing' } },
  });
  const [local, unknown] = root.querySelectorAll('.md-image-missing');
  assert.equal(local.textContent, '图片无法显示 · 图片 <1>');
  assert.equal(local.dataset.inlineRef, key);
  assert.equal(unknown.textContent, '图片无法显示');
  assert.equal(unknown.dataset.inlineRef, undefined);
});

test('only resolved file links get a native action, and icons never enter the label', t => {
  const { root, window } = page(t);
  const target = 'file:///tmp/Login.SWIFT:86';
  const key = window.AH._inlineRefKey(target);
  window.AH.render('[source](' + target + ') [file](docs/tokens.json) [missing](file:///tmp/a.pdf) ' +
    '[web](https://example.org/a.pdf) [todo](askhuman://todo/abc) [section](#part)', {
    inlineMap: { [key]: { status: 'file', annotationCount: 2 } },
  });
  const links = Array.from(root.querySelectorAll('a'));
  assert.deepEqual(links.map(a => a.dataset.mdFile), ['swift', 'json', 'pdf', undefined, undefined, undefined]);
  assert.equal(links[0].dataset.inlineRef, key);
  assert.equal(links[0].textContent, 'source');
  assert.equal(links[0].nextElementSibling.textContent, '2');
  assert.equal(links[1].hasAttribute('href'), false);
  assert.equal(links[2].hasAttribute('href'), false);
  assert.equal(links[3].getAttribute('href'), 'https://example.org/a.pdf');
  assert.equal(links[4].getAttribute('href'), 'askhuman://todo/abc');
  assert.equal(links[5].getAttribute('href'), '#part');
});

test('inline-code file labels match desktop rules and inherit link styling', t => {
  const { root, window } = page(t);
  const target = 'file:///tmp/AccountCredential.m#L1017';
  const key = window.AH._inlineRefKey(target);
  window.AH.render(
    '[`AccountCredential.m:1017`](' + target + ') [`plan.md`](docs/plan.md) ' +
    '[`hasSession`](' + target + ') [see `plan.md`](docs/plan.md) [`plan.md`](https://example.org/plan.md)',
    { inlineMap: { [key]: { status: 'file' } } },
  );
  const codes = Array.from(root.querySelectorAll('a code'));
  assert.deepEqual(codes.map(code => code.hasAttribute('data-md-file-label')), [true, true, false, false, false]);

  window.AH.render('[`Guide one.md`](../docs/Guide%20one.md#L3) [`symbol`](../docs/Guide%20one.md)', {
    attachmentLinks: true, lease: 1, rev: 1,
  });
  const docCodes = Array.from(root.querySelectorAll('a code'));
  assert.deepEqual(docCodes.map(code => code.hasAttribute('data-md-file-label')), [true, false]);
});

test('inline taps carry the current page and line suffix, with no targets left on reuse', t => {
  const { root, window, messages } = page(t);
  const key = window.AH._inlineRefKey;
  const text = '[code](src/a.rs#L45-L51) ![chart](chart.png) [gone](b.rs) [other](x.txt)';
  window.AH.render(text, { lease: 7, rev: 3, inlineMap: {
    [key('src/a.rs')]: { status: 'file', assetId: 'a' },
    [key('chart.png')]: { status: 'file', assetId: 'chart', thumbnail: 'YWJj' },
    [key('b.rs')]: { status: 'missing' },
  } });
  const image = root.querySelector('.md-inline-img');
  assert.equal(image.getAttribute('src'), 'data:image/jpeg;base64,YWJj');
  const links = root.querySelectorAll('a');
  links[0].click();
  image.click();
  links[1].click();
  links[2].click();
  window.AH.setInlineBadges({ [key('src/a.rs')]: 3 });
  assert.equal(root.querySelector('.md-inline-badge').textContent, '3');
  window.AH.render(text, { lease: 8, rev: 1 });
  assert.equal(root.querySelector('[data-inline-ref]'), null);
  root.querySelector('a').click();
  assert.deepEqual(messages.filter(m => m.name === 'openInlineAsset').map(({ body }) =>
    [body.href, body.lease, body.rev]), [['src/a.rs#L45-L51', 7, 3], ['chart.png', 7, 3], ['b.rs', 7, 3]]);
});

test('a wide phone table opens by row until the reader chooses a layout', t => {
  const { render, root, resize } = page(t);
  render('| A | B | C | D |\n| --- | --- | --- | --- |\n| 1 | 2 | 3 | 4 |');
  const block = root.querySelector('.table-block');
  assert.ok(block.matches('.is-card.has-bar:not(.has-sticky-col)'));
  assert.equal(block.querySelector('td').dataset.colLabel, 'A');
  resize(600);
  assert.ok(block.matches('.is-fit-table:not(.is-card)'));
  resize(200);
  block.querySelector('[aria-label="Table"]').click();
  resize(199);
  assert.ok(block.matches('.has-bar:not(.is-card)'));
  assert.equal(block.querySelector('[aria-label="Card"]').getAttribute('aria-pressed'), 'false');
});

test('measures unwrapped code, preserves the mode on resize, and sends the original text', t => {
  const { root, render, resize, messages } = page(t);
  const long = 'A line of prose that wraps on a narrow phone.';
  render(['```TeXt linenos', long, '```', '```swift', 'let a = 1', '```'].join('\n'));
  const [prose, code] = root.querySelectorAll('.code-block');
  assert.equal(prose.dataset.lang, 'text');
  assert.equal(prose.dataset.defaultWrap, 'true');
  assert.ok(prose.matches('.has-bar.is-wrapped'));
  assert.equal(code.dataset.defaultWrap, 'false');
  assert.ok(code.matches('.has-bar'));
  assert.equal(code.querySelector('.blk-bar span').textContent, 'swift');
  assert.ok(code.querySelector('.code-copy'));
  const toggle = prose.querySelector('[aria-label="Wrap"]');
  toggle.click();
  assert.equal(toggle.getAttribute('aria-pressed'), 'false');
  const pre = prose.querySelector('pre');
  assert.ok(pre.matches('.fade-right'));
  pre.scrollLeft = pre.scrollWidth - pre.clientWidth;
  pre.dispatchEvent(new pre.ownerDocument.defaultView.Event('scroll'));
  assert.ok(pre.matches('.fade-left:not(.fade-right)'));
  prose.querySelector('[aria-label="Expand"]').click();
  assert.equal(messages.at(-1).body.text, long + '\n');
  assert.equal(messages.at(-1).body.wrapped, false);
  resize(600);
  assert.ok(!prose.matches('.has-bar'));
  resize(200);
  assert.ok(prose.matches('.has-bar:not(.is-wrapped)'));
});

test('table toolbars stay static and borderless in both table and card modes', t => {
  const { root, render, window } = page(t);
  const checkBar = (block) => {
    const bar = window.getComputedStyle(block.querySelector('.blk-bar'));
    assert.equal(bar.position, 'static');
    assert.equal(bar.paddingInline, '0px');
    assert.equal(bar.borderRadius, '0px');
    assert.equal(bar.border, '');
    assert.equal(bar.borderBottomColor, 'var(--row-line)');
    assert.equal(parseFloat(bar.marginBottom || '0'), 0);
    assert.equal(bar.backgroundColor, 'rgba(0, 0, 0, 0)');
    assert.equal(bar.backgroundImage, 'none');
  };

  render('| A | B | C |\n| --- | --- | --- |\n| a | b | c |');
  const threeCol = root.querySelector('.table-block');
  assert.ok(threeCol.matches('.has-bar:not(.is-card)'));
  checkBar(threeCol);
  threeCol.querySelector('[aria-label="Card"]').click();
  assert.ok(threeCol.matches('.has-bar.is-card'));
  checkBar(threeCol);

  render('| A | B | C | D |\n| --- | --- | --- | --- |\n| 1 | 2 | 3 | 4 |');
  const fourCol = root.querySelector('.table-block');
  assert.ok(fourCol.matches('.has-bar.is-card'));
  checkBar(fourCol);
});

test('a reused page clears the frozen column tint when going from a note to a question', t => {
  const { root, render, window } = page(t);
  const table = '| A | B | C |\n| --- | --- | --- |\n| a | b | c |';
  window.AH.render(table, { tableSurface: 'rgb(235 247 248)' });
  assert.equal(root.style.getPropertyValue('--table-surface'), 'rgb(235 247 248)');
  const block = root.querySelector('.has-sticky-col.has-bar');
  const scroll = block.querySelector('.table-scroll');
  scroll.scrollLeft = 30;
  scroll.dispatchEvent(new window.Event('scroll'));
  assert.ok(block.classList.contains('scrolled'));
  window.AH.reset();
  render(table);
  assert.equal(root.style.getPropertyValue('--table-surface'), '');
  assert.ok(root.querySelector('.has-sticky-col:not(.scrolled)'));
});

test('card view and controls preserve text offsets, highlights and the original Markdown', t => {
  const { root, render, resize, messages, window } = page(t);
  const table = '| First | B | C |\n| --- | :---: | ---: |\n| `a\\|b` | **find me** | [site](https://example.org) |';
  render(table);
  const block = root.querySelector('.table-block');
  assert.ok(block.matches('.has-bar.has-sticky-col:not(.is-card)'));
  assert.equal(block.dataset.rows, '1');
  assert.equal(block.dataset.cols, '3');
  assert.equal(block.querySelector('.blk-bar span').textContent, '3 列 × 1 行');
  const text = window.AHAnnotations.textOf(root);
  assert.ok(!text.includes('列') && !text.includes('Expand'));
  const cell = block.querySelector('td[data-col-label="B"]');
  const start = text.indexOf('find me');
  window.AH.setNotes([{ id: 1, quote: 'find me', start, end: start + 7 }]);
  const mark = cell.querySelector('mark');
  assert.ok(mark);
  block.querySelector('[aria-label="Card"]').click();
  assert.ok(block.matches('.is-card.has-bar:not(.has-sticky-col)'));
  assert.equal(window.AHAnnotations.textOf(root), text);
  assert.equal(cell.querySelector('mark'), mark);
  resize(500);
  assert.ok(block.matches('.has-bar'));
  block.querySelector('[aria-label="Expand"]').click();
  const payload = messages.at(-1).body;
  assert.equal(payload.cardView, true);
  assert.equal(payload.text, table);
  assert.ok(!payload.html.includes('<mark'));
  assert.ok(!payload.html.includes('data-col-label'));
  block.querySelector('[aria-label="Copy"]').click();
  assert.equal(messages.at(-1).body, table);
  block.querySelector('[aria-label="Table"]').click();
  assert.ok(!block.matches('.has-bar'));
});

test('reset clears pooled state and consecutive same-height renders both settle in one frame', t => {
  const { root, window, messages } = page(t);
  let frames = [];
  window.requestAnimationFrame = (cb) => { frames.push(cb); return frames.length; };
  window.cancelAnimationFrame = () => {};
  const flushFrames = () => { const batch = frames; frames = []; batch.forEach(cb => cb()); };

  window.AH.render('Hello **world**', {
    notes: [{ id: 1, quote: 'world', start: 6, end: 11 }],
    pending: { start: 0, end: 5 },
  });
  assert.ok(root.querySelector('mark[data-annotation-id="1"]'), 'notes passed in render options draw immediately');
  flushFrames();
  assert.equal(messages.filter(m => m.name === 'height').length, 1);
  assert.equal(messages.filter(m => m.name === 'rendered').length, 1, 'ordinary Markdown settles in one rAF');
  assert.equal(frames.length, 0, 'no second nested rAF scheduled for ordinary Markdown');

  assert.equal(window.AH.reset(), 1);
  assert.equal(root.innerHTML, '');
  flushFrames();
  assert.equal(messages.filter(m => m.name === 'height').length, 1, 'reset does not emit height while idle');

  // Reusing the same page for another message with identical height still reports height and rendered.
  window.AH.render('Second **text**', { notes: [], pending: null });
  assert.equal(root.querySelector('mark[data-annotation-id="1"]'), null, 'prior request notes must not leak');
  flushFrames();
  assert.equal(messages.filter(m => m.name === 'height').length, 2);
  assert.equal(messages.filter(m => m.name === 'rendered').length, 2);
});

test('uses the smart-wrap rules for fences and indented blocks', t => {
  const { root, render } = page(t);
  function wraps(lang, lines) {
    render('```' + lang + '\n' + lines + '\n```');
    return root.firstElementChild.dataset.defaultWrap === 'true';
  }
  for (const lang of ['', 'TEXT info', 'txt', 'plain', 'plaintext', 'markdown', 'md', 'log', 'output', 'prompt', 'quote', 'note', 'doc']) {
    assert.ok(wraps(lang, 'ordinary prose'));
  }
  for (const text of ['╿', '└── src', '+---+\n+===+', '| a |\n| b |', 'X   a\nxxx   b\nxxxxx   c', 'NAME   AGE\na      123\nlong   4']) {
    assert.ok(!wraps('text', text));
  }
  for (const text of ['+---+', '+---+\n| value |', '  a\n  b\n  c', 'a   b   c   d', 'a   b\naaaaaaaa   b\naaaaaaaaaaaaa   b']) {
    assert.ok(wraps('', text));
  }
  assert.ok(!wraps('text', 'ID                 x\n服务名称           y\n后台任务部署名称   z'));
  assert.ok(!wraps('text', 'ＩＤ               x\n서비스명           y\n后台任务部署名称   z'));
  assert.ok(wraps('text', 'ID         x\n服务名称       y\n后台任务部署名称    z'));
  assert.ok(!wraps('swift', 'ordinary prose'));
  render('    indented plain text');
  assert.ok(root.firstElementChild.matches('.is-wrapped[data-lang=""]'));
});

test('expands a rendered diagram with its original source, SVG and natural geometry', async t => {
  const { root, render, messages, window } = page(t);
  const svg = '<svg viewBox="0 0 800 120"><text>Result</text></svg>';
  window.webkit.messageHandlers.drawDiagram = { postMessage: async () => svg };
  render('```mermaid\nflowchart LR\nA-->B\n```');
  await new Promise(resolve => setImmediate(resolve));
  const block = root.querySelector('.mermaid-rendered');
  block.querySelector('[aria-label="Show Mermaid source"]').click();
  assert.ok(block.matches('.show-source'));
  block.querySelector('[aria-label="Expand"]').click();
  const payload = messages.at(-1).body;
  assert.equal(payload.kind, 'mermaid');
  assert.equal(payload.text, 'flowchart LR\nA-->B\n');
  assert.equal(payload.svg, svg);
  assert.equal(payload.width, 800);
  assert.equal(payload.height, 120);
});

test('large tables expand within budget and preserve every row', t => {
  const { root, render, messages, window } = page(t);
  const table = ['| ' + 'H'.repeat(4200) + ' | B | C |', '| --- | --- | --- |',
    ...Array.from({ length: 260 }, (_, i) => '| ' + i + ' | y | z |')].join('\n');
  function expand(limit) {
    render(table, limit);
    root.querySelector('[aria-label="Card"]').click();
    root.querySelector('[aria-label="Expand"]').click();
    return messages.at(-1).body;
  }
  const rich = expand(1000000);
  const cardStyle = window.getComputedStyle(root.querySelector('.table-block'));
  assert.equal(cardStyle.maxHeight, '3600px');
  assert.equal(cardStyle.overflowY, 'auto');
  assert.equal(rich.rows, 260);
  assert.equal(rich.text, table);
  assert.ok(rich.html.includes('<table>') && !rich.html.includes('data-col-label'));
  assert.ok(rich.html.length + rich.text.length + rich.title.length < 1000000);
  const markdown = expand(table.length + rich.title.length);
  assert.equal(markdown.cardView, true);
  assert.equal(markdown.text, table);
  assert.equal(markdown.html, undefined);
  const reference = expand(table.length - 1);
  assert.deepEqual(Array.from(reference.lines), [0, 262]);
  assert.equal(reference.text, undefined);
  assert.equal(reference.html, undefined);
});

test('header-only tables offer expand and copy, and keep their headings visible', t => {
  const { root, render, messages } = page(t);
  render('| A | B | C |\n| --- | --- | --- |');
  assert.ok(root.querySelector('.table-block.has-bar:not(.is-card)'));
  assert.equal(root.querySelector('[aria-label="Card"]'), null);
  root.querySelector('[aria-label="Expand"]').click();
  assert.equal(messages.at(-1).body.rows, 0);
  assert.equal(messages.at(-1).body.cardView, false);
  assert.ok(root.querySelector('[aria-label="Copy"]'));
});

test('a failed Mermaid draw gets the same overflow tools and resize behavior as source code', async t => {
  const { root, render, messages, resize, window } = page(t);
  window.webkit.messageHandlers.drawDiagram = { postMessage: async () => { throw Error('invalid diagram'); } };
  const source = 'invalid source text long enough to overflow the viewport';
  render('```mermaid\n' + source + '\n```');
  await new Promise(resolve => setImmediate(resolve));
  const block = root.querySelector('.mermaid-error.has-bar');
  assert.ok(block);
  block.querySelector('[aria-label="Wrap"]').click();
  block.querySelector('[aria-label="Expand"]').click();
  assert.equal(messages.at(-1).body.kind, 'code');
  assert.equal(messages.at(-1).body.wrapped, true);
  assert.equal(messages.at(-1).body.text, source + '\n');
  block.querySelector('.blk-bar [aria-label="Copy"]').click();
  assert.equal(messages.at(-1).body, source + '\n');
  resize(800);
  assert.ok(!block.matches('.has-bar'));
});

test('a rendered Mermaid diagram always shows the persistent header bar with source, expand, and copy', async t => {
  const { root, render, window, resize } = page(t);
  window.webkit.messageHandlers.drawDiagram = { postMessage: async () => '<svg viewBox="0 0 120 100"></svg>' };
  render('```mermaid\ngraph LR; A-->B\n```');
  await new Promise(resolve => setImmediate(resolve));
  const block = root.querySelector('.mermaid-rendered');
  assert.ok(block.matches('.has-bar'));
  assert.equal(window.getComputedStyle(block.querySelector('.blk-bar')).display, 'flex');
  assert.equal(block.querySelector('.blk-bar > span').textContent, 'Mermaid');
  assert.equal(block.querySelector('[aria-label="Show Mermaid source"]').getAttribute('aria-pressed'), 'false');
  assert.ok(block.querySelector('[aria-label="Expand"]'));
  assert.ok(block.querySelector('.blk-bar [aria-label="Copy"]'));
  resize(80);
  assert.ok(block.matches('.has-bar'));
});

test('appearance change preserves live annotations and tags height/rendered with lease and rev', async t => {
  const { root, window, messages } = page(t);
  let themeChanged = null;
  window.matchMedia = () => ({
    matches: false,
    addEventListener(type, fn) { if (type === 'change') themeChanged = fn; }
  });
  window.document.dispatchEvent(new window.Event('DOMContentLoaded'));
  root.getBoundingClientRect = () => ({ height: 180 });

  const text = 'Alpha beta gamma delta.';
  window.AH.render(text, {
    lease: 7,
    rev: 3,
    notes: [{ id: 1, start: 0, end: 5, quote: 'Alpha' }],
    pending: null
  });
  await new Promise(resolve => window.requestAnimationFrame(() => resolve()));
  assert.deepEqual(
    { ...messages.filter(m => m.name === 'rendered').at(-1).body },
    { height: 180, lease: 7, rev: 3 }
  );

  // Replace note 1 with note 2 after initial render, then trigger a dark/light appearance switch.
  window.AH.setNotes([{ id: 2, start: 6, end: 10, quote: 'beta' }]);
  assert.ok(themeChanged);
  themeChanged();
  await new Promise(resolve => window.requestAnimationFrame(() => resolve()));

  const marks = Array.from(root.querySelectorAll('mark[data-annotation-id]')).map(el => el.getAttribute('data-annotation-id'));
  assert.deepEqual(marks, ['2']);
  assert.deepEqual(
    { ...messages.filter(m => m.name === 'rendered').at(-1).body },
    { height: 180, lease: 7, rev: 3 }
  );
});

test('fitting tables pin short columns via colgroup and clear on overflow or card mode', t => {
  const { root, render, resize, messages, window } = page(t);
  window.HTMLTableCellElement.prototype.getBoundingClientRect = function () {
    return { width: [180, 56, 256][this.cellIndex] ?? 80 };
  };
  render('| Category | Count | Summary |\n| --- | --- | --- |\n| Main | 1 | Long summary text |');
  const block = root.querySelector('.table-block');
  const table = block.querySelector('table');

  // Initial viewport is 200px (< 240px scrollWidth), so table overflows with no fit colgroup.
  assert.ok(block.matches('.has-bar:not(.is-fit-table)'));
  assert.equal(table.querySelector('colgroup[data-ah-table-cols]'), null);

  // Widening to 900px lets the table fit: short columns pin to natural width and capped col stays auto.
  block.querySelector('.table-scroll').getBoundingClientRect = () => ({ width: 899.75 });
  resize(900);
  assert.ok(block.matches('.is-fit-table:not(.has-bar)'));
  assert.equal(window.getComputedStyle(table).width, '100%');
  assert.equal(window.getComputedStyle(table.querySelector('td')).maxWidth, 'none');
  const cols = Array.from(table.querySelectorAll('colgroup[data-ah-table-cols] col'));
  assert.deepEqual(cols.map(col => col.style.width), ['20.0056%', '6.224%', '']);

  // Expanded HTML snapshot remains free of injected colgroup markup.
  block.querySelector('[aria-label="Expand"]').click();
  assert.ok(!messages.at(-1).body.html.includes('data-ah-table-cols'));

  // Card mode removes is-fit-table and injected colgroup.
  block.querySelector('[aria-label="Card"]').click();
  assert.ok(block.matches('.is-card:not(.is-fit-table)'));
  assert.equal(table.querySelector('colgroup[data-ah-table-cols]'), null);
});

test('fitting tables with multiple capped columns measure uncapped widths and avoid crushing', t => {
  const { root, render, resize, window } = page(t);
  window.HTMLTableCellElement.prototype.getBoundingClientRect = function () {
    const block = this.closest('.table-block');
    const uncapped = !!(block && block.classList.contains('is-measuring-uncapped'));
    const widths = uncapped ? [398, 4821] : [256, 256];
    return { width: widths[this.cellIndex] ?? 80 };
  };
  render('| Item | Details |\n| --- | --- |\n| ./scripts/install.sh + verification | Very long multi-stage report |');
  const block = root.querySelector('.table-block');
  const table = block.querySelector('table');

  block.querySelector('.table-scroll').getBoundingClientRect = () => ({ width: 613 });
  resize(613);
  assert.ok(block.matches('.is-fit-table:not(.has-bar)'));
  assert.ok(!block.classList.contains('is-measuring-uncapped'));
  const cols = Array.from(table.querySelectorAll('colgroup[data-ah-table-cols] col'));
  assert.deepEqual(cols.map(col => col.style.width), ['30.3426%', '']);
});

test('a diagram process failure preserves the document and only the failed block is retried', async t => {
  const { root, window, messages, resize } = page(t);
  const calls = [];
  window.webkit.messageHandlers.drawDiagram = { postMessage: async request => {
    calls.push(request);
    if (calls.length === 1) throw Error('process ended');
    return '<svg viewBox="0 0 100 120"><text>' + request.id + '</text></svg>';
  } };
  window.AH.render('[Details](https://example.org)\n\n```mermaid\nA-->B\n```\n\n```mermaid\nC-->D\n```', { lease: 9, rev: 2 });
  const link = root.querySelector('a');
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(window.document.querySelector('script[src="mermaid.min.js"]'), null);
  assert.equal(calls.length, 2);
  assert.equal(calls[0].lease, 9);
  assert.equal(calls[0].rev, 2);
  const [failed, ok] = root.querySelectorAll('.mermaid-block');
  const otherSvg = ok.querySelector('svg');
  assert.ok(otherSvg);
  assert.equal(failed.querySelector('pre').textContent, 'A-->B\n');
  failed.querySelector('.mermaid-status button').click();
  await new Promise(resolve => setImmediate(resolve));
  resize(500);
  assert.deepEqual(calls.map(d => d.source), ['A-->B\n', 'C-->D\n', 'A-->B\n']);
  assert.equal(root.querySelector('a'), link);
  assert.equal(ok.querySelector('svg'), otherSvg);
  assert.equal(failed.querySelectorAll('.blk-bar').length, 1);
  assert.ok(failed.matches('.has-bar.mermaid-rendered:not(.mermaid-error)'));
  assert.equal(failed.querySelector('.mermaid-status'), null);
  failed.querySelector('.blk-bar [aria-label="Copy"]').click();
  assert.equal(messages.at(-1).body, 'A-->B\n');
});

test('a diagram reply cannot alter a recycled document', async t => {
  const { root, window, render } = page(t);
  let finish;
  window.webkit.messageHandlers.drawDiagram = { postMessage: () => new Promise(resolve => { finish = resolve; }) };
  render('```mermaid\nA-->B\n```');
  await new Promise(resolve => setImmediate(resolve));
  window.AH.reset();
  render('Next message');
  finish('<svg viewBox="0 0 100 120"></svg>');
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(root.textContent.trim(), 'Next message');
  assert.equal(root.querySelector('svg, .mermaid-status'), null);
});

test('a second failed attempt keeps one toolbar and one retry action', async t => {
  const { root, window } = page(t);
  let attempts = 0;
  window.webkit.messageHandlers.drawDiagram = { postMessage: async () => {
    attempts++;
    throw Error('unavailable');
  } };
  window.AH.render('```mermaid\nA-->B\n```', { strings: { retry: '重试' } });
  await new Promise(resolve => setImmediate(resolve));
  const retry = root.querySelector('.mermaid-status button');
  assert.equal(retry.textContent, '重试');
  assert.ok(retry.closest('.mermaid-status').nextElementSibling.matches('pre'));
  retry.click();
  retry.click();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(attempts, 2);
  assert.equal(root.querySelectorAll('.mermaid-status button').length, 1);
  assert.equal(root.querySelectorAll('.blk-bar').length, 1);
});

test('diagram limits cannot be bypassed through retry', async t => {
  const { root, window, render } = page(t);
  let draws = 0;
  window.webkit.messageHandlers.drawDiagram = { postMessage: async () => {
    draws++;
    return '<svg viewBox="0 0 100 120"></svg>';
  } };
  const block = text => '```mermaid\n' + text + '\n```';
  render([block('x'.repeat(40001)), ...Array(10).fill(block('A-->B'))].join('\n\n'));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(draws, 9);
  assert.equal(root.querySelectorAll('.mermaid-error').length, 2);
  assert.equal(root.querySelector('.mermaid-status button'), null);
});

test('a spanned HTML table never switches to cards or consumes the following Markdown table source', t => {
  const { root, render, messages } = page(t);
  const table = '<table><thead><tr><th colspan="4">Title</th></tr></thead><tbody><tr><td>A<br>B</td><td>C</td><td>D</td><td>E</td></tr></tbody></table>';
  const md = '| Name<br>part | B | C |\n| --- | --- | --- |\n| 1<br>2 | x | y |';
  render(table + '\n\n' + md);
  const [first, second] = root.querySelectorAll('.table-block');
  assert.equal(first.querySelector('[aria-label="Card"]'), null);
  first.querySelector('[aria-label="Expand"]').click();
  assert.equal(messages.at(-1).body.gridOnly, true);
  assert.match(messages.at(-1).body.text, /<th colspan="4">/);
  assert.equal(second.querySelector('td').dataset.colLabel, 'Name part');
  second.querySelector('[aria-label="Expand"]').click();
  assert.equal(messages.at(-1).body.text, md);
  assert.match(messages.at(-1).body.html, /1<br>2/);
});

test('the phone ships the current desktop codeHighlight bundle', () => {
  const repoRoot = path.resolve(__dirname, '../../..');
  const srcHash = crypto.createHash('sha256')
    .update(fs.readFileSync(path.join(repoRoot, 'src/lib/codeHighlight.ts')))
    .digest('hex');
  const pkg = JSON.parse(fs.readFileSync(path.join(repoRoot, 'node_modules/@pierre/highlights/package.json'), 'utf8'));
  const bundle = fs.readFileSync(path.join(repoRoot, 'ios/AskHuman/Resources/WebMarkdown/codeHighlight.js'), 'utf8');
  const firstLine = bundle.split('\n', 1)[0];
  assert.ok(firstLine.includes(srcHash), 'Run node ios/Tools/web-markdown/build-code-highlight.mjs');
  assert.ok(firstLine.includes(`@pierre/highlights ${pkg.version}`), 'Run ios/Tools/web-markdown/sync.sh');
});

test('WebMarkdown highlights explicit fenced code with dual themes and preserves annotation offsets and copy text', async t => {
  const dir = path.resolve(__dirname, '../../AskHuman/Resources/WebMarkdown');
  const dom = new JSDOM('<div id="content"></div>', { runScripts: 'outside-only', pretendToBeVisual: true });
  t.after(() => dom.window.close());
  const { window } = dom;
  // jsdom omits Web Streams and TextEncoder/TextDecoder globals that iOS 17+ WKWebView provides natively.
  for (const key of ['TransformStream', 'TextEncoder', 'TextDecoder', 'WebAssembly']) {
    if (window[key] === undefined && globalThis[key] !== undefined) window[key] = globalThis[key];
  }
  const messages = [];
  window.webkit = { messageHandlers: new Proxy({}, {
    get: (handlers, name) => handlers[name] ?? ({ postMessage: body => messages.push({ name, body }) })
  }) };
  window.ResizeObserver = class { observe() {} disconnect() {} };
  for (const file of ['markdown-it.min.js', 'markdownHtml.js', 'codeHighlight.js', 'render.js', 'annotations.js', 'notes.js']) {
    window.eval(fs.readFileSync(path.join(dir, file), 'utf8'));
  }

  // Late-ready upgrade: render before WASM settles while a non-collapsed selection sits inside
  // the code block; verify the selection survives WASM readiness and the block upgrades once the
  // selection clears.
  const swiftCode = 'struct Item: Sendable {\n  let count = 42 // 中文\n}';
  const plainCode = 'const staysPlain = true;';
  const cppCode = 'int main() { return 0; }';
  const source = 'Intro\n\n```swift\n' + swiftCode + '\n```\n\n```c\\+\\+\n' + cppCode + '\n```\n\n```\n' + plainCode + '\n```';
  window.AH.render(source, {});

  const root = window.document.getElementById('content');
  const swiftCodeEl = root.querySelector('.code-block[data-lang="swift"] code');
  const cppBlock = root.querySelector('.code-block[data-lang="c++"]');
  assert.ok(cppBlock, 'escaped c\\+\\+ fence unescapes to data-lang="c++"');

  const sel = window.getSelection();
  const range = window.document.createRange();
  range.setStart(swiftCodeEl.firstChild, 0);
  range.setEnd(swiftCodeEl.firstChild, 11);
  sel.removeAllRanges();
  sel.addRange(range);

  const loaded = await window.AHCodeHighlight.ensureCodeHighlightLoaded();
  assert.equal(loaded, true);

  // Escaped c++ upgraded immediately, while selected swift block kept the user's selection intact.
  assert.ok(cppBlock.querySelectorAll('.ah-hl').length > 0);
  assert.equal(sel.toString(), 'struct Item');
  assert.equal(swiftCodeEl.querySelectorAll('.ah-hl').length, 0);

  // Clearing the selection triggers the deferred in-place upgrade.
  sel.removeAllRanges();
  window.document.dispatchEvent(new window.Event('selectionchange'));
  assert.ok(swiftCodeEl.querySelectorAll('.ah-hl').length > 0);

  const swiftBlock = root.querySelector('.code-block[data-lang="swift"]');
  const plainBlock = root.querySelector('.code-block[data-lang=""]');
  assert.ok(swiftBlock.querySelectorAll('.ah-hl').length > 0);
  assert.equal(swiftBlock.querySelector('code').textContent, swiftCode + '\n');
  assert.equal(plainBlock.querySelectorAll('.ah-hl').length, 0);

  // Annotation coordinates stay byte-exact with syntax spans present.
  const fullText = window.AHAnnotations.textOf(root);
  assert.ok(fullText.includes(swiftCode));
  assert.ok(fullText.includes(plainCode));

  // Synchronous render path once WASM is warm.
  window.AH.render('```ts\nexport const ok = true;\n```', {});
  const tsCode = root.querySelector('.code-block[data-lang="ts"] code');
  assert.ok(tsCode.querySelectorAll('.ah-hl').length > 0);
  assert.equal(tsCode.textContent, 'export const ok = true;\n');
  const style = tsCode.querySelector('.ah-hl').getAttribute('style') || '';
  assert.ok(style.includes('--hl-l:') && style.includes('--hl-d:'));

  // Copy button still posts the exact plain code text.
  root.querySelector('.code-block[data-lang="ts"] .code-copy').click();
  assert.equal(messages.at(-1).name, 'copy');
  assert.equal(messages.at(-1).body, 'export const ok = true;\n');

  // Aggregate document span budget caps dense repeated fences on iOS as well.
  const denseFence = '```json\n[' + Array.from({ length: 1800 }, (_, i) => i % 10).join(',') + ']\n```';
  window.AH.render(Array.from({ length: 20 }, () => denseFence).join('\n\n'), {});
  const totalSpans = root.querySelectorAll('.ah-hl').length;
  assert.ok(totalSpans > 0 && totalSpans <= 30000, `expected bounded spans, got ${totalSpans}`);
});
