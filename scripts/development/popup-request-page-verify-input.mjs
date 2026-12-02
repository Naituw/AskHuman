import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const pane = ".inbox-request:not([inert])";
const note = pane + ' [data-note-reply="n2"]';
const second = pane + ' .q-card[data-note-member="q1"][data-q-index="1"]';
const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGOQm/AfAAJ9Aa5x8yHNAAAAAElFTkSuQmCC";
const field = selector => "document.querySelector(" + JSON.stringify(selector) + ")";

await withVite(root, base => withChrome(async client => {
  const { evaluate, send, navigate, events } = client;
  const errors = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text));
  events.addEventListener("Runtime.consoleAPICalled", ({ detail }) => {
    if (["warning", "error"].includes(detail.type)) errors.push(detail.args.map(arg => arg.value ?? arg.description).join(" "));
  });
  await send("Runtime.enable");
  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 720, deviceScaleFactor: 1, mobile: false });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  const url = new URL("prototype/popup-note-group-live.html", base);
  url.search = new URLSearchParams({ footerCheck: "", lang: "en", flow: "vertical" }).toString();
  const wait = condition => evaluate("(async () => {" +
    "const deadline = performance.now() + 5000; while (performance.now() < deadline) {" +
    "if (" + condition + ") return; await new Promise(resolve => setTimeout(resolve, 16)); }" +
    "throw new Error(" + JSON.stringify("Timed out: " + condition) + "); })()");
  await navigate(url.href);
  await wait(field(second) + " && __ng.calls.some(call => call.command === 'popup_inbox_finish')");
  const mod = await evaluate("navigator.userAgent.toLowerCase().includes('mac')") ? 4 : 2;
  async function key(key, primary = false) {
    const code = key.length === 1 ? "Key" + key.toUpperCase() : key;
    const windowsVirtualKeyCode = key === "Escape" ? 27 : key.toUpperCase().charCodeAt(0);
    const event = { key, code, windowsVirtualKeyCode, modifiers: primary ? mod : 0 };
    await send("Input.dispatchKeyEvent", { ...event, type: "rawKeyDown" });
    await send("Input.dispatchKeyEvent", { ...event, type: "keyUp" });
  }
  const click = selector => runScenario(client, [{ click: selector }], wait);
  const terminal = () => evaluate("__ng.calls.filter(call => ['submit_popup', 'cancel_popup'].includes(call.command))");
  async function paste(image, refuseNote = false) {
    return evaluate("(() => {" +
      "const clipboard = new DataTransfer(); const target = document.activeElement;" +
      (image ? "clipboard.items.add(new File([Uint8Array.from(atob(" + JSON.stringify(png) + "), c => c.charCodeAt(0))], " +
        JSON.stringify(image) + ", {type: 'image/png'}));" : "clipboard.setData('text/plain', 'native text');") +
      (refuseNote ? "void __TAURI_INTERNALS__.invoke('plugin:event|emit', {event: 'agent-resolved', payload: {requestId: 'n2', replyMode: 'off'}});" : "") +
      "const event = new ClipboardEvent('paste', {clipboardData: clipboard, bubbles: true, cancelable: true});" +
      "target.dispatchEvent(event); return event.defaultPrevented; })()");
  }

  await click(note + " [data-reply-primary]");
  await wait(field(note + " textarea") + " === document.activeElement");
  assert.equal(await paste("note-clipboard.png"), true);
  await wait(field(note + ' .thumb-preview[data-question-index="0"][data-image-index="0"]'));
  assert.equal(await evaluate("document.querySelectorAll('.thumb-preview').length"), 1);
  await key("k", true);
  await wait(field(pane + " .qr-menu"));
  await key("Escape");
  await wait("!" + field(pane + " .qr-menu"));
  await key("Escape");
  await wait(field(note) + ".dataset.replyState === 'waiting'");
  assert.deepEqual(await terminal(), []);

  await click(second + " textarea");
  await wait(field(second + " textarea") + " === document.activeElement");
  assert.equal(await paste("question-clipboard.png"), true);
  assert.equal(await paste(), false);
  const questionPicture = second + ' .thumb-preview[data-question-index="1"][data-image-index="0"]';
  await wait(field(questionPicture));
  assert.equal(await evaluate("document.querySelectorAll('.thumb-preview').length"), 2);
  await click(questionPicture);
  await wait(field(pane + " .attachment-preview img"));
  assert.equal(await evaluate(field(pane + " .attachment-preview-name") + ".textContent.trim()"), "question-clipboard.png");
  assert.equal(await evaluate(field(pane + " .attachment-preview img") + ".getAttribute('src')"), "data:image/png;base64," + png);
  await key("Escape");
  await wait("!" + field(pane + " .attachment-preview"));

  await key("f", true);
  const find = pane + " .popup-find-input";
  await wait(field(find) + " === document.activeElement");
  await runScenario(client, [{ type: "retr" }], wait);
  const mark = pane + " mark.popup-find-hit-current";
  await wait(field(mark));
  const segment = () => evaluate(field(mark) + ".closest('[data-find-seg]').dataset.findSeg");
  assert.equal(await segment(), "n1:message");
  await key("g", true);
  await wait(field(mark) + "?.closest('[data-find-seg]').dataset.findSeg === 'n2:message'");
  await key("Escape");
  await wait("!" + field(find));
  await click(note + " [data-reply-primary]");
  await wait(field(note + " textarea") + " === document.activeElement");
  assert.equal(await paste("refused.png", true), true);
  const notice = pane + " .drop-notice";
  await wait(field(notice));
  assert.match(await evaluate(field(notice) + ".textContent"), /does not take attachments/);
  assert.equal(await evaluate("document.querySelectorAll('.thumb-preview').length"), 2);
  const screenshots = "/tmp/rp-codex/p3-4-shots";
  await mkdir(screenshots, { recursive: true });
  const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
  await writeFile(join(screenshots, "4c1-paste-refused-en-light-900.png"), Buffer.from(data, "base64"));
  assert.deepEqual(await terminal(), []);
  assert.deepEqual(errors, []);
  process.stdout.write(JSON.stringify({ paste: [["n2", 0], ["q1", 1]], textPrevented: false,
    escape: ["quick reply", "note reply", "question preview"], find: ["n1:message", "n2:message"], refusedBy: "n2", terminalIpc: 0 }) + "\n");
}), { requestPages: true });
