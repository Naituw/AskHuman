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

export function groupAddress(element, rawPath) {
  const visit = element.closest("[data-inbox-request]");
  if (!visit) return [null, null, "inbox", rawPath];
  const visitId = visit.getAttribute("data-inbox-request");
  const contentSelector = ".popup-main > .content";
  const stack = `${contentSelector} > .note-group-stack`;
  const card = `:is(${contentSelector}, ${stack}) > section[data-note-card]`;
  const slot = `${card} > .note-group-slot`;
  const legacyRoots = `${slot} > `;
  const flatRoots = `${contentSelector} > `;
  const memberRoots = `${legacyRoots}*, ${flatRoots}[data-note-member]`;

  function memberId(root) {
    const card = root.closest("section[data-note-card]");
    const legacy = card?.getAttribute("data-note-card");
    const marked = root.getAttribute("data-note-member");
    if (marked !== null && legacy !== undefined && marked !== legacy) {
      throw new Error(`Group address ${rawPath}: member ${marked} disagrees with legacy card ${legacy}`);
    }
    return marked ?? legacy;
  }

  function relativePath(root, target) {
    const parts = [];
    for (let node = target; node !== root; node = node.parentElement) {
      if (node.hasAttribute("data-attachment-index")) {
        parts.push(`attachment[${node.getAttribute("data-attachment-index")}]`);
      } else if (node.matches(".msg-tools > .mt-btn")) {
        parts.push(node.querySelector(".mt-copy") ? "copy" : "source");
      } else {
        const index = Array.prototype.indexOf.call(node.parentElement.children, node) + 1;
        parts.push(`${node.localName}[${index}]`);
      }
    }
    return parts.reverse().join("/");
  }

  const root = element.closest(memberRoots);
  if (root) {
    if (root.matches(".q-card")) {
      const part = `q[${root.getAttribute("data-q-index")}]`;
      return [visitId, memberId(root), "question", [part, relativePath(root, element)].filter(Boolean).join("/")];
    }
    const roles = [
      [".ng-head", "head"], [".markdown-body, pre.plain-body", "body"], [".attachments", "attachments"],
      [".msg-tools", "tools"], ["[data-note-reply]", "reply"],
      [".q-header", "question-heading"], [".question-pane", "question"],
    ];
    const role = roles.find(([selector]) => root.matches(selector));
    if (!role) throw new Error(`Unknown group member root at ${rawPath}`);
    return [visitId, memberId(root), role[1], relativePath(root, element)];
  }

  for (const [selector, part] of [[stack, "stack"], [card, "card"], [slot, "slot"], [".note-group-layers", "layers"]]) {
    if (element.matches(selector)) return [visitId, memberId(element) ?? null, "shell", part];
  }

  const content = element.closest(contentSelector);
  if (content) {
    if (element === content) return [visitId, null, "scroller", ""];
    const status = element.closest(`${flatRoots}.question-status`);
    if (status) return [visitId, visitId, "question-status", relativePath(status, element)];
    for (const [selector, role] of [[".todo-section", "todo"], [".dev-verification", "banner"], [".question-skip", "question-skip"]]) {
      const region = element.closest(`${flatRoots}${selector}`);
      if (region) return [visitId, null, role, relativePath(region, element)];
    }
    // A mixed cell can keep a visited singleton mounted after switching away.
    if (!content.querySelector(memberRoots)) return [visitId, visitId, "singleton", relativePath(content, element)];
    throw new Error(`Unknown group content element at ${rawPath} (${element.localName}.${element.getAttribute("class") ?? ""}) in visit ${visitId}`);
  }

  const preview = element.closest(".attachment-preview, .attachment-preview-divider");
  if (preview) {
    const selected = visit.querySelectorAll(".popup-main :is(.attachment.selected[data-attachment-index], .thumb.selected)");
    if (selected.length !== 1) throw new Error(`Expected one selected preview item in visit ${visitId}, got ${selected.length}`);
    const item = selected[0];
    const ownerRoot = item.closest(memberRoots);
    const fileIndex = item.getAttribute("data-attachment-index");
    const slot = fileIndex === null
      ? `reply-image[${item.querySelector(".thumb-preview").getAttribute("data-image-index")}]`
      : `attachment[${fileIndex}]`;
    const role = preview.matches(".attachment-preview") ? "preview" : "preview-divider";
    return [visitId, ownerRoot ? memberId(ownerRoot) : visitId, role, [slot, relativePath(preview, element)].filter(Boolean).join("/")];
  }

  const layer = element.closest(".an-layer");
  if (layer) {
    const heads = [...visit.querySelectorAll(`${legacyRoots}.ng-head, ${flatRoots}.ng-head[data-note-member]`)];
    const layers = [...visit.querySelectorAll(".an-layer")];
    // The legacy host puts the representative's layer first, followed by the other members in render order.
    const head = heads[layers.indexOf(layer)];
    if (heads.length && (heads.length !== layers.length || !head)) {
      throw new Error(`Cannot attribute annotation layers in visit ${visitId}`);
    }
    return [visitId, head ? memberId(head) : visitId, "layer", relativePath(layer, element)];
  }

  for (const [selector, role] of [
    [".footer", "footer"], [".navbar", "navbar"], [".popup-find-bar", "find"],
    [".composer-dock", "dock"], [".confirm-overlay", "overlay"],
  ]) {
    const region = element.closest(selector);
    if (region) return [visitId, null, role, relativePath(region, element)];
  }
  return [visitId, null, "visit", relativePath(visit, element)];
}

export function capturePage(normalizeDom, normalizeCalls, addressOf) {
  const app = document.querySelector("#app");
  if (window.__ng.unmocked.length) throw new Error(`Unmocked popup IPC commands: ${window.__ng.unmocked.join(", ")}`);
  const elements = {};
  const elementAddresses = {};
  const scroll = {};
  const scrollAddresses = {};
  const active = document.activeElement;
  let focus = active ? `/${active.localName}` : null;
  let focusAddress = active && addressOf ? [null, null, "document", focus] : null;
  const round = number => Math.round(number * 100) / 100;
  const scrollable = (overflow, size, client) =>
    overflow === "scroll" || ((overflow === "auto" || overflow === "hidden") && size > client);
  const dom = normalizeDom(app, (element, path) => {
    const { x, y, width, height } = element.getBoundingClientRect();
    elements[path] = { x: round(x), y: round(y), width: round(width), height: round(height) };
    if (addressOf) elementAddresses[path] = addressOf(element, path);
    if (element === active) {
      focus = path;
      if (addressOf) focusAddress = elementAddresses[path];
    }
    const { overflowX, overflowY } = getComputedStyle(element);
    if (scrollable(overflowY, element.scrollHeight, element.clientHeight)
        || scrollable(overflowX, element.scrollWidth, element.clientWidth)) {
      scroll[path] = { scrollTop: round(element.scrollTop), scrollHeight: element.scrollHeight, clientHeight: element.clientHeight };
      if (addressOf) scrollAddresses[path] = elementAddresses[path];
    }
  });
  return {
    dom,
    rects: { viewport: { width: innerWidth, height: innerHeight }, devicePixelRatio, elements, scroll, ...(addressOf && { scrollAddresses, elementAddresses }) },
    state: {
      focus,
      ...(addressOf && { focusAddress }),
      selection: active instanceof HTMLTextAreaElement || active instanceof HTMLInputElement
        ? { start: active.selectionStart, end: active.selectionEnd } : null,
      ipc: normalizeCalls(window.__ng.calls),
    },
  };
}
