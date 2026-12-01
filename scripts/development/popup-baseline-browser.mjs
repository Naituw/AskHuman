import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { join } from "node:path";

const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

async function withProcess(command, args, cwd, ready, run) {
  const child = spawn(command, args, {
    cwd, detached: true, stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, NO_COLOR: "1" },
  });
  let output = "";
  const exited = new Promise(resolve => child.once("close", resolve));
  const endpoint = new Promise((resolve, reject) => {
    const append = chunk => {
      output += chunk;
      const match = output.match(ready);
      if (match) resolve(match[1]);
    };
    child.stdout.on("data", append);
    child.stderr.on("data", append);
    child.once("error", reject);
    void exited.then(code => reject(new Error(`${command} exited (${code})\n${output}`)));
  });
  function terminate() {
    if (child.pid && child.exitCode === null && child.signalCode === null) process.kill(-child.pid, "SIGTERM");
  }
  const timer = setTimeout(terminate, 30_000);
  try {
    const address = await endpoint;
    clearTimeout(timer);
    return await run(address);
  } finally {
    clearTimeout(timer);
    terminate();
    await exited;
  }
}

async function freePort() {
  const server = createServer().listen(0, "127.0.0.1");
  await once(server, "listening");
  const { port } = server.address();
  await new Promise(resolve => server.close(resolve));
  return port;
}

export async function withVite(cwd, run, { requestPages = false } = {}) {
  const port = await freePort();
  const temp = await mkdtemp(join("/tmp", "popup-baseline-vite-"));
  try {
    // The ref worktree links node_modules. Keep Vite's optimizer from replacing another server's cache.
    const config = join(temp, "vite.config.mts");
    const flag = join(temp, "requestPagesEnabled.ts");
    if (requestPages) await writeFile(flag, "export const REQUEST_PAGES_ENABLED = true;\n");
    const alias = requestPages ? `, resolve: { alias: { "./popup/requestPagesEnabled": ${JSON.stringify(flag)} } }` : "";
    await writeFile(config, `import base from ${JSON.stringify(join(cwd, "vite.config.ts"))};
export default { ...base, cacheDir: ${JSON.stringify(join(temp, "cache"))}${alias} };
`);
    return await withProcess("pnpm", ["exec", "vite", "--config", config, "--host", "127.0.0.1", "--port", String(port), "--strictPort"],
      cwd, /Local:\s+(http:\/\/127\.0\.0\.1:\d+\/)/, run);
  } finally {
    await rm(temp, { recursive: true, force: true });
  }
}

async function connect(url) {
  const socket = new WebSocket(url);
  await Promise.race([once(socket, "open"), once(socket, "error").then(() => {
    throw new Error(`Could not connect to Chrome at ${url}`);
  })]);
  const pending = new Map();
  const events = new EventTarget();
  let highestId = 0;
  socket.addEventListener("message", ({ data }) => {
    const message = JSON.parse(data);
    if (!message.id) {
      events.dispatchEvent(new CustomEvent(message.method, { detail: message.params }));
      return;
    }
    const handler = pending.get(message.id);
    pending.delete(message.id);
    if (message.error) handler.reject(new Error(message.error.message));
    else handler.resolve(message.result);
  });
  socket.addEventListener("close", () => {
    for (const handler of pending.values()) handler.reject(new Error("Chrome disconnected"));
  });
  function send(method, params) {
    const id = ++highestId;
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
      socket.send(JSON.stringify({ id, method, params }));
    });
  }
  async function evaluate(expression) {
    const { result, exceptionDetails } = await send("Runtime.evaluate", {
      expression, awaitPromise: true, returnByValue: true,
    });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  }
  async function navigate(url) {
    const signal = AbortSignal.timeout(30_000);
    const loaded = once(events, "Page.loadEventFired", { signal });
    // The listener must be in place before navigation starts.
    const [{ errorText }] = await Promise.all([send("Page.navigate", { url }), loaded]);
    if (errorText) throw new Error(`Could not load ${url}: ${errorText}`);
  }
  await send("Page.enable");
  return { socket, send, evaluate, navigate, events };
}

export async function withChrome(run) {
  const profile = await mkdtemp(join("/tmp", "popup-baseline-chrome-"));
  try {
    return await withProcess(CHROME, [
      "--headless", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check",
      "about:blank",
    ], undefined, /DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)/, async port => {
      const response = await fetch(`http://127.0.0.1:${port}/json/list`);
      if (!response.ok) throw new Error(`Chrome target discovery returned HTTP ${response.status}`);
      const [tab] = await response.json();
      const client = await connect(tab.webSocketDebuggerUrl);
      try {
        return await run(client);
      } finally {
        client.socket.close();
      }
    });
  } finally {
    await rm(profile, { recursive: true, force: true, maxRetries: 3 });
  }
}

function targetPoint(selector, scroll) {
  const target = document.querySelector(selector);
  if (!target) throw new Error(`Missing input target: ${selector}`);
  function center() {
    const { x, y, width, height } = target.getBoundingClientRect();
    return { x: Math.floor(x + width / 2), y: Math.floor(y + height / 2) };
  }
  function hit({ x, y }) {
    return target.contains(document.elementFromPoint(x, y));
  }
  let point = center();
  if (scroll && !hit(point)) {
    target.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "instant" });
    point = center();
  }
  if (!hit(point)) throw new Error(`Input target is obscured or outside the viewport: ${selector}`);
  return point;
}

const keyCodes = { Enter: 13, Escape: 27, Tab: 9 };

export async function runScenario({ send, evaluate }, steps, settle) {
  for (const step of steps) {
    if ("click" in step) {
      const point = await evaluate(`(${targetPoint})(${JSON.stringify(step.click)}, true)`);
      await send("Input.dispatchMouseEvent", { type: "mouseMoved", ...point });
      const options = { ...point, button: "left", clickCount: 1 };
      await send("Input.dispatchMouseEvent", { type: "mousePressed", ...options, buttons: 1 });
      await send("Input.dispatchMouseEvent", { type: "mouseReleased", ...options, buttons: 0 });
    } else if ("hover" in step) {
      const point = await evaluate(`(${targetPoint})(${JSON.stringify(step.hover)}, true)`);
      await send("Input.dispatchMouseEvent", { type: "mouseMoved", ...point });
    } else if ("key" in step) {
      const parts = step.key.split("+");
      const key = parts.pop();
      const modifiers = (parts.includes("Meta") ? 4 : 0) | (parts.includes("Shift") ? 8 : 0);
      const code = key.length === 1 ? `Key${key.toUpperCase()}` : key;
      const virtualKey = keyCodes[key] ?? key.toUpperCase().charCodeAt(0);
      const options = { key, code, windowsVirtualKeyCode: virtualKey, nativeVirtualKeyCode: virtualKey };
      await send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...options, modifiers });
      await send("Input.dispatchKeyEvent", { type: "keyUp", ...options, modifiers: 0 });
    } else if ("type" in step) {
      await send("Input.insertText", { text: step.type });
    } else if ("scroll" in step) {
      const point = await evaluate(`(${targetPoint})(${JSON.stringify(step.scroll)}, false)`);
      await send("Input.dispatchMouseEvent", { type: "mouseWheel", ...point, deltaX: 0, deltaY: step.deltaY });
    } else if ("evaluate" in step) {
      await evaluate(step.evaluate);
    } else if ("wait" in step) {
      await settle(step.wait);
    } else {
      throw new Error(`Unknown scenario step: ${JSON.stringify(step)}`);
    }
  }
}
