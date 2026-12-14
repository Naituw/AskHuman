// Run with node --test ios/Tools/web-markdown/todo-refs.test.cjs after installing the repo's JS dependencies.
//
// Links to a todo (`[label](askhuman://todo/<id>)`, docs/specs/todo-collaboration.md D7) are drawn as chips whose look follows
// the state the app passes in. The rules of the target are the ones every side checks against the shared fixture.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { JSDOM } = require('jsdom');

const resources = path.resolve(__dirname, '../../AskHuman/Resources/WebMarkdown');
const fixture = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../../Fixtures/wire-v1/todo_refs.json'), 'utf8'));
const inlineSpacing = require('../../Fixtures/wire-v1/inline_spacing.json');

function page(t) {
  const dom = new JSDOM('<div id="content"></div>', { runScripts: 'outside-only', pretendToBeVisual: true });
  t.after(() => dom.window.close());
  const { window } = dom;
  const messages = [];
  window.webkit = { messageHandlers: new Proxy({}, {
    get: (_, name) => ({ postMessage: body => messages.push({ name, body }) })
  }) };
  window.ResizeObserver = class { observe() {} disconnect() {} };
  for (const file of ['markdown-it.min.js', 'render.js']) {
    window.eval(fs.readFileSync(path.join(resources, file), 'utf8'));
  }
  const root = window.document.getElementById('content');
  return {
    window, root, messages,
    render: (source, todoRefs) => window.AH.render(source, { todoRefs, strings: {} }),
    chips: () => [...root.querySelectorAll('a.md-todo-ref')]
  };
}

test('the phone and desktop keep the same inline boundaries without altering the original text', t => {
  const { render, root } = page(t);
  for (const { source, text, gaps } of inlineSpacing) {
    render(source, {});
    assert.equal(root.textContent.trim(), text, source);
    assert.deepEqual([...root.querySelectorAll('a,code')].map(el => {
      const start = el.hasAttribute('data-md-before'), end = el.hasAttribute('data-md-after');
      return start && end ? 'both' : start ? 'start' : end ? 'end' : 'none';
    }), gaps, source);
  }
});

test('the page reads the id of a target as every other side does', t => {
  const { window } = page(t);
  for (const { href, id, why } of fixture.hrefs) {
    assert.equal(window.AH._todoRefId(href), id, `${JSON.stringify(href)}: ${why}`);
  }
});

test('a link to a todo is a chip that carries the id and the look of its state', t => {
  const { render, chips } = page(t);
  render([
    '[waits](askhuman://todo/a1)',
    '[works](askhuman://todo/b2)',
    '[done](askhuman://todo/c3)',
    '[away](askhuman://todo/d4)',
    '[plain](askhuman://todo/e5)',
    '[unknown](askhuman://todo/f6)',
  ].join('\n\n'), { a1: 'waiting', b2: 'claimed', c3: 'done', d4: 'gone', e5: 'pending' });
  const found = chips();
  assert.deepEqual(found.map(chip => chip.dataset.todoRef), ['a1', 'b2', 'c3', 'd4', 'e5', 'f6']);
  assert.deepEqual(found.map(chip => chip.textContent), ['waits', 'works', 'done', 'away', 'plain', 'unknown']);
  assert.ok(found[0].classList.contains('is-waiting'));
  assert.ok(found[1].classList.contains('is-claimed'));
  assert.ok(found[2].classList.contains('is-done'));
  assert.ok(found[3].classList.contains('is-gone'));
  assert.ok(found[4].classList.contains('is-pending'));
  assert.ok(![...found[5].classList].some(name => name.startsWith('is-')), 'a todo the app said nothing of has no state');
  assert.equal(found[0].title, 'Waiting for your reply');
  assert.equal(found[5].title, '', 'no state, no words for it');
});

test('a chip stays an ordinary link, so a tap reaches the app like any other', t => {
  const { render, chips } = page(t);
  render('[label](askhuman://todo/abc-1)', { 'abc-1': 'pending' });
  const [chip] = chips();
  assert.equal(chip.getAttribute('href'), 'askhuman://todo/abc-1');
});

test('a state the app does not know, and ids that are names of objects, make no class of their own', t => {
  const { render, chips } = page(t);
  render('[x](askhuman://todo/a1) [y](askhuman://todo/constructor) [z](askhuman://todo/__proto__)', {
    a1: 'weird state "><b>',
  });
  for (const chip of chips()) {
    assert.ok(![...chip.classList].some(name => name.startsWith('is-')), `${chip.dataset.todoRef} has no state class`);
  }
  assert.equal(chips().length, 3);
});

test('what is not a todo link is not drawn as a chip', t => {
  const { render, chips, root } = page(t);
  render([
    '[a path](askhuman://todo/a/b)',
    '[another host](askhuman://other/abc)',
    '[web](https://example.com/todo/abc)',
    '[spaced](askhuman://todo/a%20b)',
  ].join('\n\n'), { abc: 'waiting' });
  assert.equal(chips().length, 0);
  assert.equal(root.querySelectorAll('a').length >= 3, true, 'they are still links');
});

test('the labels of the chips are the text of the page and the state is no text', t => {
  const { render, root } = page(t);
  render('see [Fix the **login**](askhuman://todo/a1) now', { a1: 'done' });
  assert.equal(root.textContent.trim(), 'see Fix the login now');
});

test('the states a page was given are forgotten when it is given a text again', t => {
  const { render, chips } = page(t);
  render('[x](askhuman://todo/a1)', { a1: 'waiting' });
  assert.ok(chips()[0].classList.contains('is-waiting'));
  render('[x](askhuman://todo/a1)', {});
  assert.ok(!chips()[0].classList.contains('is-waiting'));
});

test('a page that is handed back to the pool forgets the states', t => {
  const { render, chips, window } = page(t);
  render('[x](askhuman://todo/a1)', { a1: 'waiting' });
  assert.equal(window.AH.reset(), 1);
  render('[x](askhuman://todo/a1)');
  assert.ok(!chips()[0].classList.contains('is-waiting'));
});

test('only a tap on a relative document link asks the phone to open a file', t => {
  const { window, root, messages } = page(t);
  const markdown = [
    '[Guide](../docs/Guide%20one.md#L3) [Config](../../cliff.toml) [Page](https://example.org)',
    '[Local](/tmp/doc.md) [Jump](#top) [Mail](mailto:user@example.org) ![Image](demo.jpg)',
    '[todo](askhuman://todo/a1) [Drive](C:/work/file.md) [External](//example.org)',
  ].join('\n');
  const opens = () => messages.filter(m => m.name === 'openInlineAsset');
  window.AH.render(markdown, { attachmentLinks: true, lease: 1, rev: 2 });
  const active = [...root.querySelectorAll('a[data-inline-ref]')];
  assert.deepEqual(active.map(a => a.textContent), ['Guide', 'Config']);
  assert.equal(root.querySelector('a[href^="../"],img[src="demo.jpg"]'), null);
  assert.equal(active[0].getAttribute('href'), '#');
  assert.equal(opens().length, 0);
  active[0].click();
  assert.equal(opens().length, 1);
  assert.equal(opens()[0].body.href, '../docs/Guide%20one.md#L3');
  assert.equal(opens()[0].body.rev, 2);
  assert.equal(root.querySelector('a.md-todo-ref').dataset.todoRef, 'a1');
  assert.ok(root.querySelector('a[href="https://example.org"]'));
  window.AH.reset();
  window.AH.render(markdown, {});
  assert.equal(root.querySelectorAll('a[data-inline-ref]').length, 0);
});
