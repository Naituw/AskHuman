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
