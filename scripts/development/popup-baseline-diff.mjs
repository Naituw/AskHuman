import { isDeepStrictEqual as equal } from "node:util";

const show = value => value === undefined ? "(missing)" : JSON.stringify(value);
const change = (before, after) => `${show(before)} → ${show(after)}`;

export const KINDS = ["dom", "rects", "scroll", "state", "pixels"];

export function parseKinds(value) {
  const kinds = new Set(value === undefined ? KINDS : value.split(","));
  for (const kind of kinds) {
    if (!KINDS.includes(kind)) throw new Error(`Unknown comparison kind ${JSON.stringify(kind)}. Use ${KINDS.join(",")}.`);
  }
  return kinds;
}

function childrenOf(node, path) {
  let elements = 0;
  let texts = 0;
  return node.children.map((child, index) => ({
    node: child, index,
    path: typeof child === "string" ? `${path}/text()[${++texts}]` : `${path}/${child.tag}[${++elements}]`,
  }));
}

// Align unchanged siblings first so an insertion does not look like a series of moves.
function align(a, b, same) {
  const lengths = Array.from({ length: a.length + 1 }, () => Array(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      lengths[i][j] = same(a[i], b[j]) ? 1 + lengths[i + 1][j + 1] : Math.max(lengths[i + 1][j], lengths[i][j + 1]);
    }
  }
  const pairs = [];
  const removed = [];
  const added = [];
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    if (same(a[i], b[j])) pairs.push([a[i++], b[j++]]);
    else if (lengths[i + 1][j] >= lengths[i][j + 1]) removed.push(a[i++]);
    else added.push(b[j++]);
  }
  return { pairs, removed: [...removed, ...a.slice(i)], added: [...added, ...b.slice(j)] };
}

function compareDom(base, cand, report) {
  const removed = [];
  const added = [];
  const sameNode = (a, b) => equal(a.node, b.node);
  const sameTag = (a, b) => a.node.tag === b.node.tag;

  function compare(a, b, pathA, pathB) {
    if (equal(a, b)) return;
    if (typeof a === "string") {
      report(`${pathA}: text ${change(a, b)}`);
      return;
    }
    for (const key of new Set([...Object.keys(a.attrs), ...Object.keys(b.attrs)])) {
      if (a.attrs[key] !== b.attrs[key]) report(`${pathA}: @${key} ${change(a.attrs[key], b.attrs[key])}`);
    }
    const siblings = align(childrenOf(a, pathA), childrenOf(b, pathB), sameNode);
    // Keep edited nodes in their own gaps. Exact matches crossing a gap can be moves.
    const moved = new Set();
    const unmatched = siblings.removed.filter(old => {
      const next = siblings.added.find(child => !moved.has(child) && sameNode(old, child));
      if (!next) return true;
      moved.add(next);
      report(`${old.path}: node moved to ${next.path}`);
      return false;
    });
    let left = 0;
    let right = 0;
    for (const [anchorA, anchorB] of [...siblings.pairs, [null, null]]) {
      const before = [];
      const after = [];
      // Traversal order is kept in the paths, but the entry index gives the order of text and elements together.
      while (left < unmatched.length && (!anchorA || unmatched[left].index < anchorA.index)) before.push(unmatched[left++]);
      const insertions = siblings.added;
      while (right < insertions.length && (!anchorB || insertions[right].index < anchorB.index)) {
        const child = insertions[right++];
        if (!moved.has(child)) after.push(child);
      }
      const edits = align(before, after, sameTag);
      for (const [old, next] of edits.pairs) compare(old.node, next.node, old.path, next.path);
      removed.push(...edits.removed);
      added.push(...edits.added);
    }
  }

  if (base.tag !== cand.tag) {
    report(`#app: node replaced ${change(base.tag, cand.tag)}`);
    return;
  }
  compare(base, cand, "#app", "#app");

  const matched = new Set();
  for (const old of removed) {
    const next = added.find(child => !matched.has(child) && sameNode(old, child));
    if (next) {
      matched.add(next);
      report(`${old.path}: node moved to ${next.path}`);
    } else report(`${old.path}: ${typeof old.node === "string" ? `text removed ${show(old.node)}` : `node removed <${old.node.tag}>`}`);
  }
  for (const child of added) {
    if (!matched.has(child)) report(`${child.path}: ${typeof child.node === "string" ? `text added ${show(child.node)}` : `node added <${child.node.tag}>`}`);
  }
}

function compareFields(a, b, label, report) {
  for (const key of new Set([...Object.keys(a), ...Object.keys(b)])) {
    if (!equal(a[key], b[key])) report(`${label}${key}: ${change(a[key], b[key])}`);
  }
}

function compareByPath(a, b, report) {
  for (const path of new Set([...Object.keys(a), ...Object.keys(b)])) {
    if (!(path in a) || !(path in b)) report(`${path}: ${change(a[path], b[path])}`);
    else compareFields(a[path], b[path], `${path} `, report);
  }
}

function compareState(a, b, report) {
  compareFields({ focus: a.focus, selection: a.selection }, { focus: b.focus, selection: b.selection }, "", report);
  const before = a.ipc.map((call, index) => ({ call, index }));
  const after = b.ipc.map((call, index) => ({ call, index }));
  const { removed, added } = align(before, after, (left, right) => equal(left.call, right.call));
  for (const { call, index } of removed) report(`IPC #${index + 1} removed: ${call.command} ${show(call.args)}`);
  for (const { call, index } of added) report(`IPC #${index + 1} added: ${call.command} ${show(call.args)}`);
}

export function compareSnapshots(base, cand, report, kinds = new Set(KINDS)) {
  if (kinds.has("dom") && base.dom && cand.dom) compareDom(base.dom, cand.dom, detail => report("DOM", detail));
  if (base.rects && cand.rects) {
    const a = base.rects;
    const b = cand.rects;
    if (kinds.has("rects")) {
      compareFields(a.viewport, b.viewport, "viewport ", detail => report("rects", detail));
      if (a.devicePixelRatio !== b.devicePixelRatio) report("rects", `devicePixelRatio: ${change(a.devicePixelRatio, b.devicePixelRatio)}`);
      compareByPath(a.elements, b.elements, detail => report("rects", detail));
    }
    if (kinds.has("scroll")) compareByPath(a.scroll, b.scroll, detail => report("scroll", detail));
  }
  if (kinds.has("state") && base.state && cand.state) compareState(base.state, cand.state, detail => report("state", detail));
}

// Serialized into Chrome. PNGs are decoded in the same engine that captured them.
export async function comparePngs(a, b) {
  async function decode(base64) {
    const blob = new Blob([Uint8Array.fromBase64(base64)], { type: "image/png" });
    const bitmap = await createImageBitmap(blob, { colorSpaceConversion: "none" });
    const { width, height } = bitmap;
    const context = new OffscreenCanvas(width, height).getContext("2d", { willReadFrequently: true });
    context.drawImage(bitmap, 0, 0);
    bitmap.close();
    return { width, height, pixels: new Uint32Array(context.getImageData(0, 0, width, height).data.buffer) };
  }

  const [old, next] = await Promise.all([decode(a), decode(b)]);
  const width = Math.max(old.width, next.width);
  const height = Math.max(old.height, next.height);
  let count = 0;
  let left = width;
  let top = height;
  let right = -1;
  let bottom = -1;
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const before = x < old.width && y < old.height ? old.pixels[y * old.width + x] : undefined;
      const after = x < next.width && y < next.height ? next.pixels[y * next.width + x] : undefined;
      if (before === after) continue;
      count++;
      left = Math.min(left, x);
      top = Math.min(top, y);
      right = Math.max(right, x);
      bottom = Math.max(bottom, y);
    }
  }
  return count ? { count, x: left, y: top, width: right - left + 1, height: bottom - top + 1 } : null;
}
