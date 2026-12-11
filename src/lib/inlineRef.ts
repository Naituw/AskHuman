/**
 * Cross-language Markdown local link/image normalization and deterministic `refKey` hashing
 * (`docs/specs/remote-inline-assets.md`), verified against `ios/Fixtures/wire-v1/inline_ref_keys.json`.
 */

export interface InlineLineRange {
  start: number;
  end: number;
}

export interface NormalizedInlineHref {
  canonical: string;
  refKey: string;
  lineRange: InlineLineRange | null;
}

const BASE32_ALPHABET = "abcdefghijklmnopqrstuvwxyz234567";
const SHA256_K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

function sha256Sync(data: Uint8Array): Uint8Array {
  const bitLen = data.length * 8;
  const paddedLen = Math.ceil((data.length + 9) / 64) * 64;
  const buf = new Uint8Array(paddedLen);
  buf.set(data);
  buf[data.length] = 0x80;
  const view = new DataView(buf.buffer);
  view.setUint32(paddedLen - 8, Math.floor(bitLen / 0x100000000), false);
  view.setUint32(paddedLen - 4, bitLen >>> 0, false);

  let h0 = 0x6a09e667;
  let h1 = 0xbb67ae85;
  let h2 = 0x3c6ef372;
  let h3 = 0xa54ff53a;
  let h4 = 0x510e527f;
  let h5 = 0x9b05688c;
  let h6 = 0x1f83d9ab;
  let h7 = 0x5be0cd19;

  const w = new Uint32Array(64);
  for (let offset = 0; offset < paddedLen; offset += 64) {
    for (let i = 0; i < 16; i++) w[i] = view.getUint32(offset + i * 4, false);
    for (let i = 16; i < 64; i++) {
      const s0 =
        ((w[i - 15] >>> 7) | (w[i - 15] << 25)) ^
        ((w[i - 15] >>> 18) | (w[i - 15] << 14)) ^
        (w[i - 15] >>> 3);
      const s1 =
        ((w[i - 2] >>> 17) | (w[i - 2] << 15)) ^
        ((w[i - 2] >>> 19) | (w[i - 2] << 13)) ^
        (w[i - 2] >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }
    let a = h0;
    let b = h1;
    let c = h2;
    let d = h3;
    let e = h4;
    let f = h5;
    let g = h6;
    let h = h7;
    for (let i = 0; i < 64; i++) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const t1 = (h + S1 + ch + SHA256_K[i] + w[i]) >>> 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const t2 = (S0 + maj) >>> 0;
      h = g;
      g = f;
      f = e;
      e = (d + t1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (t1 + t2) >>> 0;
    }
    h0 = (h0 + a) >>> 0;
    h1 = (h1 + b) >>> 0;
    h2 = (h2 + c) >>> 0;
    h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0;
    h5 = (h5 + f) >>> 0;
    h6 = (h6 + g) >>> 0;
    h7 = (h7 + h) >>> 0;
  }

  const out = new Uint8Array(32);
  const ov = new DataView(out.buffer);
  ov.setUint32(0, h0, false);
  ov.setUint32(4, h1, false);
  ov.setUint32(8, h2, false);
  ov.setUint32(12, h3, false);
  ov.setUint32(16, h4, false);
  ov.setUint32(20, h5, false);
  ov.setUint32(24, h6, false);
  ov.setUint32(28, h7, false);
  return out;
}

function base32Lower(bytes: Uint8Array): string {
  let out = "";
  let acc = 0;
  let bits = 0;
  for (let i = 0; i < bytes.length; i++) {
    acc = (acc << 8) | bytes[i];
    bits += 8;
    while (bits >= 5) {
      bits -= 5;
      out += BASE32_ALPHABET[(acc >> bits) & 31];
    }
  }
  if (bits > 0) {
    out += BASE32_ALPHABET[(acc << (5 - bits)) & 31];
  }
  return out;
}

export function percentDecodeLossy(input: string): string {
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let out = "";
  let i = 0;
  while (i < input.length) {
    if (input[i] === "%" && i + 2 < input.length && /^[0-9a-fA-F]{2}$/.test(input.slice(i + 1, i + 3))) {
      const bytes: number[] = [];
      let j = i;
      while (j + 2 < input.length && input[j] === "%" && /^[0-9a-fA-F]{2}$/.test(input.slice(j + 1, j + 3))) {
        bytes.push(parseInt(input.slice(j + 1, j + 3), 16));
        j += 3;
      }
      try {
        out += decoder.decode(Uint8Array.from(bytes));
      } catch {
        out += input.slice(i, j);
      }
      i = j;
      continue;
    }
    out += input[i++];
  }
  return out;
}

export function parseFragmentLineRange(fragment: string): InlineLineRange | null {
  const trimmed = fragment.trim();
  if (!trimmed) return null;
  const m = trimmed.match(/^L?(\d+)(?:-L?(\d+))?$/i);
  if (!m) return null;
  const start = parseInt(m[1], 10);
  if (start < 1) return null;
  const end = m[2] ? Math.max(start, parseInt(m[2], 10)) : start;
  return { start, end };
}

export function stripTrailingLineCol(input: string): [string, InlineLineRange | null] {
  const m = input.match(/:(?:(\d+):(\d+)|(\d+)-(\d+)|(\d+))$/);
  if (!m || m.index === undefined) return [input, null];
  const stripped = input.slice(0, m.index);
  if (m[1]) {
    const start = parseInt(m[1], 10);
    return [stripped, start >= 1 ? { start, end: start } : null];
  }
  if (m[3]) {
    const start = parseInt(m[3], 10);
    const end = parseInt(m[4], 10);
    return [stripped, start >= 1 ? { start, end: Math.max(start, end) } : null];
  }
  if (m[5]) {
    const start = parseInt(m[5], 10);
    return [stripped, start >= 1 ? { start, end: start } : null];
  }
  return [stripped, null];
}

export function computeInlineRefKey(canonical: string): string {
  const bytes = new TextEncoder().encode(`askhuman.inline.ref\0${canonical}`);
  const digest = sha256Sync(bytes);
  return base32Lower(digest.subarray(0, 12));
}

export function normalizeInlineHref(rawDest: string): NormalizedInlineHref | null {
  const trimmed = rawDest.trim();
  if (!trimmed) return null;
  const hIdx = trimmed.indexOf("#");
  const beforeHash = hIdx >= 0 ? trimmed.slice(0, hIdx) : trimmed;
  const frag = hIdx >= 0 ? trimmed.slice(hIdx + 1) : "";
  const qIdx = beforeHash.indexOf("?");
  const beforeQuery = qIdx >= 0 ? beforeHash.slice(0, qIdx) : beforeHash;
  const fragRange = frag ? parseFragmentLineRange(frag) : null;
  const [noLine, suffixRange] = stripTrailingLineCol(beforeQuery);
  if (!noLine) return null;
  const canonical = percentDecodeLossy(noLine);
  if (!canonical) return null;
  return {
    canonical,
    refKey: computeInlineRefKey(canonical),
    lineRange: fragRange ?? suffixRange,
  };
}
