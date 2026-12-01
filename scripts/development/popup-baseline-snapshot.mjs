// These functions also run in Chrome through Runtime.evaluate, without Node or Vite.
export function normalizeDom(root, visit = () => {}) {
  const dockIds = new Map();
  function dockId(id) {
    if (!dockIds.has(id)) {
      const marker = dockIds.size ? `seq-${dockIds.size + 1}` : "seq";
      dockIds.set(id, `popup-composer-dock-target-<${marker}>`);
    }
    return dockIds.get(id);
  }
  for (const element of root.querySelectorAll('[id^="popup-composer-dock-target-"]')) {
    if (/^popup-composer-dock-target-\d+$/.test(element.id)) dockId(element.id);
  }
  function walk(element, path) {
    visit(element, path);
    const attrs = Object.fromEntries(Array.from(element.attributes)
      .filter(({ name }) => /^(class|id|role|aria-.+|inert|hidden|disabled|tabindex|type|placeholder|contenteditable|data-(?!v-).+)$/.test(name))
      .map(({ name, value }) => [name, value.replace(/\bpopup-composer-dock-target-\d+\b/g, dockId)])
      .sort(([a], [b]) => a.localeCompare(b)));
    let index = 0;
    const children = [];
    for (const child of element.childNodes) {
      if (child.nodeType === 1) {
        children.push(walk(child, `${path}/${child.localName}[${++index}]`));
      } else if (child.nodeType === 3 && child.nodeValue) {
        // Comments can split text, but do not belong in the snapshot.
        if (typeof children.at(-1) === "string") children[children.length - 1] += child.nodeValue;
        else children.push(child.nodeValue);
      }
    }
    return { tag: element.localName, attrs, children };
  }
  return walk(root, "#app");
}

export function normalizeCalls(calls) {
  const callbacks = new Map();
  return calls.map(({ command, args = null }) => {
    if (command === "plugin:event|listen" || command === "plugin:event|unlisten") {
      const key = command.endsWith("|listen") ? "handler" : "id";
      const id = args[key];
      if (!callbacks.has(id)) callbacks.set(id, `<callback-${callbacks.size + 1}>`);
      args = { ...args, [key]: callbacks.get(id) };
    }
    return { command, args };
  });
}

export async function waitForSettled(host, status, condition) {
  const app = document.querySelector("#app");
  let mutations = 0;
  const observer = new MutationObserver(() => mutations++);
  observer.observe(app, { subtree: true, attributes: true, childList: true, characterData: true });

  const onScroll = () => mutations++;
  app.addEventListener("scroll", onScroll, true);

  // In an expanded inbox, data-settled describes the collapsed mini-list. Wait for
  // the host's last layout transaction to finish while preserving the real attribute.
  function ready(calls) {
    if (status) return app.querySelector(`.popup-status ${status}`) && calls.some(call => call.command === "popup_init");
    if (!app.firstElementChild || [...app.querySelectorAll(".popup-status")].some(el => el.getClientRects().length)) return false;
    if (host === "standalone") return calls.some(call => call.command === "popup_show_window");
    const root = app.querySelector(".inbox-root");
    if (root?.getAttribute("data-settled") === "yes") return true;
    const layout = calls.findLastIndex(call => call.command === "popup_inbox_layout");
    const finish = calls.findLastIndex(call => call.command === "popup_inbox_finish");
    return root?.getAttribute("data-view") === "expanded" && root.getAttribute("data-shifting") === "no" && layout >= 0 && finish > layout;
  }

  try {
    const deadline = performance.now() + 15_000;
    let quietFrames = 0;
    let last = "";
    while (quietFrames < 4) {
      await document.fonts.ready;
      await new Promise(requestAnimationFrame);
      const calls = window.__ng?.calls ?? [];
      const sample = `${mutations}:${calls.length}`;
      const animations = document.getAnimations();
      const settled = ready(calls) && condition() && document.fonts.status === "loaded" && animations.length === 0;
      quietFrames = settled && sample === last ? quietFrames + 1 : 0;
      if (performance.now() > deadline) {
        throw new Error(`Popup did not settle (${condition}): ${app.innerText}\nAnimations: ${animations.map(a => a.animationName ?? a.playState)}\nIPC: ${calls.map(c => c.command)}`);
      }
      last = sample;
    }
  } finally {
    observer.disconnect();
    app.removeEventListener("scroll", onScroll, true);
  }
}

export function capturePage(normalizeDom, normalizeCalls) {
  const app = document.querySelector("#app");
  if (window.__ng.unmocked.length) throw new Error(`Unmocked popup IPC commands: ${window.__ng.unmocked.join(", ")}`);
  const elements = {};
  const scroll = {};
  const active = document.activeElement;
  let focus = active ? `/${active.localName}` : null;
  const round = number => Math.round(number * 100) / 100;
  const scrollable = (overflow, size, client) =>
    overflow === "scroll" || ((overflow === "auto" || overflow === "hidden") && size > client);
  const dom = normalizeDom(app, (element, path) => {
    const { x, y, width, height } = element.getBoundingClientRect();
    elements[path] = { x: round(x), y: round(y), width: round(width), height: round(height) };
    if (element === active) focus = path;
    const { overflowX, overflowY } = getComputedStyle(element);
    if (scrollable(overflowY, element.scrollHeight, element.clientHeight)
        || scrollable(overflowX, element.scrollWidth, element.clientWidth)) {
      scroll[path] = { scrollTop: round(element.scrollTop), scrollHeight: element.scrollHeight, clientHeight: element.clientHeight };
    }
  });
  return {
    dom,
    rects: { viewport: { width: innerWidth, height: innerHeight }, devicePixelRatio, elements, scroll },
    state: {
      focus,
      selection: active instanceof HTMLTextAreaElement || active instanceof HTMLInputElement
        ? { start: active.selectionStart, end: active.selectionEnd } : null,
      ipc: normalizeCalls(window.__ng.calls),
    },
  };
}
