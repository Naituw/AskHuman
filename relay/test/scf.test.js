'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const http = require('node:http');
const http2 = require('node:http2');
const { once } = require('node:events');
const { clientIpFromForwardedFor, createApnsSender, createFcmSender, createServer } = require('../src/adapters/scf');
const { parseConfig } = require('../src/core');

const TOPIC = 'com.naituw.humaninloop.ios';
const ANDROID = 'com.naituw.humaninloop.android';
const FCM_TOKEN = 'MixEDCase01234567890:sample-token';
const { privateKey, publicKey } = crypto.generateKeyPairSync('rsa', { modulusLength: 2048 });
const FCM_ENV = {
  RELAY_HANDLE_KEY: crypto.randomBytes(32).toString('base64'),
  FCM_PROJECT_ID: 'sample-project',
  FCM_CLIENT_EMAIL: 'relay@example.invalid',
  FCM_PRIVATE_KEY: privateKey.export({ type: 'pkcs8', format: 'pem' }).replace(/\n/g, '\\n'),
  FCM_ANDROID_PACKAGES: `${ANDROID},${ANDROID}.play`,
};

function makeEnv() {
  const { privateKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'P-256' });
  return {
    APNS_KEY_P8: privateKey.export({ type: 'pkcs8', format: 'pem' }),
    APNS_KEY_ID: 'ABC123DEFG',
    APNS_TEAM_ID: 'TEAM123456',
    APNS_TOPIC: TOPIC,
    RELAY_HANDLE_KEY: crypto.randomBytes(32).toString('base64'),
  };
}

async function startRelay(opts = {}) {
  const sent = [];
  const sendApns =
    opts.sendApns ||
    (async (args) => {
      sent.push(args);
      return { status: 200, reason: null, apnsId: 'apns-1' };
    });
  const server = createServer({ env: makeEnv(), sendApns, retryDelayMs: 1, log: () => {}, ...opts.server });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const base = `http://127.0.0.1:${server.address().port}`;
  return { server, base, sent, close: () => new Promise((r) => server.close(r)) };
}

async function call(base, method, path, body) {
  const res = await fetch(base + path, {
    method,
    headers: { 'content-type': 'application/json' },
    body: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body),
  });
  return { status: res.status, json: await res.json() };
}

async function registerHandle(base) {
  const r = await call(base, 'POST', '/v1/register', {
    deviceToken: 'b'.repeat(64),
    env: 'dev',
    bundleId: TOPIC,
    appVer: '1',
  });
  assert.equal(r.status, 200);
  return r.json.handle;
}

async function registerFcm(base, token = FCM_TOKEN) {
  const r = await call(base, 'POST', '/v1/register', { provider: 'fcm', token, packageId: ANDROID });
  assert.equal(r.status, 200);
  assert.match(r.json.handle, /^v2\./);
  return r.json.handle;
}

const pushBody = (handle, extra = {}) => ({
  handle,
  kind: 'alert',
  locKey: 'PUSH_ASK',
  threadId: 'mac-1',
  collapseId: 'req-1',
  ah: { f: 'm', k: 1, n: 'n', c: 'c' },
  ...extra,
});

test('health reports configuration without secrets', async () => {
  const r = await startRelay();
  const res = await call(r.base, 'GET', '/v1/health');
  assert.deepEqual(res.json, { ok: true, v: 1, apns: true, fcm: false, providers: ['apns'] });
  await r.close();
});

test('health works behind a path prefix', async () => {
  const r = await startRelay();
  const res = await call(r.base, 'GET', '/release/askhuman/v1/health');
  assert.equal(res.status, 200);
  await r.close();
});

test('FCM-only and combined health list only configured providers and keep v1', async (t) => {
  for (const apns of [false, true]) {
    const env = apns ? { ...makeEnv(), ...FCM_ENV } : FCM_ENV;
    const r = await startRelay({ server: { env } });
    t.after(r.close);
    const health = await call(r.base, 'GET', '/v1/health');
    assert.deepEqual(health.json, { ok: true, v: 1, apns, fcm: true, providers: apns ? ['apns', 'fcm'] : ['fcm'] });
    if (!apns) assert.equal(await registerStatus(r.base), 503);
  }
});

test('health reports providers not ready when RELAY_HANDLE_KEY is missing', async (t) => {
  const env = { ...makeEnv(), ...FCM_ENV };
  delete env.RELAY_HANDLE_KEY;
  const r = await startRelay({ server: { env } });
  t.after(r.close);
  const health = await call(r.base, 'GET', '/v1/health');
  assert.deepEqual(health.json, { ok: true, v: 1, apns: false, fcm: false, providers: [] });
});

// A local HTTP server exercises both real fetch requests without any Google credentials.
async function googleStub(t) {
  const stub = {
    exchanges: [], messages: [],
    oauth: () => [200, { access_token: `access-${stub.exchanges.length}`, expires_in: 3600 }],
    fcm: () => [200, { name: 'projects/sample-project/messages/123' }],
  };
  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const record = { method: req.method, url: req.url, headers: req.headers, body: Buffer.concat(chunks).toString() };
    const oauth = req.url === '/token';
    (oauth ? stub.exchanges : stub.messages).push(record);
    const [status, result] = oauth ? stub.oauth() : stub.fcm();
    res.writeHead(status, { 'content-type': 'application/json' });
    res.end(JSON.stringify(result));
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const apiBase = `http://127.0.0.1:${server.address().port}`;
  stub.options = { fcm: parseConfig(FCM_ENV).fcm, tokenUrl: apiBase + '/token', apiBase };
  return stub;
}

test('FCM signs RS256 assertions and coalesces OAuth exchange and refresh five minutes early', async (t) => {
  const google = await googleStub(t);
  let now = 1_800_000_000_000;
  const send = createFcmSender({ ...google.options, now: () => now });
  const body = JSON.stringify({ message: { token: FCM_TOKEN } });
  const burst = () => Promise.all(Array.from({ length: 4 }, () => send({ body })));
  assert.deepEqual((await burst()).map((r) => r.status), [200, 200, 200, 200]);
  assert.equal(google.exchanges.length, 1);
  const exchange = google.exchanges[0];
  assert.equal(exchange.method, 'POST');
  assert.match(exchange.headers['content-type'], /^application\/x-www-form-urlencoded/);
  const form = new URLSearchParams(exchange.body);
  assert.equal(form.get('grant_type'), 'urn:ietf:params:oauth:grant-type:jwt-bearer');
  const [header, claims, sig] = form.get('assertion').split('.');
  assert.deepEqual(JSON.parse(Buffer.from(header, 'base64url')), { alg: 'RS256', typ: 'JWT' });
  assert.deepEqual(JSON.parse(Buffer.from(claims, 'base64url')), {
    iss: FCM_ENV.FCM_CLIENT_EMAIL, aud: google.options.tokenUrl,
    scope: 'https://www.googleapis.com/auth/firebase.messaging', iat: now / 1000, exp: now / 1000 + 3600,
  });
  assert.ok(crypto.verify('RSA-SHA256', Buffer.from(`${header}.${claims}`), publicKey, Buffer.from(sig, 'base64url')));
  now += 3_299_999;
  await send({ body });
  assert.equal(google.exchanges.length, 1);
  now++;
  await burst();
  assert.equal(google.exchanges.length, 2);
  assert.equal(google.messages.length, 9);
  for (const [i, msg] of google.messages.entries()) {
    assert.equal(msg.method, 'POST');
    assert.equal(msg.url, '/v1/projects/sample-project/messages:send');
    assert.equal(msg.headers.authorization, i < 5 ? 'Bearer access-1' : 'Bearer access-2');
    assert.equal(msg.headers['content-type'], 'application/json');
    assert.equal(msg.body, body);
  }
});

test('the default Google endpoints share one ten-second deadline with no automatic resend', async (t) => {
  const calls = [];
  const timeout = t.mock.method(AbortSignal, 'timeout');
  t.mock.method(globalThis, 'fetch', async (url, { signal }) => {
    calls.push({ url: String(url), signal });
    if (calls.length === 1) return Response.json({ access_token: 'access', expires_in: 3600 });
    throw new Error('network');
  });
  const send = createFcmSender({ fcm: parseConfig(FCM_ENV).fcm });
  await assert.rejects(send({ body: '{}' }), /network/);
  assert.deepEqual(calls.map((c) => c.url), [
    'https://oauth2.googleapis.com/token',
    'https://fcm.googleapis.com/v1/projects/sample-project/messages:send',
  ]);
  assert.deepEqual(timeout.mock.calls.map((c) => c.arguments), [[10_000]]);
  assert.equal(calls[0].signal, calls[1].signal);
});

test('FCM-only push isolates OAuth failures, retries only on the next request and logs no secrets', async (t) => {
  const google = await googleStub(t);
  const logs = [];
  const sendFcm = createFcmSender(google.options);
  const r = await startRelay({ server: { env: FCM_ENV, sendFcm, log: (line) => logs.push(line) } });
  t.after(r.close);
  const handle = await registerFcm(r.base);
  const push = (h) => call(r.base, 'POST', '/v1/push', pushBody(h));
  assert.deepEqual(await push('v2.invalid'), { status: 401, json: { error: 'bad_handle' } });
  assert.equal(google.exchanges.length, 0);
  google.oauth = () => [401, { error: 'invalid_client', error_description: 'provider-secret' }];
  const rejected = await push(handle);
  assert.equal(rejected.status, 502);
  assert.deepEqual(rejected.json, { error: 'fcm_error', status: 401 });
  assert.equal(google.exchanges.length, 1);
  assert.equal(google.messages.length, 0);
  google.oauth = () => [200, { access_token: 'provider-secret', expires_in: 3600 }];
  assert.deepEqual(await push(handle), { status: 200, json: { ok: true } });
  assert.equal(google.exchanges.length, 2);
  assert.equal(JSON.parse(google.messages[0].body).message.token, FCM_TOKEN);
  assert.equal(r.sent.length, 0);
  const output = JSON.stringify([logs, rejected]);
  for (const secret of [FCM_TOKEN, handle, 'provider-secret', FCM_ENV.FCM_CLIENT_EMAIL]) {
    assert.ok(!output.includes(secret));
  }
});

test('only explicit FCM UNREGISTERED invalidates a device, never auth or generic NOT_FOUND', async (t) => {
  const google = await googleStub(t);
  const r = await startRelay({ server: { env: FCM_ENV, sendFcm: createFcmSender(google.options) } });
  t.after(r.close);
  const handle = await registerFcm(r.base);
  const detail = (errorCode) => ({ details: [{}, { '@type': 'type.googleapis.com/google.firebase.fcm.v1.FcmError', errorCode }] });
  for (const [status, error, expected] of [
    [401, { status: 'UNAUTHENTICATED' }, 502],
    [403, detail('SENDER_ID_MISMATCH'), 502],
    [401, detail('THIRD_PARTY_AUTH_ERROR'), 502],
    [404, { status: 'NOT_FOUND' }, 502],
    [429, detail('QUOTA_EXCEEDED'), 502],
    [503, { status: 'UNAVAILABLE' }, 502],
    [404, { status: 'NOT_FOUND', ...detail('UNREGISTERED') }, 410],
    [404, { status: 'NOT_FOUND', message: 'UNREGISTERED' }, 410],
  ]) {
    google.fcm = () => [status, { error }];
    const result = await call(r.base, 'POST', '/v1/push', pushBody(handle));
    assert.equal(result.status, expected);
    assert.equal(result.json.error, expected === 410 ? 'gone' : 'fcm_error');
  }
  assert.equal(google.messages.length, 8);
  assert.equal(google.exchanges.length, 3);
});

test('FCM registration, client and token bursts cannot consume the APNs buckets', async (t) => {
  const env = { ...makeEnv(), ...FCM_ENV };
  const sendFcm = async () => ({ status: 200 });
  const r = await startRelay({ server: { env, sendFcm, now: () => 1_800_000_000_000 } });
  t.after(r.close);
  const token = 'b'.repeat(64);
  const push = async (handle) => (await call(r.base, 'POST', '/v1/push', pushBody(handle))).status;
  const fcm = await registerFcm(r.base, token);
  for (let i = 0; i < 10; i++) assert.equal(await push(fcm), 200);
  assert.equal(await push(await registerFcm(r.base, token)), 429);
  for (let i = 0; i < 3; i++) {
    const handle = await registerFcm(r.base, FCM_TOKEN + i);
    for (let j = 0; j < 10; j++) assert.equal(await push(handle), i === 2 && j === 9 ? 429 : 200);
  }
  for (let i = 5; i < 30; i++) await registerFcm(r.base);
  const reg = await call(r.base, 'POST', '/v1/register', { provider: 'fcm', token, packageId: ANDROID });
  assert.equal(reg.status, 429);
  assert.equal(await push(await registerHandle(r.base)), 200);
  assert.equal(r.sent.length, 1);
});

test('a stalled FCM burst leaves APNs capacity and releases its slots on failure', async (t) => {
  let release, full;
  const blocked = new Promise((resolve) => { release = resolve; });
  const saturated = new Promise((resolve) => { full = resolve; });
  let count = 0;
  const sendFcm = async () => {
    if (++count <= 4) {
      if (count === 4) full();
      await blocked;
      throw new Error('network');
    }
    return { status: 200 };
  };
  const r = await startRelay({ server: { env: { ...makeEnv(), ...FCM_ENV }, sendFcm } });
  t.after(r.close);
  const fcm = await registerFcm(r.base);
  const apns = await registerHandle(r.base);
  const push = async (h) => (await call(r.base, 'POST', '/v1/push', pushBody(h))).status;
  const burst = Array.from({ length: 4 }, () => push(fcm));
  try {
    assert.equal(await Promise.race([saturated, ...burst]), undefined, 'all four pushes should reach FCM');
    assert.equal(await push(fcm), 429);
    assert.equal(await push(apns), 200);
  } finally {
    release();
  }
  assert.deepEqual(await Promise.all(burst), [502, 502, 502, 502]);
  assert.equal(await push(fcm), 200);
});

test('register then push reaches APNs with bearer auth and the dev environment', async () => {
  const r = await startRelay();
  const handle = await registerHandle(r.base);
  const res = await call(r.base, 'POST', '/v1/push', pushBody(handle));
  assert.equal(res.status, 200);
  assert.deepEqual(res.json, { ok: true, apnsId: 'apns-1' });
  assert.equal(r.sent.length, 1);
  assert.equal(r.sent[0].env, 'dev');
  assert.equal(r.sent[0].path, `/3/device/${'b'.repeat(64)}`);
  assert.match(r.sent[0].headers.authorization, /^bearer [\w-]+\.[\w-]+\.[\w-]+$/);
  await r.close();
});

test('APNs "gone" answers become 410', async () => {
  const r = await startRelay({ sendApns: async () => ({ status: 410, reason: 'Unregistered' }) });
  const handle = await registerHandle(r.base);
  const res = await call(r.base, 'POST', '/v1/push', pushBody(handle));
  assert.equal(res.status, 410);
  assert.equal(res.json.error, 'gone');
  await r.close();
});

test('TooManyProviderTokenUpdates is retried once', async () => {
  let calls = 0;
  const r = await startRelay({
    sendApns: async () => {
      calls += 1;
      return calls === 1
        ? { status: 429, reason: 'TooManyProviderTokenUpdates' }
        : { status: 200, apnsId: 'ok' };
    },
  });
  const handle = await registerHandle(r.base);
  const res = await call(r.base, 'POST', '/v1/push', pushBody(handle));
  assert.equal(res.status, 200);
  assert.equal(calls, 2);
  await r.close();
});

test('network failures to APNs become 502', async () => {
  const r = await startRelay({
    sendApns: async () => {
      throw new Error('boom');
    },
  });
  const handle = await registerHandle(r.base);
  const res = await call(r.base, 'POST', '/v1/push', pushBody(handle));
  assert.equal(res.status, 502);
  assert.equal(res.json.error, 'apns_error');
  await r.close();
});

test('bad handle, bad JSON, unknown route and oversize body', async () => {
  const r = await startRelay();
  assert.equal((await call(r.base, 'POST', '/v1/push', pushBody('v1.nope'))).status, 401);
  assert.equal((await call(r.base, 'POST', '/v1/push', '{not json')).status, 400);
  assert.equal((await call(r.base, 'GET', '/v2/whatever')).status, 404);
  assert.equal((await call(r.base, 'POST', '/v1/register', 'x'.repeat(20_000))).status, 413);
  await r.close();
});

test('register refuses another bundle id', async () => {
  const r = await startRelay();
  const res = await call(r.base, 'POST', '/v1/register', {
    deviceToken: 'c'.repeat(64),
    env: 'prod',
    bundleId: 'com.other',
  });
  assert.equal(res.status, 400);
  await r.close();
});

test('per-handle rate limit returns 429 after the burst', async () => {
  const r = await startRelay({ server: { now: () => 1_800_000_000_000 } });
  const handle = await registerHandle(r.base);
  let last = 0;
  for (let i = 0; i < 12; i++) {
    last = (await call(r.base, 'POST', '/v1/push', pushBody(handle))).status;
  }
  assert.equal(last, 429);
  await r.close();
});

test('re-registering handles for the same device token cannot bypass push rate limit', async () => {
  const r = await startRelay({ server: { now: () => 1_800_000_000_000 } });
  const statuses = [];
  for (let i = 0; i < 12; i++) {
    const handle = await registerHandle(r.base);
    statuses.push((await call(r.base, 'POST', '/v1/push', pushBody(handle))).status);
  }
  assert.deepEqual(statuses.slice(0, 10), Array(10).fill(200));
  assert.equal(statuses[10], 429);
  assert.equal(statuses[11], 429);
  await r.close();
});

test('push accepts PUSH_FOLLOW_INCOMPLETE and enforces per-client rate limit', async () => {
  const r = await startRelay({ server: { now: () => 1_800_000_000_000 } });
  const handle = await registerHandle(r.base);
  const ok = await call(r.base, 'POST', '/v1/push', pushBody(handle, { locKey: 'PUSH_FOLLOW_INCOMPLETE' }));
  assert.equal(ok.status, 200);
  // Flood with invalid handles from one client IP: should hit 429 after the 40-request client burst.
  let rateLimited = false;
  for (let i = 0; i < 45; i++) {
    const res = await fetch(`${r.base}/v1/push`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', 'x-forwarded-for': viaGateway('198.51.100.9') },
      body: JSON.stringify(pushBody('v1.bad')),
    });
    if (res.status === 429) {
      rateLimited = true;
      break;
    }
  }
  assert.equal(rateLimited, true);
  await r.close();
});

// What the SCF gateway sends: the real client first, then the gateway and the function host.
const viaGateway = (client) => `${client}, 11.163.3.223, 10.130.162.47`;

async function registerStatus(base, forwardedFor) {
  const res = await fetch(`${base}/v1/register`, {
    method: 'POST',
    headers: { 'content-type': 'application/json', ...(forwardedFor ? { 'x-forwarded-for': forwardedFor } : {}) },
    body: JSON.stringify({ deviceToken: 'b'.repeat(64), env: 'dev', bundleId: TOPIC, appVer: '1' }),
  });
  await res.arrayBuffer();
  return res.status;
}

async function registerMany(base, forwardedFor, count) {
  const statuses = [];
  for (let i = 0; i < count; i++) statuses.push(await registerStatus(base, forwardedFor(i)));
  return statuses;
}

test('client address is the entry before the two trusted hops', () => {
  const ip = (header, hops = 2) => clientIpFromForwardedFor(header, hops);
  assert.equal(ip(viaGateway('198.51.100.7')), '198.51.100.7');
  assert.equal(ip('  198.51.100.7 ,11.1.1.1,  10.1.1.1 '), '198.51.100.7');
  assert.equal(ip(viaGateway('2001:db8::5')), '2001:db8::5');
  // Whatever the caller put in front of the gateway's entries is ignored.
  assert.equal(ip(`1.2.3.4, 5.6.7.8, ${viaGateway('198.51.100.7')}`), '198.51.100.7');
  // The hop count moves the pick; zero hops means the last entry itself.
  assert.equal(ip(viaGateway('198.51.100.7'), 1), '11.163.3.223');
  assert.equal(ip(viaGateway('198.51.100.7'), 0), '10.130.162.47');
});

test('client address is null when the header cannot be trusted', () => {
  const ip = (header, hops = 2) => clientIpFromForwardedFor(header, hops);
  for (const header of [undefined, null, 42, '', ' ', '198.51.100.7', '11.163.3.223, 10.130.162.47']) {
    assert.equal(ip(header), null, String(header));
  }
  for (const client of ['garbage', '', '198.51.100.7:4433', '[2001:db8::5]', 'unknown']) {
    assert.equal(ip(viaGateway(client)), null, client);
  }
});

test('registration is limited per client address, not for everybody at once', async () => {
  const r = await startRelay({ server: { now: () => 1_800_000_000_000 } });
  const burst = await registerMany(r.base, () => viaGateway('198.51.100.1'), 31);
  assert.deepEqual(burst.slice(0, 30), Array(30).fill(200));
  assert.equal(burst[30], 429);
  // Another client is not affected by the first one's exhausted bucket.
  assert.equal(await registerStatus(r.base, viaGateway('198.51.100.2')), 200);
  await r.close();
});

test('a forged X-Forwarded-For prefix does not buy a fresh bucket', async () => {
  const r = await startRelay({ server: { now: () => 1_800_000_000_000 } });
  const forged = (i) => `9.9.9.${i}, ${viaGateway('198.51.100.1')}`;
  const statuses = await registerMany(r.base, forged, 31);
  assert.deepEqual(statuses.slice(0, 30), Array(30).fill(200));
  assert.equal(statuses[30], 429);
  await r.close();
});

test('IPv6 clients share a bucket per /64', async () => {
  const r = await startRelay({ server: { now: () => 1_800_000_000_000 } });
  const sameNet = (i) => viaGateway(`2001:db8:1:2::${(i + 1).toString(16)}`);
  const statuses = await registerMany(r.base, sameNet, 31);
  assert.equal(statuses.filter((s) => s === 200).length, 30);
  assert.equal(statuses[30], 429);
  assert.equal(await registerStatus(r.base, viaGateway('2001:db8:1:3::1')), 200);
  await r.close();
});

test('requests without a usable client address share one small bucket', async () => {
  const r = await startRelay({ server: { now: () => 1_800_000_000_000 } });
  const mixed = (i) => (i % 2 ? 'bogus' : undefined);
  const statuses = await registerMany(r.base, mixed, 31);
  assert.equal(statuses.filter((s) => s === 200).length, 30);
  assert.equal(statuses[30], 429);
  // Identified clients still have their own buckets.
  assert.equal(await registerStatus(r.base, viaGateway('198.51.100.1')), 200);
  await r.close();
});

test('a global backstop caps registration across many clients', async () => {
  const r = await startRelay({ server: { now: () => 1_800_000_000_000 } });
  const distinct = (i) => viaGateway(`198.51.${Math.floor(i / 250)}.${(i % 250) + 1}`);
  const statuses = await registerMany(r.base, distinct, 201);
  assert.equal(statuses.filter((s) => s === 200).length, 200);
  assert.equal(statuses[200], 429);
  await r.close();
});

test('TRUSTED_PROXY_HOPS selects which forwarded address is the client', async () => {
  const env = { ...makeEnv(), TRUSTED_PROXY_HOPS: '1' };
  const r = await startRelay({ server: { env, now: () => 1_800_000_000_000 } });
  const oneHop = (client) => `${client}, 10.130.162.47`;
  const burst = await registerMany(r.base, () => oneHop('198.51.100.1'), 31);
  assert.equal(burst[30], 429);
  assert.equal(await registerStatus(r.base, oneHop('198.51.100.2')), 200);
  await r.close();
});

test('unconfigured relay answers 503 and a health check says apns=false', async () => {
  const server = createServer({ env: {}, log: () => {} });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const base = `http://127.0.0.1:${server.address().port}`;
  assert.deepEqual((await call(base, 'GET', '/v1/health')).json, {
    ok: true, v: 1, apns: false, fcm: false, providers: [],
  });
  const res = await call(base, 'POST', '/v1/push', pushBody('v1.x'));
  assert.equal(res.status, 503);
  await new Promise((r) => server.close(r));
});

test('the HTTP/2 sender posts to /3/device and parses APNs reasons', async () => {
  const seen = [];
  const apns = http2.createServer();
  apns.on('stream', (stream, headers) => {
    const chunks = [];
    stream.on('data', (c) => chunks.push(c));
    stream.on('end', () => {
      seen.push({ headers, body: Buffer.concat(chunks).toString() });
      if (seen.length === 1) {
        stream.respond({ ':status': 200, 'apns-id': 'abc' });
        stream.end();
      } else {
        stream.respond({ ':status': 400, 'content-type': 'application/json' });
        stream.end(JSON.stringify({ reason: 'BadDeviceToken' }));
      }
    });
  });
  apns.listen(0, '127.0.0.1');
  await once(apns, 'listening');
  const origin = `http://127.0.0.1:${apns.address().port}`;
  const send = createApnsSender({ origins: { prod: origin, dev: origin }, timeoutMs: 2000 });
  const args = {
    env: 'prod',
    path: '/3/device/dead',
    headers: { 'apns-topic': TOPIC, authorization: 'bearer t' },
    body: '{"aps":{}}',
  };
  assert.deepEqual(await send(args), { status: 200, reason: null, apnsId: 'abc' });
  assert.deepEqual(await send(args), { status: 400, reason: 'BadDeviceToken', apnsId: null });
  assert.equal(seen[0].headers[':path'], '/3/device/dead');
  assert.equal(seen[0].headers['apns-topic'], TOPIC);
  assert.equal(seen[0].body, '{"aps":{}}');
  // The sender keeps a pooled session; close it so it does not hold the test process open.
  send.close();
  apns.close();
});

test('the HTTP/2 sender recycles sessions idle past idleMaxAgeMs', async () => {
  const serverSessions = new Set();
  const apns = http2.createServer();
  apns.on('session', (session) => {
    serverSessions.add(session);
  });
  apns.on('stream', (stream) => {
    stream.on('data', () => {});
    stream.on('end', () => {
      stream.respond({ ':status': 200, 'apns-id': `s-${serverSessions.size}` });
      stream.end();
    });
  });
  apns.listen(0, '127.0.0.1');
  await once(apns, 'listening');
  const origin = `http://127.0.0.1:${apns.address().port}`;
  let fakeNow = 10_000;
  const send = createApnsSender({
    origins: { prod: origin, dev: origin },
    timeoutMs: 1000,
    idleMaxAgeMs: 60_000,
    now: () => fakeNow,
  });
  const args = {
    env: 'prod',
    path: '/3/device/dead',
    headers: { 'apns-topic': TOPIC, authorization: 'bearer t' },
    body: '{"aps":{}}',
  };
  assert.equal((await send(args)).status, 200);
  fakeNow += 30_000;
  assert.equal((await send(args)).status, 200);
  assert.equal(serverSessions.size, 1);

  fakeNow += 61_000;
  assert.equal((await send(args)).status, 200);
  assert.equal(serverSessions.size, 2);

  send.close();
  for (const s of serverSessions) s.destroy();
  apns.close();
});

test('a timed-out HTTP/2 stream destroys the stalled session and retries on a fresh one', async () => {
  let sessionCount = 0;
  const serverSessions = [];
  const apns = http2.createServer();
  apns.on('session', (session) => {
    sessionCount += 1;
    const id = sessionCount;
    serverSessions.push(session);
    session.on('stream', (stream) => {
      stream.on('data', () => {});
      stream.on('end', () => {
        if (id === 1) {
          // Simulate a blackholed/stalled TCP connection that never replies on session 1.
          return;
        }
        stream.respond({ ':status': 200, 'apns-id': 'recovered' });
        stream.end();
      });
    });
  });
  apns.listen(0, '127.0.0.1');
  await once(apns, 'listening');
  const origin = `http://127.0.0.1:${apns.address().port}`;
  const send = createApnsSender({ origins: { prod: origin, dev: origin }, timeoutMs: 150 });
  const args = {
    env: 'prod',
    path: '/3/device/dead',
    headers: { 'apns-topic': TOPIC, authorization: 'bearer t' },
    body: '{"aps":{}}',
  };
  const res = await send(args);
  assert.deepEqual(res, { status: 200, reason: null, apnsId: 'recovered' });
  assert.equal(sessionCount, 2);

  send.close();
  for (const s of serverSessions) s.destroy();
  apns.close();
});

test('concurrent pushes on a stalled session all retry and share the single replacement session', async () => {
  let sessionCount = 0;
  const serverSessions = [];
  const apns = http2.createServer();
  apns.on('session', (session) => {
    sessionCount += 1;
    const id = sessionCount;
    serverSessions.push(session);
    session.on('stream', (stream, headers) => {
      stream.on('data', () => {});
      stream.on('end', () => {
        if (id === 1) {
          // Stall every concurrent stream on session 1 so one timeout tears down the shared session.
          return;
        }
        stream.respond({ ':status': 200, 'apns-id': `${headers[':path']}-s${id}` });
        stream.end();
      });
    });
  });
  apns.listen(0, '127.0.0.1');
  await once(apns, 'listening');
  const origin = `http://127.0.0.1:${apns.address().port}`;
  const send = createApnsSender({ origins: { prod: origin, dev: origin }, timeoutMs: 120 });
  const makeArgs = (n) => ({
    env: 'prod',
    path: `/3/device/dev${n}`,
    headers: { 'apns-topic': TOPIC, authorization: 'bearer t' },
    body: '{"aps":{}}',
  });
  const results = await Promise.all([send(makeArgs(1)), send(makeArgs(2)), send(makeArgs(3))]);
  assert.deepEqual(
    results.map((r) => r.status),
    [200, 200, 200],
  );
  assert.equal(sessionCount, 2);

  send.close();
  for (const s of serverSessions) s.destroy();
  apns.close();
});

test('server module is a plain http server', () => {
  assert.ok(createServer({ env: {}, log: () => {} }) instanceof http.Server);
});
