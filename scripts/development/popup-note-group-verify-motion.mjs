import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { runVerification } from "./popup-note-group-verify-browser.mjs";
import { VISIBLE } from "./popup-note-group-verify-ime.mjs";
import { disableAnchoring, observeScrollWrites, prepare, runStep } from "./popup-note-group-verify-scroll.mjs";

const { values: { out } } = parseArgs({ options: { out: { type: "string", default: "/tmp/popup-note-group-frames" } } });
const content = `${VISIBLE} .content`;
const fiveRoots = ["header.ng-head", "div.note-message", "div.attachments", "div.msg-tools", "div.question-pane"];

function observeAnimations() {
  const selector = ".content > [data-note-member]";
  const direct = animation => animation.effect.target.matches(selector);
  const entry = animation => ["ng-card-fade", "ng-card-slide"].includes(animation.animationName);
  const seen = new WeakSet();
  const history = [];
  const events = [];
  const roots = id => [...verify.content().querySelectorAll(`:scope > [data-note-member="${id}"]`)];
  const animations = () => document.getAnimations().filter(direct);
  function collect() {
    for (const animation of animations()) {
      if (seen.has(animation)) continue;
      seen.add(animation);
      const target = animation.effect.target;
      const name = animation.animationName ?? animation.transitionProperty;
      history.push({ id: target.dataset.noteMember, tag: target.localName, name });
      if (entry(animation)) {
        animation.pause();
        animation.currentTime = 0;
      }
    }
  }
  new MutationObserver(collect).observe(document, { subtree: true, childList: true, attributes: true });
  for (const type of ["animationstart", "animationend", "animationcancel"]) {
    document.addEventListener(type, event => {
      if (event.target.matches(selector)) events.push({ type, name: event.animationName, id: event.target.dataset.noteMember });
    }, true);
  }
  verify.motion = {
    history, events, animations, roots,
    sample(id, time) {
      for (const animation of animations().filter(entry)) animation.currentTime = time;
      return roots(id).map(root => {
        const style = getComputedStyle(root);
        return {
          opacity: Number(style.opacity), transform: style.transform,
          y: new DOMMatrixReadOnly(style.transform === "none" ? undefined : style.transform).m42,
        };
      });
    },
    describe(id) {
      return roots(id).map(root => ({
        root: root.localName + "." + (root.matches(".note-message") ? "note-message" : root.classList[0]),
        effects: animations().filter(animation => animation.effect.target === root).map(animation => {
          const { duration, fill } = animation.effect.getTiming();
          const frames = animation.effect.getKeyframes().map(({ easing, opacity, transform }) => ({ easing, opacity, transform }));
          return { name: animation.animationName, duration, fill, frames };
        }),
      }));
    },
  };
}

// Find the Bezier parameter at a given time fraction, then evaluate the output fraction.
function bezierHalf(x1, y1, x2, y2) {
  const cubic = (t, a, b) => 3 * (1 - t) ** 2 * t * a + 3 * (1 - t) * t ** 2 * b + t ** 3;
  let lo = 0, hi = 1;
  for (let i = 0; i < 36; i++) {
    const mid = (lo + hi) / 2;
    if (cubic(mid, x1, x2) < 0.5) lo = mid;
    else hi = mid;
  }
  return cubic((lo + hi) / 2, y1, y2);
}

function near(actual, expected, label) {
  // CSSOM serializes Chromium's computed values to six significant digits.
  assert.ok(Math.abs(actual - expected) < 0.00001, `${label}: ${actual} != ${expected}`);
}

await mkdir(out, { recursive: true });
await runVerification(async client => {
  const { evaluate, send, wait, cards, open, drive } = client;
  await send("Page.addScriptToEvaluateOnNewDocument", { source: `(${observeAnimations})(); (${observeScrollWrites})();` });
  const paints = () => evaluate("(async () => { await verify.paint(); await verify.paint(); })()");
  const entries = () => evaluate('verify.motion.history.filter(a => a.name.startsWith("ng-card-"))');
  async function noEntry(label, since = 0) {
    await paints();
    assert.deepEqual((await entries()).slice(since), [], `${label}: unexpected entry effects`);
    console.log(JSON.stringify({ label, entryEffects: 0 }));
  }

  async function verifyNewcomer(id) {
    const roots = await evaluate(`verify.motion.describe("${id}")`);
    assert.deepEqual(roots.map(root => root.root), fiveRoots, `${id}: direct roots`);
    for (const { root, effects } of roots) {
      assert.deepEqual(effects.map(effect => [effect.name, effect.duration, effect.fill]),
        [["ng-card-fade", 240, "none"], ["ng-card-slide", 240, "none"]], `${id} ${root}: effects and timing`);
      assert.deepEqual(effects[0].frames.map(frame => [frame.opacity, frame.transform]), [["0", undefined], ["1", undefined]],
        `${root}: only fade owns opacity`);
      assert.deepEqual(effects[1].frames.map(frame => [frame.opacity, frame.transform]), [[undefined, "translateY(8px)"], [undefined, "translateY(0px)"]],
        `${root}: only slide owns transform`);
      assert.equal(effects[0].frames[0].easing, "ease", `${root}: fade easing`);
      assert.equal(effects[1].frames[0].easing, "cubic-bezier(0.2, 0, 0, 1)", `${root}: slide easing`);
    }
    const animated = await entries();
    assert.deepEqual(animated.map(item => item.id), Array(fiveRoots.length * 2).fill(id), "only the joining member may animate");
  }

  async function sample(id, times, opacity, capture = false) {
    for (const time of times) {
      const values = await evaluate(`verify.motion.sample("${id}", ${time})`);
      const fade = time === 0 ? 0 : time === 120 ? bezierHalf(.25, .1, .25, 1) : 1;
      const slide = time === 0 ? 8 : time === 120 ? 8 * (1 - bezierHalf(.2, 0, 0, 1)) : 0;
      for (const [index, value] of values.entries()) {
        near(value.opacity, opacity * fade, `${id} root ${index} at ${time}ms opacity`);
        near(value.y, slide, `${id} root ${index} at ${time}ms translateY`);
        assert.ok(value.transform === "none" || value.transform === `matrix(1, 0, 0, 1, 0, ${value.y})`, "translation is on y only");
      }
      console.log(JSON.stringify({ member: id, time, targetOpacity: opacity, roots: values }));
      if (capture) {
        const { data } = await send("Page.captureScreenshot", { format: "png", captureBeyondViewport: false });
        await writeFile(join(out, `entry-${time}ms.png`), Buffer.from(data, "base64"));
      }
    }
  }

  async function cleared(id, eventType, opacity) {
    await wait(`${eventType} clears all entry classes`, `verify.motion.roots("${id}").every(root => !root.classList.contains("ng-card-enter"))
      && !verify.motion.animations().some(a => a.animationName?.startsWith("ng-card-"))`);
    const eventCount = await evaluate(`verify.motion.events.filter(a => a.type === "${eventType}" && a.name === "ng-card-slide" && a.id === "${id}").length`);
    assert.equal(eventCount, fiveRoots.length, `${eventType}: every direct root sent a slide event`);
    const settled = await evaluate(`verify.motion.roots("${id}").map(root => {
      const style = getComputedStyle(root);
      return [Number(style.opacity), style.transform];
    })`);
    assert.deepEqual(settled, Array.from({ length: fiveRoots.length }, () => [opacity, "none"]), "base styles after entry cleanup");
    console.log(JSON.stringify({ label: eventType, cleared: eventCount, settled }));
  }

  await open({ start: [1], others: [90], motion: "no-preference", controls: "", hold: "n2" });
  await noEntry("first display");
  await evaluate("__ng.add(2)");
  await wait("n2 init pending", '__ng.calls.some(c => c.command === "popup_init" && c.args.requestId === "n2")');
  await noEntry("late member before ready");
  await evaluate("__ng.releaseReady()");
  await cards(["n1", "n2"]);
  await verifyNewcomer("n2");
  await sample("n2", [0, 120, 240], 1, true);
  await cleared("n2", "animationend", 1);

  const firstEntryCount = (await entries()).length;
  await drive([{ key: "Escape" }]);
  await wait("quiet n2", 'verify.pane("n2").dataset.replyState === "quiet"');
  await noEntry("switch to quiet", firstEntryCount);
  await drive([{ click: `${content} > .msg-tools[data-note-member=n2] button:last-child` }]);
  await wait("source pre for n2", 'verify.content().querySelector("pre[data-note-member=n2]")');
  await noEntry("switch to source", firstEntryCount);
  await evaluate('__ng.failing.set("n1", "Follow-up submission error")');
  await drive([{ click: `${VISIBLE} .note-send` }]);
  await wait("error for existing note", 'verify.pane("n1").querySelector(".ng-error")');
  await noEntry("later submission error", firstEntryCount);

  await open({ start: [1, 3, 5], others: [90], paragraphs: 40, motion: "no-preference" });
  await disableAnchoring(client);
  await evaluate("document.activeElement.blur()");
  await prepare(client, "middle");
  const layout = await runStep(client, "motion disabled on E2 survivors", {
    name: "remove older member", action: '__ng.end("n1")', ids: ["n3", "n5"],
  }, { position: "middle" });
  assert.ok(layout.writes.some(write => write.before.scrollTop !== write.after.scrollTop), "E2 must really correct scroll");
  await noEntry("E2 compensation");

  await open({ start: [1, 2], others: [90, 91], motion: "no-preference" });
  await noEntry("first display of a pre-existing group");
  await drive([{ click: '[data-inbox-row="n90"]' }]);
  await cards(["n90", "n91"]);
  await noEntry("first display of the other group");
  await evaluate("__ng.add(4)");
  await wait("hidden visit has the fourth note", '__ng.items.some(item => item.requestId === "n4") && document.querySelector("[data-inbox-row=n1]").closest("[data-note-group]").dataset.noteGroup === "3"');
  await drive([{ click: '[data-inbox-row="n1"]' }]);
  await cards(["n1", "n2", "n4"]);
  await noEntry("show hidden visit again, including hidden arrival");

  await open({ start: [3], others: [90], motion: "no-preference", controls: "", holdSubmit: "n2" });
  await evaluate("__ng.add(2)");
  await cards(["n2", "n3"]);
  await verifyNewcomer("n2");
  await sample("n2", [120], 1);
  await drive([{ click: `${VISIBLE} .note-send` }]);
  await wait("newly entering n2 sending", 'verify.motion.roots("n2").every(root => root.hasAttribute("data-sent"))');
  const sendTransitions = await evaluate(`verify.motion.roots("n2").map(root => {
    const style = getComputedStyle(root);
    return [style.transitionProperty, style.transitionDuration, style.transitionTimingFunction];
  })`);
  assert.deepEqual(sendTransitions, Array.from({ length: fiveRoots.length }, () => ["opacity", "0.2s", "ease"]),
    "normal motion preserves the send opacity transition on every root");
  await sample("n2", [0, 120, 240], .5);
  await cleared("n2", "animationend", .5);

  await open({ start: [1], others: [90], motion: "no-preference", controls: "" });
  await evaluate("__ng.add(2)");
  await cards(["n1", "n2"]);
  await verifyNewcomer("n2");
  await sample("n2", [120], 1);
  // Wait for the zero-delay animations to start before testing cancellation of their active phase.
  await wait("slide animations started before cancellation",
    'verify.motion.events.filter(a => a.type === "animationstart" && a.name === "ng-card-slide" && a.id === "n2").length === 5');
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  await cleared("n2", "animationcancel", 1);

  await open({ start: [1], others: [90], controls: "", holdSubmit: "n1" });
  await evaluate("__ng.add(2)");
  await cards(["n1", "n2"]);
  await noEntry("new member with reduced motion");
  await drive([{ click: `${VISIBLE} .note-send` }]);
  await wait("reduced-motion send", 'verify.motion.roots("n1").every(root => root.hasAttribute("data-sent"))');
  await paints();
  const reduction = await evaluate(`verify.motion.roots("n1").map(root => {
    const style = getComputedStyle(root);
    return [style.opacity, style.transitionDuration, style.animationName, root.getAnimations().length, root.classList.contains("ng-card-enter")];
  })`);
  assert.deepEqual(reduction, Array.from({ length: 4 }, () => ["0.5", "0s", "none", 0, false]), "no entry or send transition under reduce");
  assert.deepEqual(await evaluate("verify.motion.history"), [], "reduced motion did not create entry or send effects");
  console.log(JSON.stringify({ label: "reduced motion send", roots: reduction, screenshots: out }));
});
