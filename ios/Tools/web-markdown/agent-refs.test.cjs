// Run with `node --test ios/Tools/web-markdown/agent-refs.test.cjs` after installing the repo's JS dependencies.
//
// Links to an Agent session (`[label](askhuman://agent/<kind>:<id_or_prefix>)`, docs/specs/agent-refs.md §2, §7)
// are drawn as inline chips showing the Agent's brand badge, tiny live status dot, and live latest session title.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { JSDOM } = require('jsdom');

const resources = path.resolve(__dirname, '../../AskHuman/Resources/WebMarkdown');
const fixture = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../../Fixtures/wire-v1/agent_refs.json'), 'utf8'));

function page(t) {
  const dom = new JSDOM('<div id="content"></div>', { runScripts: 'outside-only', pretendToBeVisual: true });
  t.after(() => dom.window.close());
  const { window } = dom;
  const messages = [];
  window.webkit = {
    messageHandlers: new Proxy({}, {
      get: (_, name) => ({ postMessage: body => messages.push({ name, body }) })
    })
  };
  window.ResizeObserver = class { observe() {} disconnect() {} };
  for (const file of ['markdown-it.min.js', 'markdownHtml.js', 'render.js']) {
    window.eval(fs.readFileSync(path.join(resources, file), 'utf8'));
  }
  const root = window.document.getElementById('content');
  return {
    window,
    root,
    messages,
    render: (source, agentRefs, strings = {}) => window.AH.render(source, { agentRefs, strings }),
    chips: () => [...root.querySelectorAll('a.md-agent-ref')]
  };
}

test('AH._agentRefTarget passes 100% of ios/Fixtures/wire-v1/agent_refs.json hrefs', t => {
  const { window } = page(t);
  assert.ok(fixture.hrefs.length > 0);
  for (const { href, kind, id, key, why } of fixture.hrefs) {
    const actual = window.AH._agentRefTarget(href);
    if (key === null) {
      assert.equal(actual, null, `${JSON.stringify(href)}: ${why}`);
    } else {
      assert.deepEqual({ ...actual }, { kind, id, key }, `${JSON.stringify(href)}: ${why}`);
    }
  }
  // Unicode Kelvin sign U+212A must not fold to ASCII 'k'.
  assert.equal(window.AH._agentRefTarget('as\u212Ahuman://agent/codex:abcd1234'), null);
});

test('renders all 5 states, ambiguous, and missing agentRefs with exact DOM attributes and tooltips', t => {
  const { render, chips } = page(t);
  render([
    '[old working](askhuman://agent/codex:0195a1b2-3c4d-7e8f)',
    '[old waiting](askhuman://agent/claude:abcd1234)',
    '[old idle](askhuman://agent/cursor:sess_2026.01-a1)',
    '[old ended](askhuman://agent/antigravity:a1b2c3d4)',
    '[old gone](askhuman://agent/grok:12345678)',
    '[ambig label](askhuman://agent/pi:12345678)',
    '[missing entry](askhuman://agent/DSH:87654321)',
  ].join('\n\n'), {
    'codex:0195a1b2-3c4d-7e8f': {
      agentKind: 'codex',
      title: 'Fix login test',
      state: 'working',
      resolvedId: 'codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b',
    },
    'claude:abcd1234': {
      agentKind: 'claude',
      title: 'Review PR #42',
      state: 'waiting',
      resolvedId: 'claude:abcd12345678',
    },
    'cursor:sess_2026.01-a1': {
      agentKind: 'cursor',
      title: 'Refactor router',
      state: 'idle',
      resolvedId: 'cursor:sess_2026.01-a1',
    },
    'antigravity:a1b2c3d4': {
      agentKind: 'antigravity',
      title: 'Ship release notes',
      state: 'ended',
      resolvedId: 'antigravity:a1b2c3d4-0000-4000-8000-000000000001',
    },
    'grok:12345678': {
      agentKind: 'grok',
      title: 'Evicted session title',
      state: 'gone',
      resolvedId: 'grok:1234567890abcdef',
    },
    'pi:12345678': {
      agentKind: 'pi',
      title: 'Should not override when ambiguous',
      state: 'working',
      resolvedId: 'pi:1234567890',
      ambiguous: true,
    },
  });

  const found = chips();
  assert.equal(found.length, 7);

  // 1. working
  assert.equal(found[0].dataset.agentRef, 'codex:0195a1b2-3c4d-7e8f');
  assert.equal(found[0].dataset.agentKind, 'codex');
  assert.equal(found[0].dataset.agentResolved, 'codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b');
  assert.equal(found[0].textContent, 'Fix login test');
  assert.ok(found[0].classList.contains('is-working'));
  assert.ok(!found[0].classList.contains('is-unavailable'));
  assert.equal(found[0].title, 'Working');

  // 2. waiting
  assert.ok(found[1].classList.contains('is-waiting'));
  assert.equal(found[1].dataset.agentKind, 'claude');
  assert.equal(found[1].textContent, 'Review PR #42');
  assert.equal(found[1].title, 'Waiting for your reply');

  // 3. idle
  assert.ok(found[2].classList.contains('is-idle'));
  assert.equal(found[2].dataset.agentKind, 'cursor');
  assert.equal(found[2].textContent, 'Refactor router');
  assert.equal(found[2].title, 'Idle');

  // 4. ended (muted, remains tappable)
  assert.ok(found[3].classList.contains('is-ended'));
  assert.ok(!found[3].classList.contains('is-unavailable'));
  assert.equal(found[3].dataset.agentKind, 'antigravity');
  assert.equal(found[3].textContent, 'Ship release notes');
  assert.equal(found[3].title, 'Ended');

  // 5. gone (non-tappable, still displays historical title)
  assert.ok(found[4].classList.contains('is-gone'));
  assert.ok(found[4].classList.contains('is-unavailable'));
  assert.equal(found[4].getAttribute('aria-disabled'), 'true');
  assert.equal(found[4].dataset.agentKind, 'grok');
  assert.equal(found[4].textContent, 'Evicted session title');
  assert.equal(found[4].title, 'Session not found');

  // 6. ambiguous (fail-closed: forces gone + is-ambiguous + is-unavailable, keeps author label, omits resolvedId)
  assert.ok(found[5].classList.contains('is-gone'));
  assert.ok(found[5].classList.contains('is-ambiguous'));
  assert.ok(found[5].classList.contains('is-unavailable'));
  assert.equal(found[5].dataset.agentResolved, undefined);
  assert.equal(found[5].textContent, 'ambig label');
  assert.equal(found[5].title, 'Ambiguous session reference');

  // 7. missing from options.agentRefs (defaults to is-gone + is-unavailable, kind normalized from URL)
  assert.equal(found[6].dataset.agentRef, 'dsh:87654321');
  assert.equal(found[6].dataset.agentKind, 'dsh');
  assert.ok(found[6].classList.contains('is-gone'));
  assert.ok(found[6].classList.contains('is-unavailable'));
  assert.equal(found[6].textContent, 'missing entry');
  assert.equal(found[6].title, 'Session not found');
});

test('escapes live titles, collapses internal newlines, falls back to author label or short ID, and keeps non-text decoration out of textContent', t => {
  const { render, chips, root } = page(t);
  render(
    'check [old](askhuman://agent/codex:abcd1234) and [ml](askhuman://agent/pi:11223344) and [](askhuman://agent/claude:a1b2c3d4-0000-4000-8000-000000000001) and [](askhuman://agent/cursor:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b) and [author **bold**](askhuman://agent/grok:12345678)',
    {
      'codex:abcd1234': { agentKind: 'codex', title: '<img src=x onerror=alert(1)> & Fix', state: 'working' },
      'pi:11223344': { agentKind: 'pi', title: '  Line one\r\n\nLine two\n  ', state: 'working' },
      'claude:a1b2c3d4-0000-4000-8000-000000000001': { agentKind: 'claude', title: ' \r\n  ', state: 'idle' },
      'cursor:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b': { agentKind: 'cursor', title: null, state: 'working' },
      'grok:12345678': { agentKind: 'grok', title: null, state: 'idle' },
    }
  );
  const found = chips();
  assert.equal(found.length, 5);
  assert.equal(found[0].textContent, '<img src=x onerror=alert(1)> & Fix');
  assert.equal(root.querySelectorAll('img').length, 0, 'HTML in live title must be escaped, never parsed');
  assert.equal(found[1].textContent, 'Line one Line two', 'internal CR/LF in live title must collapse to a single space');
  assert.equal(found[2].textContent, 'a1b2c3d4', 'empty author label with UUIDv4 falls back to 8-char short ID');
  assert.equal(found[3].textContent, '0195a1b2-3c4d-7e8f', 'empty author label with UUIDv7 falls back to 18-char short ID');
  assert.equal(found[4].textContent, 'author bold', 'author formatting stays intact when no live title');
  assert.equal(
    root.textContent.trim(),
    'check <img src=x onerror=alert(1)> & Fix and Line one Line two and a1b2c3d4 and 0195a1b2-3c4d-7e8f and author bold'
  );
});

test('uses localized options.strings, handles unknown/prototype keys safely, and clears state on reset/re-render', t => {
  const { render, chips, window } = page(t);
  render(
    '[a](askhuman://agent/codex:constructor) [b](askhuman://agent/codex:abcd1234)',
    { 'codex:abcd1234': { agentKind: 'codex', title: 'Live', state: 'working' } },
    { agentWorking: '工作中', agentGone: '找不到会话' }
  );
  let found = chips();
  assert.equal(found[0].title, '找不到会话');
  assert.ok(found[0].classList.contains('is-gone'));
  assert.equal(found[1].title, '工作中');
  assert.equal(found[1].textContent, 'Live');

  // Re-rendering without agentRefs forgets previous state.
  render('[b](askhuman://agent/codex:abcd1234)', {});
  found = chips();
  assert.ok(found[0].classList.contains('is-gone'));
  assert.equal(found[0].textContent, 'b');

  // Reset clears agentRefs before pooled reuse.
  render('[b](askhuman://agent/codex:abcd1234)', { 'codex:abcd1234': { agentKind: 'codex', title: 'Live', state: 'working' } });
  assert.equal(window.AH.reset(), 1);
  window.AH.render('[b](askhuman://agent/codex:abcd1234)');
  assert.ok(chips()[0].classList.contains('is-gone'));
});

test('non-agent links stay unaffected and link-icons.css embeds all 7 official agent badges and light/dark status dots', async () => {
  const { updateLinkIconsCss } = await import('./gen-agent-badges.mjs');
  assert.deepEqual(updateLinkIconsCss({ check: true }), [], 'agent badges in link-icons.css must match ios/Tools/agent-logos/*.svg');

  const css = fs.readFileSync(path.join(resources, 'link-icons.css'), 'utf8');
  for (const kind of ['claude', 'codex', 'cursor', 'grok', 'pi', 'antigravity', 'dsh']) {
    assert.ok(
      css.includes(`.markdown-body a.md-agent-ref[data-agent-kind="${kind}"]`),
      `missing CSS brand badge rule for ${kind}`
    );
  }
  const dark = css.split('.theme-dark .markdown-body a.md-agent-ref {')[1].split('}')[0];
  const system = css.match(/@media \(prefers-color-scheme: dark\)\s*\{\s*:root:not\(\.theme-light\) \.markdown-body a\.md-agent-ref \{([^}]+)\}/);
  assert.equal(
    system?.[1].trim().replace(/\n +/g, '\n'),
    dark.trim().replace(/\n +/g, '\n'),
    'prefers-color-scheme dark agent status dots must match .theme-dark'
  );
  for (const state of ['working', 'waiting', 'idle', 'ended', 'gone']) {
    assert.ok(css.includes(`--agent-dot-${state}:`), `missing --agent-dot-${state}`);
  }
});

const key = 'codex:abcd1234-0000-4000-8000-000000000001';
const href = 'askhuman://agent/' + key;
const refs = (state, title = 'Live', extra = {}) => ({ [key]: { state, title, ...extra } });

test('updates state, localized tooltips, resolution and navigation on the same chip', t => {
  const { window, render, chips } = page(t);
  render(`[author](${href})`, refs('working'), { agentIdle: '空闲', agentGone: '找不到会话' });
  const [chip] = chips();
  const text = chip.firstChild;
  for (const [state, tooltip] of [['idle', '空闲'], ['ended', 'Ended'], ['gone', '找不到会话'], ['working', 'Working']]) {
    const extra = state === 'idle' ? { resolvedId: key, agentKind: 'pi' } : {};
    assert.equal(window.AH.updateAgentRefs(refs(state, ' Live\n', extra)), 1);
    assert.equal(chips()[0], chip);
    assert.equal(chip.firstChild, text);
    assert.equal(chip.title, tooltip);
    assert.equal(chip.dataset.agentResolved, extra.resolvedId);
    assert.equal(chip.dataset.agentKind, extra.agentKind || 'codex');
    assert.equal(chip.className, 'md-agent-ref is-' + state + (state === 'gone' ? ' is-unavailable' : ''));
    assert.equal(chip.getAttribute('aria-disabled'), state === 'gone' ? 'true' : null);
    assert.equal(chip.getAttribute('href'), state === 'gone' ? null : href);
  }
  assert.equal(window.AH.updateAgentRefs(refs('working')), 0);
});

test('restores each authored label or short ID on ambiguity, blank titles and removal', t => {
  const { window, render, chips } = page(t);
  render(`[author](${href}) [author **bold**](${href}) [](${href})`, refs('working'), { agentAmbiguous: '会话不唯一' });
  const found = chips();
  const labels = () => found.map(chip => chip.innerHTML);
  const original = ['author', 'author <strong>bold</strong>', 'abcd1234'];
  assert.deepEqual(labels(), ['Live', 'Live', 'Live']);
  window.AH.updateAgentRefs(refs('working', 'Other', { ambiguous: true, resolvedId: key }));
  assert.deepEqual(labels(), original);
  for (const chip of found) {
    assert.equal(chip.title, '会话不唯一');
    assert.ok(chip.classList.contains('is-ambiguous'));
    assert.ok(!chip.hasAttribute('href'));
    assert.equal(chip.dataset.agentResolved, undefined);
  }
  for (const fallback of [refs('idle', null), refs('idle', ' \n '), {}, null]) {
    window.AH.updateAgentRefs(refs('waiting', ' <img src=x>\r\n\n& Test '));
    for (const chip of found) {
      assert.equal(chip.textContent, '<img src=x> & Test');
      assert.equal(chip.children.length, 0);
      assert.equal(chip.getAttribute('href'), href);
      assert.equal(chip.title, 'Waiting for your reply');
      assert.ok(!chip.classList.contains('is-ambiguous'));
    }
    window.AH.updateAgentRefs(fallback);
    assert.deepEqual(labels(), original);
    if (!fallback?.[key]) assert.ok(found[0].classList.contains('is-gone'));
  }
});

test('keeps active selections outside the chip and inside an unchanged title', t => {
  const { window, root, render, chips } = page(t);
  render(`Outside [author](${href})`, refs('working'));
  const selection = window.getSelection();
  function selected(node, next) {
    selection.setBaseAndExtent(node, 1, node, 4);
    const range = selection.getRangeAt(0);
    const text = selection.toString();
    window.AH.updateAgentRefs(next);
    assert.equal(selection.getRangeAt(0), range);
    assert.equal(selection.anchorNode, node);
    assert.equal(selection.toString(), text);
  }
  selected(root.firstChild.firstChild, refs('working', 'Changed'));
  selected(chips()[0].firstChild, refs('idle', 'Changed'));
});

test('keeps automatic and manually opened HTML preview frames mounted', t => {
  const { window, root, render } = page(t);
  render([`[author](${href})`, '```html preview\n<p>auto</p>\n```', '```html\n<p>manual</p>\n```'].join('\n\n'), {});
  const toggle = root.querySelector('[aria-label="Preview HTML"]');
  toggle.click();
  const frames = () => [...root.querySelectorAll('iframe.html-preview-frame')];
  const before = frames();
  assert.equal(before.length, 2);
  window.AH.updateAgentRefs(refs('working'));
  assert.equal(frames()[0], before[0]);
  assert.equal(frames()[1], before[1]);
  assert.equal(toggle.getAttribute('aria-pressed'), 'true');
  assert.ok(root.querySelector('.html-code-block.is-html-previewing'));
  toggle.click();
  assert.equal(toggle.getAttribute('aria-pressed'), 'false');
});

test('reports a changed height and retains live refs on theme redraw', async t => {
  const { window, root, messages, render, chips } = page(t);
  const media = new window.EventTarget();
  window.matchMedia = () => media;
  await new Promise(resolve => window.addEventListener('DOMContentLoaded', resolve, { once: true }));
  root.getBoundingClientRect = () => ({ height: root.textContent.length > 5 ? 54 : 27 });
  render(`[old](${href})`, refs('working'));
  await new Promise(resolve => window.requestAnimationFrame(resolve));
  window.AH.updateAgentRefs(refs('idle', 'Longer title'));
  assert.deepEqual(messages.filter(m => m.name === 'height').map(m => m.body), [27, 54]);
  const [before] = chips();
  media.dispatchEvent(new window.Event('change'));
  assert.notEqual(chips()[0], before);
  assert.equal(chips()[0].textContent, 'Longer title');
  assert.equal(chips()[0].title, 'Idle');
});

test('keeps the text node and selection when a plain authored label already equals liveTitle', t => {
  const { window, render, chips } = page(t);
  render(`[Same](${href}) [**Same**](${href})`, {});
  const [plain, formatted] = chips();
  const textNode = plain.firstChild;
  const selection = window.getSelection();
  selection.setBaseAndExtent(textNode, 1, textNode, 3);
  const range = selection.getRangeAt(0);

  window.AH.updateAgentRefs(refs('working', 'Same'));
  assert.equal(plain.firstChild, textNode);
  assert.equal(selection.getRangeAt(0), range);
  assert.equal(selection.anchorNode, textNode);
  assert.equal(selection.toString(), 'am');
  assert.equal(formatted.innerHTML, 'Same');

  // Reverting from identical liveTitle back to plain authored label also preserves the text node and selection.
  window.AH.updateAgentRefs(refs('idle', null));
  assert.equal(plain.firstChild, textNode);
  assert.equal(selection.getRangeAt(0), range);
  assert.equal(selection.anchorNode, textNode);
  assert.equal(selection.toString(), 'am');
  assert.equal(formatted.innerHTML, '<strong>Same</strong>');
});

test('relocates notes.js highlights and overlapId when a chip title changes length', async t => {
  const dom = new JSDOM('<div id="content"></div>', { runScripts: 'outside-only', pretendToBeVisual: true });
  t.after(() => dom.window.close());
  const { window } = dom;
  const messages = [];
  window.webkit = {
    messageHandlers: new Proxy({}, {
      get: (_, name) => ({ postMessage: body => messages.push({ name, body }) }),
    }),
  };
  window.ResizeObserver = class { observe() {} disconnect() {} };
  for (const file of ['markdown-it.min.js', 'markdownHtml.js', 'render.js', 'annotations.js', 'notes.js']) {
    window.eval(fs.readFileSync(path.join(resources, file), 'utf8'));
  }
  const root = window.document.getElementById('content');
  const quote = 'target words';
  window.AH.render(`See [old](${href}) then ${quote}.`, {
    agentRefs: refs('working', 'Hi'),
    notes: [{ id: 7, quote, start: 12, end: 24 }],
  });
  const initialNotes = messages.filter(m => m.name === 'notes');
  assert.equal(initialNotes.length, 1);
  assert.deepEqual(JSON.parse(JSON.stringify(initialNotes[0].body)), [{ id: 7, start: 12, end: 24, located: true }]);

  // State-only update without text change does not redraw notes.
  window.AH.updateAgentRefs(refs('idle', 'Hi'));
  assert.equal(messages.filter(m => m.name === 'notes').length, 1);

  // Expanding the chip title shifts "target words" and must re-sync placed offsets for overlapId.
  window.AH.updateAgentRefs(refs('idle', 'Much longer live title'));
  const updatedNotes = messages.filter(m => m.name === 'notes');
  assert.equal(updatedNotes.length, 2);
  const expectedStart = root.textContent.indexOf(quote);
  assert.deepEqual(JSON.parse(JSON.stringify(updatedNotes[1].body)), [{ id: 7, start: expectedStart, end: expectedStart + quote.length, located: true }]);

  const mark = root.querySelector('mark[data-annotation-id="7"]');
  assert.ok(mark);
  const selection = window.getSelection();
  selection.setBaseAndExtent(mark.firstChild, 0, mark.firstChild, 6);
  window.document.dispatchEvent(new window.Event('selectionchange'));
  await new Promise(resolve => window.requestAnimationFrame(resolve));
  const lastSelection = messages.filter(m => m.name === 'selection').at(-1)?.body;
  assert.deepEqual(JSON.parse(JSON.stringify(lastSelection)), {
    quote: 'target',
    start: expectedStart,
    end: expectedStart + 6,
    overlapId: 7,
  });
});
