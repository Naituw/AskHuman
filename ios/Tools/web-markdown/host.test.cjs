const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const path = require('node:path');
const { JSDOM } = require('jsdom');

const read = file => readFileSync(path.join(__dirname, '../../AskHuman/Resources/WebMarkdown', file), 'utf8');
const androidConfig = {
  inlineImageBase: 'https://inline.askhuman.invalid/img/',
  htmlSandboxBase: 'https://sandbox.askhuman.invalid/',
};

function page(t, android, standalone = false) {
  const dom = new JSDOM(read('index.html'), { runScripts: 'outside-only', pretendToBeVisual: true });
  t.after(() => dom.window.close());
  const { window } = dom;
  window.ResizeObserver = class { observe() {} disconnect() {} };
  const messages = [];
  function post(name, body) { messages.push({ name, body }); }
  async function invoke(name, body) {
    messages.push({ name, body, request: true });
    if (name === 'documentThumbnail') return 'AA==';
    if (name === 'drawDiagram') return '<svg viewBox="0 0 80 40"><text>Diagram</text></svg>';
  }
  if (android) {
    window.AHHost = { post, invoke };
    window.AHConfig = androidConfig;
  } else {
    window.webkit = { messageHandlers: new Proxy({}, {
      get: (_, name) => {
        const handler = ['drawDiagram', 'documentThumbnail'].includes(name) ? invoke : post;
        return { postMessage: body => handler(name, body) };
      },
    }) };
  }
  const scripts = standalone ? ['htmlFindScript.js', 'find.js'] :
    ['markdown-it.min.js', 'markdownHtml.js', 'render.js', 'annotations.js', 'notes.js', 'htmlFindScript.js', 'find.js'];
  for (const script of scripts) window.eval(read(script));
  return { window, root: window.document.querySelector('#content'), messages };
}

for (const android of [false, true]) {
  const platform = android ? 'Android' : 'WebKit';
  test(platform + ' routes notes, find and HTML registration and uses the local asset origins', t => {
    const { window, root, messages } = page(t, android);
    const base = android ? androidConfig.inlineImageBase : 'ah-inline://img/';
    const sandbox = android ? androidConfig.htmlSandboxBase : 'ah-html://sandbox/';
    const key = window.AH._inlineRefKey('picture.png');
    window.AH.render('Hello\n\n![picture](picture.png)\n\n```html preview\n<p>Preview</p>\n```', {
      inlineMap: { [key]: { status: 'file', assetId: 'img1', hasThumb: true } },
    });
    const image = root.querySelector('img');
    assert.equal(image.src, base + 'img1');
    window.AH.refreshInlineImage('img1', 7);
    assert.equal(image.src, base + 'img1?v=7');
    const frame = root.querySelector('iframe');
    const { token, html } = messages.find(m => m.name === 'registerHtml').body;
    assert.match(html, /<p>Preview<\/p>/);
    assert.equal(frame.getAttribute('sandbox'), 'allow-scripts');
    assert.equal(frame.hasAttribute('src'), false);
    assert.equal(window.AH.mountHtml(token), 1);
    assert.equal(frame.src, sandbox + token);
    assert.equal(window.AH.mountHtml(token), 0);
    window.AH.setNotes([{ id: 1, quote: 'Hello', start: 0, end: 5 }]);
    assert.equal(messages.find(m => m.name === 'notes').body[0].located, true);
    window.AHFind.start('', false, 12);
    assert.equal(messages.find(m => m.name === 'find').body.seq, 12);
  });

  test(platform + ' consumes native diagram and thumbnail replies', async t => {
    const { window, root, messages } = page(t, android);
    window.AH.render('```mermaid\nflowchart LR\nA-->B\n```\n\n![plot](plot.png)', {
      lease: 4, rev: 8, attachmentLinks: true, projectFileLinks: true,
    });
    root.querySelector('.md-document-image').getBoundingClientRect = () => ({ top: 10, bottom: 40, height: 30 });
    window.AH.imageViewport(0, 100);
    await new Promise(setImmediate);
    const requests = messages.filter(m => m.request);
    assert.equal(requests.find(m => m.name === 'documentThumbnail').body.href, 'plot.png');
    assert.match(requests.find(m => m.name === 'drawDiagram').body.source, /A-->B/);
    assert.ok(requests.every(m => m.body.lease === 4 && m.body.rev === 8));
    assert.ok(root.querySelector('.mermaid-rendered'));
    assert.match(root.querySelector('img.md-inline-img').src, /^data:image\/.*AA==$/);
  });

  test(platform + ' supports find in standalone attachments', t => {
    const { window, messages } = page(t, android, true);
    window.AHFind.start('', false, 3);
    assert.equal(messages.find(m => m.name === 'find').body.seq, 3);
  });
}

test('the offline policy allows only the designated inline and frame sources', () => {
  const csp = read('index.html').match(/http-equiv="Content-Security-Policy" content="([^"]+)"/)[1].split('; ');
  assert.ok(csp.includes("default-src 'none'"));
  assert.ok(csp.includes('img-src data: ah-inline: https://inline.askhuman.invalid'));
  assert.ok(csp.includes('frame-src ah-html: https://sandbox.askhuman.invalid blob: data:'));
});

test('annotation badges use touch sizing on mobile and keep the desktop size', async t => {
  for (const [config, points, size] of [[{ isIos: true }, 0, 24], [{}, 5, 24], [{}, 0, 20]]) {
    const dom = new JSDOM('<p>Annotate</p>', { runScripts: 'outside-only', pretendToBeVisual: true });
    t.after(() => dom.window.close());
    const { window } = dom;
    Object.defineProperty(window.navigator, 'maxTouchPoints', { value: points });
    await new Promise(resolve => window.addEventListener('DOMContentLoaded', resolve, { once: true }));
    let overlay;
    const attach = window.Element.prototype.attachShadow;
    window.Element.prototype.attachShadow = function (options) {
      overlay = attach.call(this, options);
      return overlay;
    };
    window.eval(read('../HtmlAnnotator/annotator.js'));
    window.initAskHumanHtmlAnnotator({ ...config, nonce: 'test', post() {} });
    assert.ok(overlay.querySelector('style').textContent.includes(`min-width:${size}px;height:${size}px`));
  }
});
