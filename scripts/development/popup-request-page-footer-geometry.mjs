import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";

const widths = [420, 480, 600, 655];
const mixedPane = '.inbox-request:not([inert])';
const controls = ".footer button";
const query = selector => `document.querySelector(${JSON.stringify(selector)})`;
const terminalCalls = '__ng.calls.filter(({ command }) => command === "submit_popup" || command === "cancel_popup")';

function inspect(regionSelector, controlsSelector) {
  const region = document.querySelector(regionSelector);
  const bounds = region.getBoundingClientRect();
  const css = getComputedStyle(region);
  const left = bounds.left + parseFloat(css.paddingLeft) + parseFloat(css.borderLeftWidth);
  const right = bounds.right - parseFloat(css.paddingRight) - parseFloat(css.borderRightWidth);
  const top = bounds.top + parseFloat(css.paddingTop) + parseFloat(css.borderTopWidth);
  const bottom = bounds.bottom - parseFloat(css.paddingBottom) - parseFloat(css.borderBottomWidth);
  const items = [...region.children].filter(item => item.getClientRects().length).map(item => {
    const { left, right, top, bottom } = item.getBoundingClientRect();
    return { left, right, top, bottom, label: item.className };
  });
  const controls = [...region.querySelectorAll(controlsSelector)].flatMap(control => {
    const { left, right, top, bottom, width, height } = control.getBoundingClientRect();
    if (!width || !height) return [];
    const hit = document.elementFromPoint((left + right) / 2, (top + bottom) / 2);
    return [{ label: control.getAttribute("aria-label") ?? control.textContent.trim(),
      left, right, top, bottom, disabled: control.disabled, hit: control.contains(hit),
      hitTarget: hit?.className ?? null, hitOtherControl: !!hit?.closest("button,input,select") && !control.contains(hit),
      pointerEvents: getComputedStyle(control).pointerEvents }];
  });
  return { left, right, top, bottom, height: bounds.height, controls, items, columnGap: parseFloat(css.columnGap),
    viewport: innerWidth, windowScroll: document.documentElement.scrollWidth,
    clientWidth: region.clientWidth, scrollWidth: region.scrollWidth };
}

export async function verifyFooterGeometry({ client, base, wait, paint, click, run, filter }) {
  const { send, evaluate, navigate } = client;
  const out = process.env.POPUP_FOOTER_SHOTS;
  if (out) await mkdir(out, { recursive: true });

  const metrics = width => send("Emulation.setDeviceMetricsOverride", { width, height: 720, deviceScaleFactor: 1, mobile: false });
  const within = (a, b) => Math.abs(a - b) <= 0.5;
  const measure = (region, items) => evaluate(`(${inspect})(${JSON.stringify(region)}, ${JSON.stringify(items)})`);
  const key = chord => run([{ key: chord }]);
  const requireHit = (result, label) => {
    assert.ok(result.controls.length, label);
    for (const control of result.controls) {
      if (control.disabled && control.pointerEvents === "none") {
        assert.equal(control.hitOtherControl, false, `${label}: overlaps a disabled control ${JSON.stringify(control)}`);
      } else {
        assert.ok(control.hit, `${label}: obscured ${JSON.stringify(control)}`);
      }
    }
  };
  function requirePackedLastRow({ items, right, columnGap }, label) {
    const last = items.at(-1);
    // Flex centers items of different heights on the line. Use their vertical overlap with the last
    // control and measure the actual flex neighbors, including the spacer and trigger wrappers.
    const row = items.filter(item => item.top < last.bottom && item.bottom > last.top);
    if (row.length === items.length) return;
    assert.ok(within(last.right, right), `${label}: last line ends at the right inset: ${last.right} vs ${right}`);
    for (let i = 1; i < row.length; i++) {
      const previous = row[i - 1], current = row[i];
      const gap = current.left - previous.right;
      assert.ok(within(gap, columnGap),
        `${label}: last line gap between ${previous.label} and ${current.label}: ${gap} vs ${columnGap}`);
    }
  }

  function requireFit(result, label) {
    assert.ok(result.controls.length, label);
    for (const control of result.controls) {
      assert.ok(control.left >= result.left - 0.5 && control.right <= result.right + 0.5
        && control.top >= result.top - 0.5 && control.bottom <= result.bottom + 0.5
        && control.left >= -0.5 && control.right <= result.viewport + 0.5,
      `${label}: ${control.label} exceeds content (${result.left}–${result.right}): ${JSON.stringify(control)}`);
    }
    assert.ok(result.scrollWidth <= result.clientWidth, `${label}: overflowing footer`);
    assert.ok(result.windowScroll <= result.viewport, `${label}: overflowing window`);
    requireHit(result, label);
    requirePackedLastRow(result, label);
  }

  async function start({ host, hasSidebar, width, lang, flow, strict, viewport = width + (hasSidebar ? 186 : 0) }) {
    const mixed = host === "mixed";
    const scope = host === "standalone" ? ".popup-main" : `${mixedPane} .popup-main`;
    const form = mixed ? "mixed" : flow === "single" ? "question" : flow;
    const url = new URL("prototype/popup-baseline.html", base);
    url.search = new URLSearchParams({ host: host === "standalone" ? host : "inbox", form,
      theme: lang === "zh" ? "dark" : "light", lang, footerGeometry: "",
      ...(mixed && flow !== "single" ? { scenario: `multi-${flow}-last` } : {}),
      ...(host === "inbox" && hasSidebar ? { sidebar: "" } : {}),
      ...(strict ? { strictChoice: "" } : {}),
    }).toString();
    await metrics(viewport);
    await navigate(url.href);
    await wait(`${query(`${scope} .footer button`)}?.getClientRects().length`);
    await paint();
    assert.equal(await evaluate(`${query(scope)}.getBoundingClientRect().width`), width, `${host} main width`);
    return scope;
  }

  async function enterAnswer(scope, card, strict, answer) {
    if (strict) {
      await click(`${card} .option:first-child`);
    } else {
      const field = `${card} textarea`;
      await click(field);
      await wait(`document.activeElement === ${query(field)}`);
      await run([{ type: answer }]);
    }
  }

  function card(scope, flow, index) {
    return flow === "vertical"
      ? `${scope} .q-card[data-q-index="${index}"]`
      : `${scope} .question-pane:not([data-note-reply])`;
  }

  async function lastQuestion(scope, { flow, strict }) {
    await enterAnswer(scope, card(scope, flow, 0), strict, "First answer.");
    if (flow === "single") return;
    await key("Meta+]");
    const last = card(scope, flow, 1);
    await wait(`${query(`${last} [data-find-seg$="q-1-msg"]`)} && ${query(`${scope} .footer > button:nth-of-type(${scope.startsWith(".inbox") ? 4 : 3})`)}?.disabled`);
    await paint();
    await enterAnswer(scope, last, strict, "Second answer.");
    await wait(`${query(`${scope} .footer > button:last-child`)}?.disabled === false`);
    await paint();
  }

  async function tabOrder(scope, label) {
    const sel = `${scope} ${controls}:enabled`;
    const buttons = `[...document.querySelectorAll(${JSON.stringify(sel)})].filter(button => button.getClientRects().length)`;
    const count = await evaluate(`(${buttons}).length`);
    assert.ok(count > 1, label);
    await evaluate(`(${buttons})[0].focus({preventScroll:true})`);
    const index = () => evaluate(`(${buttons}).indexOf(document.activeElement)`);
    for (let i = 1; i < count; i++) {
      await key("Tab");
      assert.equal(await index(), i, `${label}: Tab`);
    }
    for (let i = count - 2; i >= 0; i--) {
      await key("Shift+Tab");
      assert.equal(await index(), i, `${label}: Shift+Tab`);
    }
  }

  async function annotate(scope) {
    const passage = `${scope} .content [data-annotation-root] p`;
    await evaluate(`(() => {
      const text = ${query(passage)}.firstChild, range = document.createRange(), selection = getSelection();
      text.parentElement.scrollIntoView({block:"center"});
      range.setStart(text, 0);
      range.setEnd(text, 4);
      selection.removeAllRanges();
      selection.addRange(range);
    })()`);
    await wait(`${query(".an-fab")}`);
    await click(".an-fab");
    await wait(`${query(".an-editor textarea")}`);
    await run([{ type: "Keep the proof." }]);
    await click(".an-editor .btn-primary");
    await wait(`${query(`${scope} .footer .an-chip`)}`);
  }

  async function takeLadder(variant) {
    if (!out) return;
    await evaluate("document.activeElement.blur()");
    await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: -1, y: -1 });
    await paint();
    const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
    await writeFile(join(out, `ladder-${variant.width}-${variant.lang}-${variant.flow}.png`), Buffer.from(data, "base64"));
  }

  async function noteFooterScope() {
    const url = new URL("prototype/popup-baseline.html?host=inbox&form=group&theme=light&lang=en", base);
    const footer = `${mixedPane} .note-footer`;
    await metrics(900);
    await navigate(url.href);
    await wait(`${query(footer)}?.getClientRects().length`);
    await paint();
    const layout = await evaluate(`(() => {
      const footer = ${query(footer)};
      const { flexWrap, justifyContent } = getComputedStyle(footer);
      return { flexWrap, justifyContent, main: footer.closest(".popup-main").getBoundingClientRect().width };
    })()`);
    assert.ok(layout.main > 400, "note footer is outside the compact layout");
    assert.deepEqual([layout.flexWrap, layout.justifyContent], ["nowrap", "normal"],
      "pure-note footer retains its own unwrapped layout");
    console.log(JSON.stringify({ scenario: "pure-note footer retains its layout", ...layout }));
  }

  if (filter === "geometry-note") {
    await noteFooterScope();
    return;
  }

  async function resize() {
    const variant = { host: "mixed", hasSidebar: true, width: 714, viewport: 900, lang: "zh", flow: "vertical", strict: false };
    const scope = await start(variant);
    await lastQuestion(scope, variant);
    const sample = () => evaluate(`(() => {
      const footer = ${query(`${scope} .footer`)}, main = ${query(scope)}, scroller = main.querySelector(".content");
      const anchor = scroller.querySelector('.q-card[data-q-index="0"] .q-header');
      const title = main.querySelector(".session-strip-title");
      const submit = footer.lastElementChild;
      const kept = window.__footerResize ??= { anchor, title };
      return { main: main.clientWidth,
        footer: footer.getBoundingClientRect().height, scroller: scroller.clientHeight,
        anchorTop: anchor.getBoundingClientRect().top, anchorSame: anchor === kept.anchor,
        title: title.textContent, titleTop: title.getBoundingClientRect().top, titleHeight: title.getBoundingClientRect().height,
        titleSame: title === kept.title, submit: submit.firstChild.textContent.trim(),
        submitEnabled: submit.matches("button:enabled"), submitKeycap: !!submit.querySelector(".sc") };
    })()`);
    await evaluate(`${query(`${scope} .q-card[data-q-index="0"]`)}.scrollIntoView({block:"start"})`);
    await paint();
    const wide = await sample();
    await metrics(606);
    await wait(`${query(scope)}.getBoundingClientRect().width === 420`);
    await paint();
    const narrow = await sample();
    await metrics(900);
    await wait(`${query(scope)}.getBoundingClientRect().width === 714`);
    await paint();
    const grown = await sample();
    for (const sample of [wide, narrow, grown]) {
      assert.deepEqual([sample.submit, sample.submitEnabled, sample.submitKeycap], ["提交", true, true],
        `enabled Submit retains its keycap at main width ${sample.main}`);
    }
    assert.ok(narrow.footer > wide.footer, "narrow footer gains a row");
    assert.ok(within(wide.scroller - narrow.scroller, narrow.footer - wide.footer), "scroller absorbs only the extra footer height");
    for (const { main, footer, scroller, anchorTop, ...state } of [wide, narrow, grown]) {
      assert.deepEqual(state, { anchorSame: true, title: wide.title, titleTop: wide.titleTop,
        titleHeight: wide.titleHeight, titleSame: true, submit: wide.submit, submitEnabled: true, submitKeycap: true });
      assert.ok(within(anchorTop, wide.anchorTop), `resize keeps visible card at ${wide.anchorTop}, got ${anchorTop}`);
    }
    assert.deepEqual(grown, wide, "growing restores the original scroller and footer sizes");
    console.log(JSON.stringify({ scenario: "resize preserves question state, anchor and title", wide, narrow, grown }));
  }

  if (filter === "geometry-resize") {
    await resize();
    return;
  }

  const smoke = filter === "geometry-overflow" || filter === "geometry-alignment";
  // The directed subset exercises both a multi-control last row and a lone Send on a wrapped row.
  const variants = smoke ? [
    { host: "mixed", hasSidebar: true, width: 420, lang: "en", flow: "sequential", strict: false },
    { host: "standalone", hasSidebar: false, width: 420, lang: "en", flow: "single", strict: false },
    { host: "inbox", hasSidebar: false, width: 420, lang: "en", flow: "single", strict: false },
    { host: "mixed", hasSidebar: true, width: 420, lang: "zh", flow: "sequential", strict: false },
  ]
    : widths.flatMap(width => ["en", "zh"].flatMap(lang => ["single", "sequential", "vertical"].flatMap(flow =>
      [false, true].flatMap(strict => [["standalone", false], ["inbox", false], ["inbox", true], ["mixed", true]].map(
        ([host, hasSidebar]) => ({ host, hasSidebar, width, lang, flow, strict }))))));
  let states = 0;
  let submits = 0;
  for (const variant of variants) {
    const { host, width, lang, flow, strict } = variant;
    const label = JSON.stringify(variant);
    const scope = await start(variant);
    const footer = `${scope} .footer`;
    const trigger = `${footer} .qr-trigger:not(.an-chip)`;
    const menu = `${footer} .qr-anchor:not(.an-anchor) .qr-menu`;
    if (!smoke) requireFit(await measure(footer, "button"), `${label}: initial controls`);
    await lastQuestion(scope, variant);
    const result = await measure(footer, "button");
    requireFit(result, label);
    if (host === "mixed" && !strict && flow !== "single") {
      if (width === 420 && lang === "en") {
        assert.ok(result.controls.at(-1).bottom > result.controls[0].bottom, "420 px English multi footer wraps");
      }
      await takeLadder(variant);
    }
    if (smoke) continue;
    const canAnnotate = !strict || host === "mixed";
    for (const annotated of canAnnotate ? [false, true] : [false]) {
      if (annotated) {
        await annotate(scope);
        const chip = `${footer} .an-chip`;
        await click(chip);
        await wait(`${query(`${footer} .an-list`)}`);
        assert.match(await evaluate(`${query(`${footer} .an-list`)}.textContent`), /Keep the proof/);
        await key("Escape");
        await wait(`!${query(`${footer} .an-list`)}`);
      }
      requireFit(await measure(footer, "button"), `${label}, annotated=${annotated}`);
      states++;
      await tabOrder(scope, `${label}, annotated=${annotated}`);
      await click(trigger);
      await wait(`${query(menu)}`);
      await paint();
      requireHit(await measure(menu, '[role="menuitem"]'), `${label}: quick reply menu`);
      await click(`${menu} [data-item="away"]`);
      const bar = `${scope} .qr-bar`;
      await wait(`${query(bar)}`);
      await paint();
      requireFit(await measure(footer, "button"), `${label}, annotated=${annotated}, armed`);
      requireHit(await measure(bar, "button,input,select"), `${label}: Away controls`);
      await tabOrder(scope, `${label}, annotated=${annotated}, armed`);
      states++;
      await click(`${bar} .qr-bar-close`);
      await wait(`!${query(bar)}`);
    }
    if (host === "inbox" && !variant.hasSidebar && width === 420 && lang === "en" && flow === "sequential" && !strict) {
      const submit = `${footer} > button:last-child`;
      await click(submit);
      await wait(`${terminalCalls}.length === 1`);
      // Serialize in the page as IPC does, so CDP does not flatten reactive arrays.
      const [{ command, args }] = JSON.parse(await evaluate(`JSON.stringify(${terminalCalls})`));
      assert.equal(command, "submit_popup");
      assert.equal(args.requestId, "baseline-sequential");
      assert.deepEqual(args.submission.answers, ["First answer.", "Second answer."].map(userInput => ({
        userInput, selectedOptions: [], images: [], files: [],
      })));
      assert.equal(args.submission.directive, undefined);
      assert.equal(args.submission.annotations.length, 1);
      assert.equal(args.submission.annotations[0].note, "Keep the proof.");
      console.log(JSON.stringify({ scenario: "trusted submit", command, args }));
      submits++;
    }
  }
  if (!smoke) {
    assert.equal(submits, 1);
    await resize();
    await noteFooterScope();
  }
  console.log(JSON.stringify({ scenario: "footer geometry and trusted hits", variants: variants.length, states, submits }));
}
