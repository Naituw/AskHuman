'use strict';

// Runtime-agnostic core of the AskHuman push relay.
//
// Only Node built-ins (`crypto`, `net` for address parsing) are used; there is no HTTP server, no
// environment access and no network I/O here. `adapters/scf.js` wires this core to Tencent SCF
// (HTTP server, env vars, APNs and FCM). Porting to another cloud only needs a new adapter.
//
// Trust model: the relay sees the device token and the opaque end-to-end encrypted envelope `ah`
// (it can never decrypt it). A Mac only holds an opaque, revocable "handle". Provider signing
// keys never leave the relay.

const crypto = require('node:crypto');
const net = require('node:net');

const HANDLE_PREFIX_V1 = 'v1.';
const HANDLE_PREFIX_V2 = 'v2.';
const HANDLE_AAD = new Map([
  [HANDLE_PREFIX_V1, Buffer.from('ah-relay-handle-v1')],
  [HANDLE_PREFIX_V2, Buffer.from('ah-relay-handle-v2')],
]);
const MAX_HANDLE_LENGTH = 2048;
const HANDLE_LIFETIME_SECS = 180 * 24 * 3600;
const MAX_PUSH_BYTES = 4096;
const JWT_WINDOW_SECS = 1800;
// Proxies that append themselves to X-Forwarded-For in front of the function on Tencent SCF
// (gateway + function host). See `clientIpFromForwardedFor` in adapters/scf.js.
const DEFAULT_TRUSTED_HOPS = 2;

// The relay builds the alert itself from this allowlist, so a Mac can never choose arbitrary
// alert text. The strings are localized on the phone (Localizable.xcstrings).
const LOC_KEYS = new Set([
  'PUSH_ASK',
  'PUSH_CONFIRM',
  'PUSH_FOLLOW_DONE',
  'PUSH_FOLLOW_WAITING',
  'PUSH_FOLLOW_FAILED',
  'PUSH_FOLLOW_INCOMPLETE',
  'PUSH_RESOLVED',
  'PUSH_PROBE',
]);

class RelayError extends Error {
  constructor(status, code, detail) {
    super(code);
    this.status = status;
    this.code = code;
    this.detail = detail;
  }
}

function b64u(buf) {
  return Buffer.from(buf).toString('base64url');
}

// ---------------------------------------------------------------- config

function csvSet(value) {
  return new Set(String(value || '').split(',').map((s) => s.trim()).filter(Boolean));
}

function parseConfig(env) {
  let handleKey = null;
  if (env.RELAY_HANDLE_KEY) {
    handleKey = Buffer.from(env.RELAY_HANDLE_KEY, 'base64');
    if (handleKey.length !== 32) {
      throw new Error('RELAY_HANDLE_KEY must decode to 32 bytes');
    }
  }
  const p8 = env.APNS_KEY_P8 ? String(env.APNS_KEY_P8).replace(/\\n/g, '\n') : '';
  const apnsConfigured = Boolean(p8 && env.APNS_KEY_ID && env.APNS_TEAM_ID && env.APNS_TOPIC);
  const projectId = env.FCM_PROJECT_ID;
  const clientEmail = env.FCM_CLIENT_EMAIL;
  const privateKey = String(env.FCM_PRIVATE_KEY || '').replace(/\\n/g, '\n');
  const packages = csvSet(env.FCM_ANDROID_PACKAGES);
  // An unset or malformed value keeps the measured default: a wrong hop count only makes the
  // registration limiter coarser (everyone shares one bucket), it never takes the relay down.
  const hopsRaw = String(env.TRUSTED_PROXY_HOPS ?? '').trim();
  return {
    handleKey,
    issueV2: env.HANDLE_ISSUE_V2 === '1' || env.HANDLE_ISSUE_V2 === 'true',
    topic: env.APNS_TOPIC || '',
    apns: apnsConfigured
      ? { p8, keyId: env.APNS_KEY_ID, teamId: env.APNS_TEAM_ID, topic: env.APNS_TOPIC }
      : null,
    fcm: projectId && clientEmail && privateKey && packages.size
      ? { projectId, clientEmail, privateKey, packages }
      : null,
    revoked: csvSet(env.REVOKED_RIDS),
    trustedHops: /^[0-8]$/.test(hopsRaw) ? Number(hopsRaw) : DEFAULT_TRUSTED_HOPS,
  };
}

// ---------------------------------------------------------------- handle

function encodeHandle(key, payload) {
  const prefix = payload.p === undefined ? HANDLE_PREFIX_V1 : HANDLE_PREFIX_V2;
  const iv = crypto.randomBytes(12);
  const cipher = crypto.createCipheriv('aes-256-gcm', key, iv);
  cipher.setAAD(HANDLE_AAD.get(prefix));
  const ct = Buffer.concat([cipher.update(JSON.stringify(payload), 'utf8'), cipher.final()]);
  const handle = prefix + b64u(Buffer.concat([iv, ct, cipher.getAuthTag()]));
  if (handle.length > MAX_HANDLE_LENGTH) throw new RelayError(413, 'too_large');
  return handle;
}

function decodeHandle(key, handle) {
  const bad = () => new RelayError(401, 'bad_handle');
  if (typeof handle !== 'string' || handle.length > MAX_HANDLE_LENGTH) throw bad();
  const prefix = handle.slice(0, HANDLE_PREFIX_V1.length);
  const body = handle.slice(prefix.length);
  if (!HANDLE_AAD.has(prefix)) throw bad();
  // Node accepts non-canonical base64url, including ignored trailing characters.
  const raw = Buffer.from(body, 'base64url');
  if (raw.length < 12 + 16 + 2 || b64u(raw) !== body) throw bad();
  try {
    const decipher = crypto.createDecipheriv('aes-256-gcm', key, raw.subarray(0, 12));
    decipher.setAAD(HANDLE_AAD.get(prefix));
    decipher.setAuthTag(raw.subarray(raw.length - 16));
    const pt = Buffer.concat([decipher.update(raw.subarray(12, raw.length - 16)), decipher.final()]);
    const payload = JSON.parse(pt.toString('utf8'));
    if (prefix === HANDLE_PREFIX_V1) {
      if (payload.p !== undefined) throw bad();
    } else if (payload.p === 'fcm') {
      if (payload.tk !== undefined && !isFcmTokenKind(payload.tk)) throw bad();
    } else if (payload.p !== 'apns' || (payload.tk !== undefined && payload.tk !== 'apns_hex')) {
      throw bad();
    }
    if (
      typeof payload.dt !== 'string' ||
      (payload.e !== 'dev' && payload.e !== 'prod') ||
      typeof payload.b !== 'string' ||
      typeof payload.i !== 'number' ||
      typeof payload.x !== 'number' ||
      typeof payload.r !== 'string'
    ) {
      throw bad();
    }
    return payload;
  } catch (e) {
    if (e instanceof RelayError) throw e;
    throw bad();
  }
}

// ---------------------------------------------------------------- register

function normalizeDeviceToken(raw) {
  if (typeof raw !== 'string') return null;
  const t = raw.replace(/[\s<>]/g, '').toLowerCase();
  if (!/^[0-9a-f]+$/.test(t) || t.length < 32 || t.length > 200 || t.length % 2 !== 0) return null;
  return t;
}

function isFcmTokenKind(kind) {
  return kind === 'fid' || kind === 'fcm_token';
}

function register(body, cfg, nowSecs) {
  if (!body || typeof body !== 'object') throw new RelayError(400, 'bad_request', 'body');
  const { provider = 'apns' } = body;
  if (provider !== 'apns' && provider !== 'fcm') throw new RelayError(400, 'bad_request', 'provider');
  if (!cfg.handleKey || !cfg[provider]) throw new RelayError(503, 'not_configured');
  let target;
  if (provider === 'fcm') {
    const { token = body.deviceToken, tokenKind = 'fcm_token', packageId = body.bundleId, env = 'prod' } = body;
    if (typeof token !== 'string' || !/^[\x21-\x7e]{20,512}$/.test(token)) {
      throw new RelayError(400, 'bad_request', 'token');
    }
    if (!isFcmTokenKind(tokenKind)) throw new RelayError(400, 'bad_request', 'tokenKind');
    if (!cfg.fcm.packages.has(packageId)) throw new RelayError(400, 'bad_request', 'packageId');
    target = { p: provider, tk: tokenKind, dt: token, e: env, b: packageId };
  } else {
    const dt = normalizeDeviceToken(body.deviceToken);
    if (!dt) throw new RelayError(400, 'bad_request', 'deviceToken');
    if (body.bundleId !== cfg.topic) throw new RelayError(400, 'bad_request', 'bundleId');
    // Keep issuing the original payload until every serving version can decode v2.
    target = { dt, e: body.env, b: body.bundleId };
    if (cfg.issueV2) Object.assign(target, { p: provider, tk: 'apns_hex' });
  }
  if (target.e !== 'dev' && target.e !== 'prod') throw new RelayError(400, 'bad_request', 'env');
  const expiresAt = nowSecs + HANDLE_LIFETIME_SECS;
  const handle = encodeHandle(cfg.handleKey, {
    ...target,
    i: nowSecs,
    x: expiresAt,
    r: b64u(crypto.randomBytes(12)),
  });
  return { handle, expiresAt };
}

// ---------------------------------------------------------------- push

const THREAD_RE = /^[A-Za-z0-9._:\-]{1,64}$/;

function resolveHandle(handle, cfg, nowSecs) {
  if (!cfg.handleKey) throw new RelayError(503, 'not_configured');
  const payload = decodeHandle(cfg.handleKey, handle);
  if (payload.x <= nowSecs) throw new RelayError(401, 'bad_handle', 'expired');
  if (cfg.revoked.has(payload.r)) throw new RelayError(401, 'bad_handle', 'revoked');
  payload.p ??= 'apns';
  if (!cfg[payload.p]) throw new RelayError(503, 'not_configured');
  const allowed = payload.p === 'fcm' ? cfg.fcm.packages.has(payload.b) : payload.b === cfg.topic;
  if (!allowed) throw new RelayError(401, 'bad_handle', 'topic');
  return payload;
}

// Only the authenticated handle selects a provider. The adapter adds authorization.
function buildPush(body, cfg, nowSecs) {
  if (!body || typeof body !== 'object') throw new RelayError(400, 'bad_request', 'body');
  const h = resolveHandle(body.handle, cfg, nowSecs);
  if (body.kind !== 'alert' && body.kind !== 'replace') throw new RelayError(400, 'bad_request', 'kind');
  if (!LOC_KEYS.has(body.locKey)) throw new RelayError(400, 'bad_request', 'locKey');
  if (typeof body.threadId !== 'string' || !THREAD_RE.test(body.threadId)) {
    throw new RelayError(400, 'bad_request', 'threadId');
  }
  const collapseId = body.collapseId;
  if (
    typeof collapseId !== 'string' ||
    collapseId.length === 0 ||
    Buffer.byteLength(collapseId) > 64 ||
    !/^[\x21-\x7e]+$/.test(collapseId)
  ) {
    throw new RelayError(400, 'bad_request', 'collapseId');
  }
  const ah = body.ah;
  if (
    !ah ||
    typeof ah !== 'object' ||
    typeof ah.f !== 'string' ||
    ah.f.length > 64 ||
    !Number.isInteger(ah.k) ||
    typeof ah.n !== 'string' ||
    ah.n.length > 32 ||
    typeof ah.c !== 'string'
  ) {
    throw new RelayError(400, 'bad_request', 'ah');
  }

  const tokenHash = crypto.createHash('sha256').update(h.dt).digest('base64url');
  const target = { provider: h.p, rid: h.r, tokenHash, env: h.e };
  if (target.provider === 'fcm') {
    const data = {
      v: '1',
      kind: body.kind,
      locKey: body.locKey,
      threadId: body.threadId,
      collapseId,
      ah_f: ah.f,
      ah_k: String(ah.k),
      ah_n: ah.n,
      ah_c: ah.c,
    };
    if (Buffer.byteLength(JSON.stringify(data)) > MAX_PUSH_BYTES) throw new RelayError(413, 'too_large');
    // A withdrawal must not expire before its alert. Android collapses requests locally.
    const android = {
      priority: body.kind === 'alert' ? 'HIGH' : 'NORMAL',
      ttl: '3600s',
      restricted_package_name: h.b,
    };
    return { ...target, body: JSON.stringify({ message: { token: h.dt, data, android } }) };
  }

  const aps = {
    alert: { 'loc-key': body.locKey },
    'mutable-content': 1,
    'thread-id': body.threadId,
  };
  if (body.kind === 'alert') {
    aps.sound = 'default';
  } else {
    aps['interruption-level'] = 'passive';
  }
  const payload = JSON.stringify({ aps, ah: { f: ah.f, k: ah.k, n: ah.n, c: ah.c } });
  if (Buffer.byteLength(payload) > MAX_PUSH_BYTES) throw new RelayError(413, 'too_large');

  const headers = {
    'apns-topic': cfg.apns.topic,
    'apns-push-type': 'alert',
    'apns-priority': body.kind === 'alert' ? '10' : '5',
    'apns-collapse-id': collapseId,
    'apns-expiration': String(nowSecs + (body.kind === 'alert' ? 3600 : 600)),
    'content-type': 'application/json',
  };
  return { ...target, path: `/3/device/${h.dt}`, headers, body: payload };
}

// A provider authentication failure must never invalidate the Mac's handle.
function mapFcmResult({ status, errorCode }) {
  if (status === 200) return { status: 200, body: { ok: true } };
  if (errorCode === 'UNREGISTERED') return { status: 410, body: { error: 'gone' } };
  return { status: 502, body: { error: 'fcm_error', status } };
}

// Maps an APNs response to the relay's HTTP answer.
function mapApnsResult(res) {
  if (res.status === 200) return { status: 200, body: { ok: true, apnsId: res.apnsId || null } };
  const gone =
    res.status === 410 ||
    res.reason === 'BadDeviceToken' ||
    res.reason === 'Unregistered' ||
    res.reason === 'DeviceTokenNotForTopic';
  if (gone) return { status: 410, body: { error: 'gone', reason: res.reason || null } };
  if (res.status === 413) return { status: 413, body: { error: 'too_large' } };
  return {
    status: 502,
    body: { error: 'apns_error', status: res.status, reason: res.reason || null },
  };
}

// ---------------------------------------------------------------- JWT

// ES256 provider token. `iat` is quantized to 30-minute windows and cached so that many cold-start
// instances do not trigger APNs's token-update rate limit (TooManyProviderTokenUpdates).
function makeJwtSigner(apns) {
  let cached = { iat: -1, token: '' };
  return function jwt(nowSecs) {
    const iat = Math.floor(nowSecs / JWT_WINDOW_SECS) * JWT_WINDOW_SECS;
    if (cached.iat === iat) return cached.token;
    const header = b64u(JSON.stringify({ alg: 'ES256', kid: apns.keyId }));
    const claims = b64u(JSON.stringify({ iss: apns.teamId, iat }));
    const sig = crypto.sign('sha256', Buffer.from(`${header}.${claims}`), {
      key: apns.p8,
      dsaEncoding: 'ieee-p1363',
    });
    cached = { iat, token: `${header}.${claims}.${b64u(sig)}` };
    return cached.token;
  };
}

// ---------------------------------------------------------------- client address

// Expands an IPv6 literal (already validated by `net.isIP`) into eight 16-bit groups. A trailing
// dotted IPv4 part becomes the last two groups; a zone id is ignored.
function expandIpv6(ip) {
  let s = ip.split('%')[0];
  const v4 = s.match(/(\d+)\.(\d+)\.(\d+)\.(\d+)$/);
  if (v4) {
    const [a, b, c, d] = v4.slice(1).map(Number);
    s = `${s.slice(0, v4.index)}${((a << 8) | b).toString(16)}:${((c << 8) | d).toString(16)}`;
  }
  const halves = s.split('::');
  if (halves.length > 2) return null;
  const head = halves[0] ? halves[0].split(':') : [];
  const tail = halves.length === 2 && halves[1] ? halves[1].split(':') : [];
  const fill = 8 - head.length - tail.length;
  if (halves.length === 2 ? fill < 1 : fill !== 0) return null;
  const groups = [...head, ...Array(Math.max(fill, 0)).fill('0'), ...tail];
  if (groups.length !== 8 || !groups.every((g) => /^[0-9a-f]{1,4}$/i.test(g))) return null;
  return groups.map((g) => parseInt(g, 16));
}

// Turns a textual IP address into a rate-limit bucket key; null when it is not an IP literal.
// IPv4 is used as is, an IPv4-mapped IPv6 address collapses to its IPv4 form, and any other IPv6
// address collapses to its /64 prefix: one subscriber normally owns a whole /64 and could
// otherwise get a fresh bucket for every address inside it.
function ipBucketKey(ip) {
  if (typeof ip !== 'string') return null;
  const kind = net.isIP(ip);
  if (kind === 4) return ip;
  if (kind !== 6) return null;
  const g = expandIpv6(ip);
  if (!g) return null;
  if (g.slice(0, 5).every((x) => x === 0) && g[5] === 0xffff) {
    return `${g[6] >> 8}.${g[6] & 0xff}.${g[7] >> 8}.${g[7] & 0xff}`;
  }
  return `v6:${g.slice(0, 4).map((x) => x.toString(16)).join(':')}`;
}

// ---------------------------------------------------------------- rate limit

// Best-effort in-memory token bucket (not shared between instances).
class TokenBuckets {
  constructor({ capacity, refillPerSec, maxKeys = 2000 }) {
    this.capacity = capacity;
    this.refillPerSec = refillPerSec;
    this.maxKeys = maxKeys;
    this.map = new Map();
  }

  allow(key, nowMs) {
    let b = this.map.get(key);
    if (!b) {
      if (this.map.size >= this.maxKeys) this.map.delete(this.map.keys().next().value);
      b = { tokens: this.capacity, at: nowMs };
      this.map.set(key, b);
    }
    b.tokens = Math.min(this.capacity, b.tokens + ((nowMs - b.at) / 1000) * this.refillPerSec);
    b.at = nowMs;
    if (b.tokens < 1) return false;
    b.tokens -= 1;
    return true;
  }
}

module.exports = {
  DEFAULT_TRUSTED_HOPS,
  HANDLE_PREFIX_V1,
  HANDLE_PREFIX_V2,
  HANDLE_LIFETIME_SECS,
  LOC_KEYS,
  MAX_HANDLE_LENGTH,
  MAX_PUSH_BYTES,
  RelayError,
  TokenBuckets,
  buildPush,
  decodeHandle,
  encodeHandle,
  ipBucketKey,
  makeJwtSigner,
  mapApnsResult,
  mapFcmResult,
  parseConfig,
  register,
};
