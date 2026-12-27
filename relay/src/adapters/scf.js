'use strict';

// Tencent SCF "Web function" adapter: an HTTP server on 0.0.0.0:9000, configuration from
// environment variables, APNs over HTTP/2 and FCM HTTP v1.

const crypto = require('node:crypto');
const http = require('node:http');
const http2 = require('node:http2');
const net = require('node:net');
const core = require('../core');

const APNS_ORIGINS = {
  prod: 'https://api.push.apple.com',
  dev: 'https://api.sandbox.push.apple.com',
};
const MAX_BODY_BYTES = 16 * 1024;
const INSTANCE_CONCURRENCY = 8;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// The SCF gateway appends "<client ip>, <gateway>, <function host>" to whatever X-Forwarded-For
// the caller sent (measured on function URLs and on custom domains), so the real client address
// is the entry `trustedHops` positions before the last one; anything before it is caller-supplied
// and can be forged. Returns null when the header is missing, too short or not an IP literal.
// The platform's own `x-real-ip` is the gateway, and `forwarded` / `true-client-ip` pass through
// unmodified, so none of them can be used.
function clientIpFromForwardedFor(header, trustedHops) {
  if (typeof header !== 'string') return null;
  const parts = header.split(',').map((s) => s.trim());
  const at = parts.length - 1 - trustedHops;
  if (at < 0) return null;
  return net.isIP(parts[at]) ? parts[at] : null;
}

// Sends one APNs request. HTTP/2 sessions are reused inside a warm instance and rebuilt after a
// GOAWAY, idle expiry (SCF containers freeze between pushes and NAT/APNs drop idle TCP), timeout,
// or reset; a failed attempt on a stale session is retried once on a fresh one.
function createApnsSender({
  origins = APNS_ORIGINS,
  timeoutMs = 2500,
  idleMaxAgeMs = 90_000,
  now = () => Date.now(),
} = {}) {
  const sessions = new Map();

  function forget(env, s) {
    const entry = sessions.get(env);
    if (entry && entry.session === s) sessions.delete(env);
  }

  function destroySession(env, s) {
    const entry = sessions.get(env);
    forget(env, s);
    // Fail any unfinished streams on this session BEFORE destroying the socket so Node's HTTP/2
    // teardown cannot emit a truncated `end` event that skips retry.
    const active = entry && entry.session === s ? entry.activeStreams : s._ahActiveStreams;
    if (active) {
      for (const failStream of [...active]) {
        failStream(new Error('apns session recycled'), false);
      }
      active.clear();
    }
    try {
      s.destroy();
    } catch {
      /* already destroyed */
    }
  }

  function sessionFor(env) {
    const currentNow = now();
    const existing = sessions.get(env);
    if (existing) {
      const s = existing.session;
      const stale = currentNow - existing.lastUsedAt > idleMaxAgeMs;
      if (!s.closed && !s.destroyed && !stale) {
        existing.lastUsedAt = currentNow;
        return existing;
      }
      forget(env, s);
      try {
        s.close();
      } catch {
        /* already closed */
      }
    }
    const s = http2.connect(origins[env]);
    const activeStreams = new Set();
    s._ahActiveStreams = activeStreams;
    const entry = { session: s, lastUsedAt: currentNow, activeStreams };
    s.on('error', () => forget(env, s));
    s.on('close', () => forget(env, s));
    s.on('goaway', () => {
      forget(env, s);
      try {
        s.close();
      } catch {
        /* already closed */
      }
    });
    sessions.set(env, entry);
    return entry;
  }

  function once({ env, path, headers, body }) {
    return new Promise((resolve, reject) => {
      let entry;
      try {
        entry = sessionFor(env);
      } catch (e) {
        reject(e);
        return;
      }
      const s = entry.session;
      let req;
      try {
        req = s.request({ ':method': 'POST', ':path': path, ...headers });
      } catch (e) {
        destroySession(env, s);
        reject(e);
        return;
      }
      const chunks = [];
      let status = 0;
      let apnsId = null;
      let gotResponse = false;
      let settled = false;
      const fail = (err, dropSession) => {
        if (settled) return;
        settled = true;
        entry.activeStreams.delete(fail);
        if (dropSession) destroySession(env, s);
        reject(err);
      };
      entry.activeStreams.add(fail);
      req.setTimeout(timeoutMs, () => {
        try {
          req.close(http2.constants.NGHTTP2_CANCEL);
        } catch {
          /* already closed */
        }
        // Tear down only the stalled session used by this attempt so retries open a fresh one.
        fail(new Error('apns timeout'), true);
      });
      req.on('response', (h) => {
        gotResponse = true;
        status = h[':status'];
        apnsId = h['apns-id'] || null;
      });
      req.on('data', (c) => chunks.push(c));
      req.on('end', () => {
        if (settled) return;
        if (!gotResponse) {
          fail(new Error('apns stream ended without response'), true);
          return;
        }
        settled = true;
        entry.activeStreams.delete(fail);
        entry.lastUsedAt = now();
        let reason = null;
        if (chunks.length) {
          try {
            reason = JSON.parse(Buffer.concat(chunks).toString('utf8')).reason ?? null;
          } catch {
            reason = null;
          }
        }
        resolve({ status, reason, apnsId });
      });
      req.on('close', () => {
        if (!settled) fail(new Error('apns stream closed before completion'), true);
      });
      req.on('error', (err) => fail(err, true));
      req.end(body);
    });
  }

  async function send(args) {
    try {
      return await once(args);
    } catch {
      // The failed attempt already retired its own session; do not destroy a fresh replacement
      // created by a concurrent retry.
      return once(args);
    }
  }
  send.close = () => {
    for (const { session: s } of sessions.values()) {
      try {
        s.destroy();
      } catch {
        /* already destroyed */
      }
    }
    sessions.clear();
  };
  return send;
}

function createFcmSender({
  fcm,
  tokenUrl = 'https://oauth2.googleapis.com/token',
  apiBase = 'https://fcm.googleapis.com',
  timeoutMs = 10_000,
  now = () => Date.now(),
}) {
  const url = new URL(`/v1/projects/${encodeURIComponent(fcm.projectId)}/messages:send`, apiBase);
  let cached;
  let refreshing;

  async function exchange(signal) {
    const iat = Math.floor(now() / 1000);
    const claims = {
      iss: fcm.clientEmail,
      scope: 'https://www.googleapis.com/auth/firebase.messaging',
      aud: tokenUrl,
      iat,
      exp: iat + 3600,
    };
    const encode = (value) => Buffer.from(JSON.stringify(value)).toString('base64url');
    const unsigned = `${encode({ alg: 'RS256', typ: 'JWT' })}.${encode(claims)}`;
    const signature = crypto.sign('RSA-SHA256', Buffer.from(unsigned), fcm.privateKey);
    const res = await fetch(tokenUrl, {
      method: 'POST',
      redirect: 'error',
      signal,
      body: new URLSearchParams({
        grant_type: 'urn:ietf:params:oauth:grant-type:jwt-bearer',
        assertion: `${unsigned}.${signature.toString('base64url')}`,
      }),
    });
    const { access_token, expires_in } = await res.json();
    if (!res.ok) return { status: res.status };
    if (typeof access_token !== 'string' || !access_token || !Number.isFinite(expires_in) || expires_in <= 0) {
      throw new Error('Invalid FCM OAuth response');
    }
    cached = { token: access_token, refreshAt: (iat + expires_in - 300) * 1000 };
    return cached;
  }

  function accessToken(signal) {
    if (cached && now() < cached.refreshAt) return cached;
    refreshing ??= exchange(signal).finally(() => {
      refreshing = null;
    });
    return refreshing;
  }

  return async function send({ body }) {
    // Bound the whole push, including a cold OAuth exchange, by a single deadline.
    const signal = AbortSignal.timeout(timeoutMs);
    const auth = await accessToken(signal);
    if (!auth.token) return auth;
    const res = await fetch(url, {
      method: 'POST',
      redirect: 'error',
      signal,
      headers: { authorization: `Bearer ${auth.token}`, 'content-type': 'application/json' },
      body,
    });
    if (res.status === 401 && cached === auth) cached = null;
    const { error } = await res.json();
    let errorCode = error?.details?.find((d) => d.errorCode)?.errorCode ?? error?.errorCode;
    if (!errorCode && res.status === 404 && error?.status === 'NOT_FOUND' && /\bUNREGISTERED\b/.test(error.message)) {
      errorCode = 'UNREGISTERED';
    }
    return { status: res.status, errorCode };
  };
}

function readJson(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    let tooLarge = false;
    req.on('data', (c) => {
      size += c.length;
      if (size > MAX_BODY_BYTES) {
        // Keep draining (without buffering) so the 413 answer can still be delivered.
        tooLarge = true;
        chunks.length = 0;
        return;
      }
      if (!tooLarge) chunks.push(c);
    });
    req.on('end', () => {
      if (tooLarge) {
        reject(new core.RelayError(413, 'too_large'));
        return;
      }
      if (chunks.length === 0) {
        resolve(null);
        return;
      }
      try {
        resolve(JSON.parse(Buffer.concat(chunks).toString('utf8')));
      } catch {
        reject(new core.RelayError(400, 'bad_request', 'json'));
      }
    });
    req.on('error', reject);
  });
}

// Every provider gets independent per-instance budgets, including per-token limits
// so that re-registering the same device cannot bypass the per-handle burst limit.
function requestLimiter(capacity, refillPerSec, globalRefill) {
  const perClient = new core.TokenBuckets({ capacity, refillPerSec, maxKeys: 5000 });
  const global = new core.TokenBuckets({ capacity: 200, refillPerSec: globalRefill });
  return (client, nowMs) => {
    if (!perClient.allow(client, nowMs) || !global.allow('all', nowMs)) {
      throw new core.RelayError(429, 'rate_limited');
    }
  };
}

function providerLimits(maxInFlight) {
  const deviceLimit = () => new core.TokenBuckets({ capacity: 10, refillPerSec: 2, maxKeys: 5000 });
  return {
    register: requestLimiter(30, 0.5, 10),
    push: requestLimiter(40, 5, 20),
    byHandle: deviceLimit(),
    byToken: deviceLimit(),
    inFlight: 0,
    maxInFlight,
  };
}

function createServer({
  env = process.env,
  now = () => Date.now(),
  sendApns = createApnsSender(),
  sendFcm,
  retryDelayMs = 1000,
  log = (line) => process.stderr.write(`${line}\n`),
} = {}) {
  const cfg = core.parseConfig(env);
  const sign = cfg.apns ? core.makeJwtSigner(cfg.apns) : null;
  const fcmSender = sendFcm ?? (cfg.fcm && createFcmSender({ fcm: cfg.fcm, now }));
  const limits = {
    apns: providerLimits(INSTANCE_CONCURRENCY),
    // Leave half the SCF slots available to APNs during slow Google requests.
    fcm: providerLimits(cfg.apns ? INSTANCE_CONCURRENCY / 2 : INSTANCE_CONCURRENCY),
  };
  const invalidPush = requestLimiter(40, 5, 20);

  function clientBucketKey(req) {
    return (
      core.ipBucketKey(clientIpFromForwardedFor(req.headers['x-forwarded-for'], cfg.trustedHops)) ||
      'unknown'
    );
  }

  async function handlePush(body, client) {
    const nowMs = now();
    const nowSecs = Math.floor(nowMs / 1000);
    let push;
    try {
      push = core.buildPush(body, cfg, nowSecs);
    } catch (err) {
      invalidPush(client, nowMs);
      throw err;
    }
    const budget = limits[push.provider];
    budget.push(client, nowMs);
    if (
      budget.inFlight >= budget.maxInFlight ||
      !budget.byHandle.allow(push.rid, nowMs) ||
      !budget.byToken.allow(push.tokenHash, nowMs)
    ) {
      throw new core.RelayError(429, 'rate_limited');
    }
    budget.inFlight++;
    try {
      if (push.provider === 'fcm') return core.mapFcmResult(await fcmSender({ body: push.body }));
      const args = {
        env: push.env,
        path: push.path,
        headers: { ...push.headers, authorization: `bearer ${sign(nowSecs)}` },
        body: push.body,
      };
      let res = await sendApns(args);
      if (res.status === 429 && res.reason === 'TooManyProviderTokenUpdates') {
        await sleep(retryDelayMs);
        res = await sendApns(args);
      }
      return core.mapApnsResult(res);
    } catch {
      if (push.provider === 'fcm') return core.mapFcmResult({ status: 0 });
      return { status: 502, body: { error: 'apns_error', status: 0, reason: 'network' } };
    } finally {
      budget.inFlight--;
    }
  }

  async function route(method, pathname, req) {
    const at = pathname.indexOf('/v1/');
    const path = at >= 0 ? pathname.slice(at) : pathname;
    if (method === 'GET' && path === '/v1/health') {
      const apns = Boolean(cfg.handleKey && cfg.apns);
      const fcm = Boolean(cfg.handleKey && cfg.fcm);
      const providers = [apns ? 'apns' : null, fcm ? 'fcm' : null].filter(Boolean);
      return { status: 200, body: { ok: true, v: 1, apns, fcm, providers } };
    }
    if (method === 'POST' && path === '/v1/register') {
      // A request whose address cannot be determined shares one small bucket ('unknown').
      const body = await readJson(req);
      const nowMs = now();
      limits[body?.provider === 'fcm' ? 'fcm' : 'apns'].register(clientBucketKey(req), nowMs);
      const result = core.register(body, cfg, Math.floor(nowMs / 1000));
      return { status: 200, body: result };
    }
    if (method === 'POST' && path === '/v1/push') {
      return handlePush(await readJson(req), clientBucketKey(req));
    }
    throw new core.RelayError(404, 'not_found');
  }

  const server = http.createServer(async (req, res) => {
    const started = now();
    let out;
    try {
      const { pathname } = new URL(req.url || '/', 'http://relay.local');
      out = await route(req.method || 'GET', pathname, req);
    } catch (e) {
      if (e instanceof core.RelayError) {
        out = { status: e.status, body: { error: e.code } };
      } else {
        out = { status: 500, body: { error: 'internal' } };
      }
    }
    const payload = JSON.stringify(out.body);
    res.writeHead(out.status, {
      'content-type': 'application/json',
      'content-length': Buffer.byteLength(payload),
      'cache-control': 'no-store',
    });
    res.end(payload);
    // Log only the method, status and timing: never handles, device tokens or payloads.
    log(`${req.method} ${out.status} ${now() - started}ms`);
  });
  server.on('close', () => sendApns.close?.());
  return server;
}

if (require.main === module) {
  const port = Number(process.env.PORT || 9000);
  const server = createServer();
  server.listen(port, '0.0.0.0', () => {
    process.stderr.write(`askhuman relay listening on ${port}\n`);
  });
  process.on('SIGTERM', () => server.close(() => process.exit(0)));
}

module.exports = { clientIpFromForwardedFor, createApnsSender, createFcmSender, createServer };
