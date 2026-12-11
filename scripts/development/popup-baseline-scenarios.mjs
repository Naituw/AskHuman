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

const questionId = "baseline-question";
const mixedPane = `[data-inbox-request="${questionId}"]:not([inert])`;
const mixedSend = `${mixedPane} .footer > .btn-primary:last-child`;

export function mixedReady(mainWidth, { error = false, bystander = false, noteCount = 2 } = {}) {
  const sidebarWidth = bystander ? 240 : 180;
  const members = Array.from({ length: noteCount }, (_, i) => `n${i + 1}`);
  if (!error) members.push(questionId);
  const rows = bystander ? [questionId, "b"] : [questionId];
  const ids = (selector, attribute) => `Array.from(document.querySelectorAll(${JSON.stringify(selector)}), el => el.getAttribute("${attribute}"))`;
  return [
    `JSON.stringify(${ids(`${mixedPane} .ng-head`, "data-note-member")}) === ${JSON.stringify(JSON.stringify(members))}`,
    `JSON.stringify(${ids(".inbox-row", "data-inbox-row")}) === ${JSON.stringify(JSON.stringify(rows))}`,
    `${query(".inbox-sidebar")}.getBoundingClientRect().width === ${sidebarWidth}`,
    `${query(`${mixedPane} .popup-main`)}.getBoundingClientRect().width === ${mainWidth}`,
    `${visible(mixedSend)} && ${query(mixedSend)}.disabled`,
  ].join(" && ");
}

export function splitScenarios(lang) {
  const row = id => `[data-inbox-row="${id}"]`;
  const late = `${activePane}[data-inbox-request="n3"]`;
  const count = n => `document.querySelectorAll(".inbox-row").length === ${n}`;
  const cards = (...ids) => ids.map(id => visible(inVisit(`.ng-head[data-note-member="${id}"]`))).join(" && ");
  const tag = (id, text) => `${query(`${row(id)} .inbox-kind`)}?.textContent.trim() === ${JSON.stringify(text)}`;
  // What came with a question is a count on its second line, and no tag leads its title.
  const notesWith = (id, count, hover) => `!${query(`${row(id)} .inbox-kind`)}
    && ${query(`${row(id)} .inbox-row-count[data-kind="note"]`)}?.textContent.trim() === ${JSON.stringify(String(count))}
    && ${query(`${row(id)} .inbox-row-count[data-kind="note"]`)}?.title === ${JSON.stringify(hover)}`;
  const zh = lang === "zh";
  const question = `${visible(mixedPane)} && ${cards("n1", "n2", questionId)}
    && ${query(`${mixedPane} .popup-main`)}.getBoundingClientRect().width === 420
    && ${notesWith(questionId, 2, zh ? "+2 留言" : "+2 notes")}`;
  const twoRows = `${count(2)} && ${visible(row(questionId))} && ${visible(row("n3"))}`;
  const groupTag = tag("n3", zh ? "留言 ×2" : "Notes ×2");
  const notesPageVisible = `${visible(late)} && ${cards("n3", "n4")}`;
  return [
    { name: "question-selected", ready: `${question} && ${twoRows} && ${groupTag}`, steps: [] },
    { name: "late-single", ready: `${question} && ${twoRows}`,
      steps: [click(row("n3")), wait(`${visible(late)} && ${tag("n3", zh ? "留言" : "Note")}`)] },
    { name: "late-group", ready: `${question} && ${twoRows} && ${groupTag}`,
      steps: [click(row("n3")), wait(notesPageVisible)] },
    { name: "mini-list", ready: `${question} && ${twoRows} && ${groupTag}`, cropTo: ".mini-ring",
      steps: [click(`${mixedPane} .btn-later`), wait(`${notesPageVisible} && ${visible(`${late} .btn-later`)}`),
        click(`${late} .btn-later`), wait(`${twoRows} && ${visible('.inbox-root[data-view="collapsed"][data-settled="yes"] .mini-expand')}`)] },
    { name: "newer-arrives", ready: `${question} && ${count(1)}`,
      steps: [evaluate("baselineArrive()"), wait(`${question} && ${twoRows}`)] },
    { name: "q2-before", ready: `${notesPageVisible} && ${count(1)}`, steps: [] },
    { name: "q2-after", ready: `${notesPageVisible} && ${count(1)}`,
      steps: [evaluate("baselineArrive()"), wait(`${count(1)} && ${visible(row("q2"))} && ${cards("n3", "n4", "q2")}`)] },
  ];
}

export function mixedMiniScenario(lang, noteCount) {
  const bystander = '[data-inbox-request="b"]:not([inert])';
  const entry = `.inbox-entry[data-note-group="${noteCount + 1}"]`;
  // The tooltip of the question's count of notes. The small window has no second line, so the question stands alone there.
  const badge = lang === "zh" ? `+${noteCount} 留言` : noteCount === 1 ? "+1 note" : "+2 notes";
  return {
    name: "mini",
    form: "mixed",
    cropTo: ".mini-ring",
    steps: [
      click(`${mixedPane} .btn-later`),
      wait(visible(`${bystander} .btn-later`)),
      click(`${bystander} .btn-later`),
      wait(`${visible('.inbox-root[data-view="collapsed"][data-settled="yes"] .mini-expand')}
        && !${query(`${entry} [data-inbox-row="${questionId}"] .inbox-kind`)}
        && ${query(`${entry} [data-inbox-row="${questionId}"] .inbox-row-count[data-kind="note"]`)}?.title === ${JSON.stringify(badge)}
        && ${visible('[data-inbox-row="b"]')}`),
    ],
  };
}

export function mixedMultiLastScenario(lang, flow, width) {
  const bystander = '[data-inbox-request="b"]:not([inert])';
  const first = flow === "vertical" ? `${mixedPane} .q-card[data-q-index="0"] textarea` : `${mixedPane} .question-pane[data-note-member="${questionId}"] textarea`;
  const last = flow === "vertical" ? `${mixedPane} .q-card[data-q-index="1"] textarea` : first;
  const previous = `${mixedPane} .footer > button:nth-of-type(3)`;
  const next = `${mixedPane} .footer > button:nth-of-type(4)`;
  const submit = `${mixedPane} .footer > button:last-child`;
  const answer = lang === "zh" ? "保留尚未同步的草稿。" : "Keep drafts that have not synced.";
  return {
    name: `multi-${flow}-last`,
    form: "mixed",
    ready: `${visible(`${bystander} .btn-later`)} && ${query(`${bystander} .popup-main`)}.getBoundingClientRect().width === ${width - (width === 900 ? 246 : 186)}`,
    steps: [
      click(`${bystander} .btn-later`),
      wait(`${visible(first)} && ${visible(next)} && !${query(next)}.disabled && ${query('[data-inbox-row="b"]')}.classList.contains("secondary")`),
      click(first),
      click(next),
      wait(`${exists(`${mixedPane} [data-find-seg$="q-1-msg"]`)} && ${focused(last)}`),
      type(answer),
      wait(`${valueIs(last, answer)} && !${query(previous)}.disabled && ${query(next)}.disabled
        && ${visible(submit)} && !${query(submit)}.disabled`),
    ],
  };
}

export function mixedScenarios(lang) {
  const zh = lang === "zh";
  const questionField = `${mixedPane} .question-pane[data-note-member="${questionId}"] textarea`;
  const answer = zh ? "先向测试组发布。" : "Release to the test group first.";
  const noteReply = zh ? "我会核对回滚脚本。" : "I will check the rollback script.";
  const replyField = `${groupReply("n2")} textarea`;
  const fillAnswer = [click(questionField), type(answer), wait(valueIs(questionField, answer))];
  const fillReply = replyTo("n2", false, noteReply);
  const terminalCalls = 'window.__ng.calls.filter(call => call.command === "submit_popup" || call.command === "cancel_popup")';
  const ack = ["", [zh ? "已收到" : "Received"], [], []];
  const noteSends = `JSON.stringify(${terminalCalls}.map(({ command, args }) => [
    command, args.requestId, args.submission.answers.map(({ userInput, selectedOptions, images, files }) => [userInput, selectedOptions, images, files]),
    Object.keys(args).sort()
  ])) === ${JSON.stringify(JSON.stringify(["n1", "n2"].map(id => ["submit_popup", id, [ack], ["requestId", "submission"]])))}`;
  const readText = selector => `${query(selector)}?.textContent.trim()`;
  const visibleText = (selector, text) => `${visible(selector)} && ${readText(selector)} === ${JSON.stringify(text)}`;
  const dialog = ".page-cancel-dialog";
  const counts = [zh ? "2 条留言将标为已读" : "2 notes will be marked as read", zh ? "1 个提问将取消" : "1 question will be canceled"];
  const dialogCounts = `JSON.stringify(Array.from(document.querySelectorAll("${dialog} .page-cancel-consequence"), el => el.textContent.trim())) === ${JSON.stringify(JSON.stringify(counts))}`;
  const state = (name, steps) => ({ name, form: "mixed", steps });

  return [
    state("editing", [
      ...fillAnswer, ...fillReply,
      wait(`${focused(replyField)} && ${visible(`${groupReply("n2")} .ng-finish kbd`)} && !${exists(`${mixedSend} kbd`)} && !${query(mixedSend)}.disabled`),
    ]),
    state("sending", [
      ...fillAnswer,
      click(mixedSend),
      wait(noteSends),
      evaluate('window.__ng.end("n1")'),
      wait(`${noteSends} && ${visibleText(mixedSend, zh ? "发送中…" : "Sending…")} && ${query(mixedSend)}.disabled && ${query(`${mixedPane} .btn-later`)}.disabled`),
    ]),
    state("cancel-confirm", [
      ...fillAnswer, ...fillReply,
      click(`${mixedPane} [data-page-cancel-trigger]`),
      wait(`${dialogCounts} && ${visibleText(`${dialog} [data-discard="noteReplies"]`, zh ? "1 条留言回复" : "1 note reply")}
        && ${visibleText(`${dialog} [data-discard="answers"]`, zh ? "1 道题的回答" : "1 question answer")}
        && ${focused(`${dialog} .page-cancel-keep`)} && ${terminalCalls}.length === 0`),
    ]),
    state("question-init-error", [
      wait(`${visibleText(`${mixedPane} .question-status[role="alert"]`, zh
        ? "加载失败：Error: 问题表单不可用" : "Failed to load: Error: Question form unavailable")}
        && ${visibleText(mixedSend, zh ? "发送" : "Send")} && ${query(mixedSend)}.disabled
        && document.querySelectorAll(${JSON.stringify(`${mixedPane} .footer > button`)}).length === 1
        && !${exists(questionField)} && ${terminalCalls}.length === 0`),
    ]),
  ];
}
