import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

const ROOT = fileURLToPath(new URL("../..", import.meta.url));

function pageHelpers() {
  const visit = () => document.querySelector(".inbox-root[data-view=expanded][data-shifting=no] .inbox-request:not([data-answer-phase]):not([inert])");
  const content = () => visit().querySelector(".content");
  const pane = id => content().querySelector(".question-pane[data-note-reply='" + id + "'], .question-pane:not([data-note-reply])");
  const editor = id => pane(id)?.querySelector(".composer-anchor.is-docked")
    ? visit().querySelector(".composer-dock-target textarea")
    : pane(id)?.querySelector("textarea");
  const members = () => [...content().querySelectorAll(":scope > .note-message")].map(el => el.dataset.noteMember ?? visit().dataset.inboxRequest);
  const paint = () => new Promise(resolve => requestAnimationFrame(() => {
    const channel = new MessageChannel();
    channel.port1.onmessage = () => {
      channel.port1.close();
      channel.port2.close();
      resolve();
    };
    channel.port2.postMessage(null);
  }));
  window.verify = { visit, content, pane, editor, members, paint };
}

export async function runVerification(run) {
  await withVite(ROOT, base => withChrome(async client => {
    const { send, evaluate, navigate, events } = client;
    const errors = [];
    events.addEventListener("Runtime.exceptionThrown", ({ detail }) => {
      errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text);
    });
    await send("Runtime.enable");
    await send("Page.addScriptToEvaluateOnNewDocument", { source: `(${pageHelpers})();` });
    const wait = (label, condition) => evaluate(`(async () => {
      const deadline = performance.now() + 5000;
      do {
        if (${condition}) return;
        await verify.paint();
      } while (performance.now() < deadline);
      throw new Error("Timed out waiting for " + ${JSON.stringify(label)} + " — " + JSON.stringify({
        phase: [...document.querySelectorAll(".inbox-request")].map(e => [e.dataset.inboxRequest, e.dataset.answerPhase, e.style.display, e.inert]),
        members: verify.visit()?.querySelector(".content") ? verify.members() : [],
        recentCalls: window.__ng?.calls.slice(-8).map(call => [call.command, call.args?.requestId]),
      }));
    })()`);
    async function open({ width = 900, motion = "reduce", start, others = [], hold, paragraphs, controls, holdSubmit }) {
      const url = new URL("prototype/popup-note-group-live.html", base);
      for (const [name, value] of Object.entries({ verify: "", start: [...start, ...others].join(","), hold, paragraphs, controls, holdSubmit })) {
        if (value !== undefined) url.searchParams.set(name, value);
      }
      await send("Emulation.setDeviceMetricsOverride", { width, height: 720, deviceScaleFactor: 2, mobile: false });
      await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: motion }] });
      await navigate(url.href);
      await wait("initial cards", `window.__ng?.readCommitted && verify.visit()?.querySelector(".content") &&
        JSON.stringify(verify.members()) === ${JSON.stringify(JSON.stringify(start.filter(i => "n" + i !== hold).map(i => "n" + i)))}`);
    }
    const cards = (ids, representative = ids[0]) => wait(`cards ${ids} with representative ${representative}`,
      `verify.visit()?.dataset.inboxRequest === ${JSON.stringify(representative)} && JSON.stringify(verify.members()) === ${JSON.stringify(JSON.stringify(ids))}`);
    let timer;
    try {
      await Promise.race([
        run({ ...client, base, open, cards, wait, drive: steps => runScenario(client, steps, wait) }),
        new Promise((_, reject) => { timer = setTimeout(() => reject(new Error("Browser verification exceeded 120 seconds")), 120_000); }),
      ]);
      if (errors.length) throw new Error(errors.join("\n"));
    } catch (error) {
      if (errors.length) console.error(errors.join("\n"));
      throw error;
    } finally {
      clearTimeout(timer);
    }
  }));
}
