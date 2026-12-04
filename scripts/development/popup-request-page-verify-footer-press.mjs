import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { withChrome, withVite } from "./popup-baseline-browser.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const cases = [
  { name: "withdraw", start: "2,3,q1,90", before: "q1", after: "n2", change: '__ng.end("q1", true)', sent: [], question: null },
  { name: "arrive", start: "2,3,90", before: "n2", after: "q1", change: "__ng.addQuestion(1)", sent: [], question: 0 },
  { name: "ordinary notes click", start: "2,3,90", before: "n2", after: "n2", sent: ["n2", "n3"], question: null },
  { name: "ordinary Next click", start: "2,3,q1,90", before: "q1", after: "q1", sent: [], question: 1 },
];

const action = id => {
  const button = id === "q1" ? ".btn-primary" : ".note-send";
  return `document.querySelector(${JSON.stringify(`.inbox-request:not([inert])[data-inbox-request="${id}"] .footer > button${button}`)})`;
};

await withVite(root, base => withChrome(async ({ evaluate, navigate, send }) => {
  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 720, deviceScaleFactor: 2, mobile: false });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  const paint = () => evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))");
  const wait = condition => evaluate(`(async () => {
    const deadline = performance.now() + 5000;
    while (performance.now() < deadline) {
      if (${condition}) return;
      await new Promise(requestAnimationFrame);
    }
    throw new Error(${JSON.stringify("Timed out: " + condition)});
  })()`);
  const sent = `__ng.calls.filter(call => call.command === "submit_popup").map(call => call.args.requestId)`;
  const results = [];
  for (const scenario of cases) {
    const url = new URL("prototype/popup-note-group-live.html", base);
    url.search = new URLSearchParams({ verify: "", mixed: "", start: scenario.start }).toString();
    await navigate(url.href);
    const before = action(scenario.before), after = action(scenario.after);
    await wait(`${before} && !${before}.disabled && __ng.calls.some(call => call.command === "popup_inbox_finish")`);
    const { x, y } = await evaluate(`(() => {
      const button = ${before};
      window.pressedButton = button;
      window.trustedClicks = [];
      document.addEventListener("click", event => {
        if (button.contains(event.target)) trustedClicks.push({ trusted: event.isTrusted, detail: event.detail });
      }, true);
      const bounds = button.getBoundingClientRect();
      const x = Math.floor(bounds.right - 12), y = Math.floor(bounds.top + bounds.height / 2);
      if (!button.contains(document.elementFromPoint(x, y))) throw new Error("Press misses the original button");
      return { x, y };
    })()`);
    const point = { x, y, button: "left", clickCount: 1 };
    await send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    await send("Input.dispatchMouseEvent", { ...point, type: "mousePressed", buttons: 1 });
    if (scenario.change) await evaluate(scenario.change);
    await wait(`${after} && !${after}.disabled`);
    await paint();
    assert.ok(await evaluate(`${after} === pressedButton && pressedButton.contains(document.elementFromPoint(${x}, ${y}))`),
      `${scenario.name}: the same button receives the release`);
    await send("Input.dispatchMouseEvent", { ...point, type: "mouseReleased", buttons: 0 });
    if (scenario.sent.length) await wait(`${sent}.length >= ${scenario.sent.length}`);
    await paint();
    const result = await evaluate(`({ sent: ${sent}, clicks: trustedClicks,
      question: ${scenario.after === "q1" ? '__ng.readState("q1").current' : "null"} })`);
    console.log(JSON.stringify({ scenario: scenario.name, ...result }));
    results.push(result);
  }
  assert.deepEqual(results, cases.map(({ sent, question }) => ({ sent, question, clicks: [{ trusted: true, detail: 1 }] })));
}));
