// Expressions run in the fixture page. Each wait checks that the action reached its intended state.
const click = selector => ({ click: selector });
const hover = selector => ({ hover: selector });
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

function annotate(selector, scope = selector => selector) {
  return [
    selectText(selector),
    wait(visible(scope(".an-fab"))),
    click(scope(".an-fab")),
    wait(focused(scope(".an-textarea"))),
    type(note),
    wait(valueIs(scope(".an-textarea"), note)),
  ];
}

function replyTo(id, open = false, text = reply) {
  const pane = groupReply(id);
  return [
    click(`${pane} ${open ? "textarea" : ".ng-ghost"}`),
    wait(focused(`${pane} textarea`)),
    type(text),
    wait(valueIs(`${pane} textarea`, text)),
  ];
}

const mixedRows = `document.querySelectorAll(".inbox-row").length === 3 && ${visible('[data-note-group="2"]')}`;
const activePane = '.inbox-request:not([inert])';
const inVisit = selector => `${activePane} ${selector}`;
const groupReply = id => inVisit(`[data-note-reply="${id}"]`);
const groupMessage = id => inVisit(`[data-find-seg="${id}:message"]`);
const groupFile = inVisit('.attachment[data-attachment-index="0"]:has([data-find-seg="n2:att-0"])');
const groupPreview = [
  click(groupFile),
  wait(`${visible(inVisit(".attachment-preview-divider"))} && ${visible(inVisit(".attachment-preview-markdown"))}`),
];
const firstGhost = `${groupReply("n1")} .ng-ghost`;
const groupCards = count => `document.querySelectorAll(${JSON.stringify(inVisit(".content .ng-head"))}).length === ${count}`;
const edit = [click(composer), type(draft), wait(valueIs(composer, draft))];
const question = (name, steps, options = {}) => ({ name, form: "question", steps, ...options });
const group = (name, steps, options = {}) => ({ name, form: "group", host: "inbox", dark: true, widths: [600, 900], steps, ...options });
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
    ...annotate(`${groupMessage("n1")}[data-annotation-root] > p:first-of-type`, inVisit),
    click(inVisit(".an-editor .btn-primary")),
    ...replyTo("n2"),
    wait(`${visible(`${groupMessage("n1")} .an-mark`)} && ${visible(`${groupReply("n2")} .ng-finish kbd`)} && ${visible(`${groupReply("n3")}[data-reply-state="quiet"]`)}`),
  ]),
  group("group-preview", groupPreview),
  group("group-find", [
    key("Meta+f"),
    wait(focused(inVisit(".popup-find-input"))),
    type("Note"),
    wait(`${visible(`${groupMessage("n1")} .popup-find-hit`)} && ${visible(`${groupMessage("n2")} .popup-find-hit`)}`),
  ]),
  group("group-footer-wake", [
    ...replyTo("n2", true),
    key("Meta+Enter"),
    click(`${activePane} .note-footer .note-send`),
    wait(visible(inVisit(".note-wake-confirm"))),
  ]),
  group("group-footer-typed", [
    ...replyTo("n2", true),
    key("Meta+Enter"),
    wait(`${visible(`${groupReply("n2")}[data-reply-state="waiting"]`)} && ${exists(inVisit(".note-footer .note-send kbd"))}`),
  ]),
  group("group-waiting-image", [
    ...replyTo("n2", true),
    evaluate(`(() => {
      const clipboardData = new DataTransfer();
      const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="80" height="48"><rect width="80" height="48" fill="teal"/></svg>';
      clipboardData.items.add(new File([svg], "rollback.svg", { type: "image/svg+xml" }));
      document.activeElement.dispatchEvent(new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true }));
    })()`),
    wait(`${query(`${groupReply("n2")} .thumbs img`)}?.naturalWidth > 0`),
    key("Meta+Enter"),
    wait(visible(`${groupReply("n2")}[data-reply-state="waiting"] .thumbs img`)),
  ]),
  group("group-submit-error", [
    click(`${activePane} .note-footer .note-send`),
    wait(visible(`${groupReply("n1")} p.ng-error`)),
  ]),
  group("group-reply-off", [
    wait(`${visible(`${groupReply("n1")} .ng-ghost:disabled`)} && ${visible(`${groupReply("n2")} textarea:disabled`)}`),
  ]),
  group("group-edge-file-only", [
    wait(`${visible(groupFile)} && !${exists(groupMessage("n2"))} && ${visible(`${groupReply("n2")} textarea`)}`),
  ]),
  group("group-edge-quiet-no-tools", [
    wait(`${visible(firstGhost)} && !${exists(groupMessage("n1"))} && document.querySelectorAll(${JSON.stringify(inVisit(".msg-tools"))}).length === 1`),
  ]),
  group("group-edge-waiting-error", [
    ...replyTo("n1", false, "我会重新检查回滚脚本。"),
    key("Meta+Enter"),
    click(`${activePane} .note-footer .note-send`),
    wait(`(() => {
      const error = ${query(`${groupReply("n1")}[data-reply-state="waiting"] .ng-error`)};
      if (!error) return false;
      const text = document.createRange();
      text.selectNodeContents(error);
      return new Set([...text.getClientRects()].map(rect => rect.top)).size >= 2;
    })()`),
  ]),
  group("group-edge-sent", [
    click(`${activePane} .note-footer .note-send`),
    wait(`${visible(inVisit("[data-sent]"))} && window.__ng.calls.some(call => call.command === "submit_popup")`),
  ]),
  group("group-edge-narrow-preview", [
    ...groupPreview,
    wait(`${query(groupMessage("n1"))}.getBoundingClientRect().width === 210`),
  ]),
  group("group-edge-hover-focus", [
    evaluate(`${query(inVisit(".msg-tools > button:last-child"))}.focus()`),
    key("Tab"),
    wait(focused(firstGhost)),
    hover(firstGhost),
    wait(exists(`${firstGhost}:hover:focus-visible`)),
  ], { preserveHover: true }),
  list("list-mixed", [wait(mixedRows)]),
  list("list-hidden-prepared", [
    click(".footer > .btn-primary"),
    wait(`${visible(activePane)} && ${query('[data-inbox-request="n90"][inert] .popup-shell')}?.getClientRects().length === 0`),
  ]),
  list("list-collapsed", [
    wait(mixedRows),
    click(`${activePane} .btn-later`),
    wait(visible(groupReply("n1"))),
    click(`${activePane} .btn-later`),
    wait(visible('[data-inbox-request="n90"]:not([inert]) .note-footer')),
    click(`${activePane} .btn-later`),
    wait(visible('.inbox-root[data-view="collapsed"][data-settled="yes"] .mini-expand')),
  ]),
];
