// Expressions run in the fixture page. Each wait checks that the action reached its intended state.
const click = selector => ({ click: selector });
const key = chord => ({ key: chord });
const type = text => ({ type: text });
const scroll = (selector, deltaY) => ({ scroll: selector, deltaY });
const evaluate = expression => ({ evaluate: expression });
const wait = condition => ({ wait: condition });
const query = selector => `document.querySelector(${JSON.stringify(selector)})`;
const exists = selector => `!!${query(selector)}`;
export const visible = selector => `!!${query(selector)}?.getClientRects().length`;
const focused = selector => `document.activeElement === ${query(selector)}`;
const valueIs = (selector, text) => `${query(selector)}?.value === ${JSON.stringify(text)}`;

const composer = ".answer-composer textarea";
const content = ".popup-main .content";
const draft = "先向测试组发布，再核对会话数量。";
const reply = "收到，我会检查回滚脚本。";
const note = "保留这条记录，方便核对迁移结果。";
const next = [
  click(".footer > .btn-primary"),
  wait(visible('[data-find-seg="q-1-msg"]')),
];
const find = [
  key("Meta+f"),
  wait(focused(".popup-find-input")),
  type("发布"),
  wait(`${visible('[data-find-seg="message"] .popup-find-hit-current')} && ${visible(".options .popup-find-hit")}`),
];

function selectText(selector) {
  return evaluate(`(() => {
    const text = ${query(selector)}.firstChild;
    const range = document.createRange();
    range.setStart(text, 0);
    range.setEnd(text, 8);
    const selection = getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
  })()`);
}

function annotate(selector) {
  return [
    selectText(selector),
    wait(visible(".an-fab")),
    click(".an-fab"),
    wait(focused(".an-textarea")),
    type(note),
    wait(valueIs(".an-textarea", note)),
  ];
}

function replyTo(id, open = false) {
  const card = `[data-note-card="${id}"]`;
  return [
    click(`${card} ${open ? "textarea" : ".ng-ghost"}`),
    wait(focused(`${card} textarea`)),
    type(reply),
    wait(valueIs(`${card} textarea`, reply)),
  ];
}

const groupCards = count => `document.querySelectorAll(".note-group-card").length === ${count}`;
const mixedRows = `document.querySelectorAll(".inbox-row").length === 3 && ${visible('[data-note-group="2"]')}`;
const activePane = '.inbox-request:not([inert])';
const edit = [click(composer), type(draft), wait(valueIs(composer, draft))];
const question = (name, steps, options = {}) => ({ name, form: "question", steps, ...options });
const group = (name, steps, options = {}) => ({ name, form: "group", host: "inbox", widths: [600, 900], steps, ...options });
const list = (name, steps) => ({ name, form: "list", host: "inbox", widths: [600, 900], steps });

export const scenarios = [
  question("find", find, { dark: true }),
  question("find", [...next, ...find], { form: "sequential", dark: true }),
  question("docked", [
    ...edit,
    scroll(content, -2000),
    wait(`${focused(".composer-dock textarea")} && ${valueIs(".composer-dock textarea", draft)}`),
  ], { dark: true }),
  question("armed", [
    click(".qr-trigger"),
    click(".qr-item.qr-directive"),
    wait(visible(".qr-bar .qr-scope")),
  ]),
  question("annotate", annotate('[data-annotation-root] > p')),
  question("annotated", [
    ...annotate('[data-annotation-root] > p'),
    click(".an-editor .btn-primary"),
    click(".an-chip"),
    wait(`${visible(".an-mark")} && ${visible(".an-list .an-row")}`),
  ]),
  question("reply-typed", [
    ...edit,
    wait(exists(".note-footer .note-send.btn-primary kbd")),
  ], { form: "note" }),
  question("choice-picked", [
    click(".options .option"),
    ...edit,
    wait(visible(".options .option.selected")),
  ]),
  question("sequential-q2", next, { form: "sequential" }),
  question("cancel-confirm", [
    ...edit,
    click(".footer > button:first-child"),
    wait(visible(".confirm-overlay .confirm-box")),
  ]),
  question("preview", [
    click('.attachment[data-attachment-index="0"]'),
    wait(`${visible(".attachment-preview-divider")} && ${query(".attachment-image-preview img")}?.naturalWidth > 0`),
  ], { dark: true }),
  question("load", [], { host: "standalone", status: ".status-loading" }),
  question("error", [], { host: "standalone", status: ".status-error" }),
  question("submit-error", [
    ...edit,
    click(".footer > .btn-primary"),
    wait(visible(".popup-submission-error")),
  ], { host: "inbox" }),
  question("connection", [
    evaluate('baselineEmit("popup-connection", true)'),
    wait(visible(".popup-connection-notice")),
  ], { host: "standalone" }),
  group("group-2", [wait(groupCards(2))]),
  group("group-3-filled", [
    wait(groupCards(3)),
    ...annotate('[data-note-card="n1"] [data-annotation-root] > p'),
    click(".an-editor .btn-primary"),
    ...replyTo("n2"),
    wait(`${visible('[data-note-card="n1"] .an-mark')} && ${visible('[data-note-reply="n2"] .ng-finish kbd')} && ${visible('[data-note-reply="n3"][data-reply-state="quiet"]')}`),
  ], { dark: true }),
  group("group-preview", [
    click('[data-note-card="n2"] .attachment[data-attachment-index="0"]'),
    wait(`${visible(".attachment-preview-divider")} && ${visible(".attachment-preview-markdown")}`),
  ]),
  group("group-find", [
    key("Meta+f"),
    wait(focused(".popup-find-input")),
    type("Note"),
    wait(`${visible('[data-note-card="n1"] .popup-find-hit')} && ${visible('[data-note-card="n2"] .popup-find-hit')}`),
  ]),
  group("group-footer-wake", [
    ...replyTo("n2", true),
    key("Meta+Enter"),
    click(`${activePane} .note-footer .note-send`),
    wait(visible(".note-wake-confirm")),
  ]),
  group("group-footer-typed", [
    ...replyTo("n2", true),
    key("Meta+Enter"),
    wait(`${visible('[data-note-reply="n2"][data-reply-state="waiting"]')} && ${exists(`${activePane} .note-footer .note-send kbd`)}`),
  ]),
  group("group-waiting-image", [
    ...replyTo("n2", true),
    evaluate(`(() => {
      const clipboardData = new DataTransfer();
      const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="80" height="48"><rect width="80" height="48" fill="teal"/></svg>';
      clipboardData.items.add(new File([svg], "rollback.svg", { type: "image/svg+xml" }));
      document.activeElement.dispatchEvent(new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true }));
    })()`),
    wait(`${query('[data-note-reply="n2"] .thumbs img')}?.naturalWidth > 0`),
    key("Meta+Enter"),
    wait(visible('[data-note-reply="n2"][data-reply-state="waiting"] .thumbs img')),
  ]),
  group("group-submit-error", [
    click(`${activePane} .note-footer .note-send`),
    wait(visible('[data-note-reply="n1"] p.ng-error')),
  ]),
  group("group-reply-off", [
    wait(`${visible('[data-note-reply="n1"] .ng-ghost:disabled')} && ${visible('[data-note-reply="n2"] textarea:disabled')}`),
  ]),
  list("list-mixed", [wait(mixedRows)]),
  list("list-hidden-prepared", [
    click(".footer > .btn-primary"),
    wait(`${visible(activePane)} && ${query('[data-inbox-request="n90"][inert] .popup-shell')}?.getClientRects().length === 0`),
  ]),
  list("list-collapsed", [
    wait(mixedRows),
    click(`${activePane} .btn-later`),
    wait(visible(`${activePane} [data-note-card="n1"]`)),
    click(`${activePane} .btn-later`),
    wait(visible('[data-inbox-request="n90"]:not([inert]) .note-footer')),
    click(`${activePane} .btn-later`),
    wait(visible('.inbox-root[data-view="collapsed"][data-settled="yes"] .mini-expand')),
  ]),
];
