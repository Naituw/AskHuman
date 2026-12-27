'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const core = require('../src/core');

const TOPIC = 'com.naituw.humaninloop.ios';
const NOW = 1_800_000_000;

function makeEnv(overrides = {}) {
  const { privateKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'P-256' });
  const p8 = privateKey.export({ type: 'pkcs8', format: 'pem' });
  return {
    APNS_KEY_P8: p8,
    APNS_KEY_ID: 'ABC123DEFG',
    APNS_TEAM_ID: 'TEAM123456',
    APNS_TOPIC: TOPIC,
    RELAY_HANDLE_KEY: crypto.randomBytes(32).toString('base64'),
    ...overrides,
  };
}

const TOKEN = 'a'.repeat(64);
const ANDROID = 'com.naituw.humaninloop.android';
const FCM_ENV = {
  FCM_PROJECT_ID: 'sample-project',
  FCM_CLIENT_EMAIL: 'relay@example.invalid',
  FCM_PRIVATE_KEY: 'line1\\nline2',
  FCM_ANDROID_PACKAGES: ` ${ANDROID}, ${ANDROID}.play, ,`,
  RELAY_HANDLE_KEY: crypto.randomBytes(32).toString('base64'),
};
const FCM_REG = { provider: 'fcm', token: 'MixedCase:XyZ_0123456789-abc', packageId: ANDROID };

function registerOk(cfg, nowSecs = NOW) {
  return core.register({ deviceToken: TOKEN, env: 'prod', bundleId: TOPIC, appVer: '1.0' }, cfg, nowSecs);
}

function pushBody(handle, extra = {}) {
  return {
    handle,
    kind: 'alert',
    locKey: 'PUSH_ASK',
    threadId: 'mac-abc',
    collapseId: 'req-1',
    ah: { f: 'macid', k: 1, n: 'bm9uY2U', c: 'Y2lwaGVy' },
    ...extra,
  };
}

test('parseConfig rejects a handle key that is not 32 bytes', () => {
  assert.throws(() => core.parseConfig({ RELAY_HANDLE_KEY: Buffer.alloc(16).toString('base64') }));
});

test('FCM configuration is independent and needs all four compact settings', () => {
  const cfg = core.parseConfig(FCM_ENV);
  assert.equal(cfg.apns, null);
  assert.deepEqual(cfg.fcm, {
    projectId: 'sample-project', clientEmail: FCM_ENV.FCM_CLIENT_EMAIL, privateKey: 'line1\nline2',
    packages: new Set([ANDROID, `${ANDROID}.play`]),
  });
  assert.throws(() => registerOk(cfg), { status: 503, code: 'not_configured' });
  for (const name of Object.keys(FCM_ENV)) {
    const partial = core.parseConfig({ ...FCM_ENV, [name]: '' });
    assert.throws(() => core.register(FCM_REG, partial, NOW), { status: 503, code: 'not_configured' });
  }
  assert.equal(core.parseConfig({ ...FCM_ENV, FCM_ANDROID_PACKAGES: ' , ' }).fcm, null);
  assert.throws(() => core.register(FCM_REG, core.parseConfig(makeEnv()), NOW), { status: 503 });
});

test('APNs v1 and opt-in v2 survive rollout in either direction with distinct authenticated prefixes', () => {
  const env = makeEnv(FCM_ENV);
  const cfg = core.parseConfig(env);
  const legacy = registerOk(cfg).handle;
  assert.match(legacy, /^v1\./);
  assert.equal(core.decodeHandle(cfg.handleKey, legacy).p, undefined);
  for (const flag of ['1', 'true']) {
    const upgraded = core.parseConfig({ ...env, HANDLE_ISSUE_V2: flag });
    const registration = { provider: 'apns', deviceToken: TOKEN.toUpperCase(), env: 'dev', bundleId: TOPIC };
    const { handle } = core.register(registration, upgraded, NOW);
    assert.match(handle, /^v2\./);
    const h = core.decodeHandle(cfg.handleKey, handle);
    assert.deepEqual([h.p, h.tk, h.dt, h.e], ['apns', 'apns_hex', TOKEN, 'dev']);
    assert.equal(core.buildPush(pushBody(legacy), upgraded, NOW).provider, 'apns');
    assert.equal(core.buildPush(pushBody(handle), cfg, NOW).path, `/3/device/${TOKEN}`);
    for (const swapped of [legacy.replace('v1.', 'v2.'), handle.replace('v2.', 'v1.')]) {
      assert.throws(() => core.decodeHandle(cfg.handleKey, swapped), { status: 401, code: 'bad_handle' });
    }
  }
});

test('FCM registration preserves token case, defaults and both package variants', () => {
  const cfg = core.parseConfig(FCM_ENV);
  const { handle, expiresAt } = core.register(FCM_REG, cfg, NOW);
  assert.match(handle, /^v2\./);
  assert.equal(expiresAt, NOW + 180 * 86400);
  const h = core.decodeHandle(cfg.handleKey, handle);
  assert.deepEqual(h, {
    p: 'fcm', tk: 'fcm_token', dt: FCM_REG.token, e: 'prod', b: ANDROID, i: NOW, x: expiresAt, r: h.r,
  });
  assert.ok(h.r);
  const alias = {
    provider: 'fcm', tokenKind: 'fid', deviceToken: 'Aa'.repeat(10), bundleId: `${ANDROID}.play`, env: 'dev',
  };
  const fid = core.decodeHandle(cfg.handleKey, core.register(alias, cfg, NOW).handle);
  assert.deepEqual([fid.tk, fid.dt, fid.b, fid.e], ['fid', alias.deviceToken, alias.bundleId, 'dev']);
});

test('FCM rejects invalid tokens, token kinds, environments, packages and unknown providers', () => {
  const cfg = core.parseConfig(FCM_ENV);
  for (const extra of [
    ...[null, 42, '', 'a'.repeat(19), 'x'.repeat(513), FCM_REG.token + ' ', 'x\t' + FCM_REG.token,
      FCM_REG.token + '\n', FCM_REG.token + '\x00', FCM_REG.token + '\x7f'].map((token) => ({ token })),
    { tokenKind: 'apns_hex' }, { tokenKind: null }, { env: 'stage' }, { env: null }, { packageId: '' },
    { packageId: ANDROID.toUpperCase() }, { packageId: TOPIC }, { provider: 'other' }, { provider: null },
  ]) {
    assert.throws(() => core.register({ ...FCM_REG, ...extra }, cfg, NOW), { status: 400, code: 'bad_request' });
  }
});

test('registration and push use the same 2048-character handle limit', () => {
  const cfg = core.parseConfig(FCM_ENV);
  const token = '"'.repeat(512);
  const { handle } = core.register({ ...FCM_REG, token }, cfg, NOW);
  assert.ok(handle.length > 1024 && handle.length <= 2048);
  assert.equal(JSON.parse(core.buildPush(pushBody(handle), cfg, NOW).body).message.token, token);
  assert.throws(() => core.buildPush(pushBody(handle.padEnd(2049, 'A')), cfg, NOW), { status: 401 });
  const packageId = 'com.' + 'a'.repeat(500);
  const large = core.parseConfig({ ...FCM_ENV, FCM_ANDROID_PACKAGES: packageId });
  assert.throws(() => core.register({ ...FCM_REG, token, packageId }, large, NOW), { status: 413 });
});

test('push rechecks the sealed provider configuration, allowlist, expiry and revocation', () => {
  const env = makeEnv(FCM_ENV);
  const cfg = core.parseConfig(env);
  const { handle, expiresAt } = core.register(FCM_REG, cfg, NOW);
  const h = core.decodeHandle(cfg.handleKey, handle);
  const body = pushBody(handle, { provider: 'apns', bundleId: TOPIC });
  assert.equal(core.buildPush(body, cfg, NOW).provider, 'fcm');
  const pushWith = (extra) => core.buildPush(body, core.parseConfig({ ...env, ...extra }), NOW);
  assert.throws(() => pushWith({ FCM_PRIVATE_KEY: '' }), { status: 503, code: 'not_configured' });
  assert.throws(() => pushWith({ FCM_ANDROID_PACKAGES: `${ANDROID}.play` }), { status: 401 });
  assert.throws(() => pushWith({ REVOKED_RIDS: h.r }), { status: 401 });
  assert.throws(() => core.buildPush(body, cfg, expiresAt), { status: 401 });
  for (const change of [{ p: 'unknown' }, { tk: 'apns_hex' }]) {
    const invalid = core.encodeHandle(cfg.handleKey, { ...h, ...change });
    assert.throws(() => core.buildPush(pushBody(invalid), cfg, NOW), { status: 401 });
  }
});

test('FCM sends string-only data and retains withdrawals for the full alert lifetime', () => {
  const cfg = core.parseConfig(FCM_ENV);
  const { handle } = core.register(FCM_REG, cfg, NOW);
  for (const [kind, locKey, priority] of [['alert', 'PUSH_PROBE', 'HIGH'], ['replace', 'PUSH_RESOLVED', 'NORMAL']]) {
    const body = pushBody(handle, { kind, locKey, notification: { title: 'ignored' } });
    body.ah.extra = 'ignored';
    const req = core.buildPush(body, cfg, NOW);
    assert.deepEqual(JSON.parse(req.body), {
      message: {
        token: FCM_REG.token,
        data: {
          v: '1', kind, locKey, threadId: body.threadId, collapseId: body.collapseId,
          ah_f: body.ah.f, ah_k: '1', ah_n: body.ah.n, ah_c: body.ah.c,
        },
        android: { priority, ttl: '3600s', restricted_package_name: ANDROID },
      },
    });
  }
});

test('FCM data limit counts serialized UTF-8 bytes including field names and escaping', () => {
  const cfg = core.parseConfig(FCM_ENV);
  const body = pushBody(core.register(FCM_REG, cfg, NOW).handle);
  const data = () => JSON.parse(core.buildPush(body, cfg, NOW).body).message.data;
  body.ah.c = 'é"';
  body.ah.c += 'a'.repeat(4096 - Buffer.byteLength(JSON.stringify(data())));
  assert.equal(Buffer.byteLength(JSON.stringify(data())), 4096);
  body.ah.c += 'a';
  assert.throws(data, { status: 413, code: 'too_large' });
});

test('parseConfig turns literal \\n into newlines in the p8 key', () => {
  const cfg = core.parseConfig(makeEnv({ APNS_KEY_P8: 'line1\\nline2' }));
  assert.equal(cfg.apns.p8, 'line1\nline2');
});

test('parseConfig trusts two proxy hops unless TRUSTED_PROXY_HOPS says otherwise', () => {
  assert.equal(core.DEFAULT_TRUSTED_HOPS, 2);
  assert.equal(core.parseConfig(makeEnv()).trustedHops, 2);
  assert.equal(core.parseConfig(makeEnv({ TRUSTED_PROXY_HOPS: '3' })).trustedHops, 3);
  assert.equal(core.parseConfig(makeEnv({ TRUSTED_PROXY_HOPS: ' 0 ' })).trustedHops, 0);
  // Anything that is not a single digit falls back to the default instead of breaking the relay.
  for (const bad of ['', 'two', '-1', '9', '1.5', '10']) {
    assert.equal(core.parseConfig(makeEnv({ TRUSTED_PROXY_HOPS: bad })).trustedHops, 2, bad);
  }
});

test('handle round trip carries device token, env and expiry', () => {
  const cfg = core.parseConfig(makeEnv());
  const { handle, expiresAt } = registerOk(cfg);
  assert.ok(handle.startsWith('v1.'));
  assert.equal(expiresAt, NOW + core.HANDLE_LIFETIME_SECS);
  const p = core.decodeHandle(cfg.handleKey, handle);
  assert.equal(p.dt, TOKEN);
  assert.equal(p.e, 'prod');
  assert.equal(p.b, TOPIC);
  assert.equal(p.x, expiresAt);
});

test('two registrations of the same token produce different handles', () => {
  const cfg = core.parseConfig(makeEnv());
  assert.notEqual(registerOk(cfg).handle, registerOk(cfg).handle);
});

test('register validates token, env and bundle id', () => {
  const cfg = core.parseConfig(makeEnv());
  const bad = (body) =>
    assert.throws(
      () => core.register(body, cfg, NOW),
      (e) => e instanceof core.RelayError && e.status === 400,
    );
  bad({ deviceToken: 'zz', env: 'prod', bundleId: TOPIC });
  bad({ deviceToken: 'ab', env: 'prod', bundleId: TOPIC });
  bad({ deviceToken: TOKEN, env: 'staging', bundleId: TOPIC });
  bad({ deviceToken: TOKEN, env: 'prod', bundleId: 'com.other.app' });
  bad(null);
});

test('register normalizes device token formatting', () => {
  const cfg = core.parseConfig(makeEnv());
  const { handle } = core.register(
    { deviceToken: `<${'AB'.repeat(32)}>`, env: 'dev', bundleId: TOPIC },
    cfg,
    NOW,
  );
  assert.equal(core.decodeHandle(cfg.handleKey, handle).dt, 'ab'.repeat(32));
});

test('register without configuration reports not_configured', () => {
  const cfg = core.parseConfig({});
  assert.throws(
    () => core.register({ deviceToken: TOKEN, env: 'prod', bundleId: TOPIC }, cfg, NOW),
    (e) => e.status === 503,
  );
});

test('decodeHandle rejects tampering, wrong key and garbage', () => {
  const cfg = core.parseConfig(makeEnv());
  const { handle } = registerOk(cfg);
  const flipped = handle.slice(0, -2) + (handle.endsWith('AA') ? 'BB' : 'AA');
  for (const h of [flipped, 'v1.', 'v2.abc', 'nope', '', null, 'v1.' + 'A'.repeat(20)]) {
    assert.throws(
      () => core.decodeHandle(cfg.handleKey, h),
      (e) => e.status === 401,
    );
  }
  assert.throws(
    () => core.decodeHandle(crypto.randomBytes(32), handle),
    (e) => e.status === 401,
  );
});

test('buildPush produces an APNs request with a relay-composed alert', () => {
  const cfg = core.parseConfig(makeEnv());
  const { handle } = registerOk(cfg);
  const req = core.buildPush(pushBody(handle), cfg, NOW);
  assert.equal(req.env, 'prod');
  assert.equal(req.path, `/3/device/${TOKEN}`);
  assert.equal(req.headers['apns-topic'], TOPIC);
  assert.equal(req.headers['apns-push-type'], 'alert');
  assert.equal(req.headers['apns-priority'], '10');
  assert.equal(req.headers['apns-collapse-id'], 'req-1');
  assert.equal(req.headers['apns-expiration'], String(NOW + 3600));
  const body = JSON.parse(req.body);
  assert.deepEqual(body.aps.alert, { 'loc-key': 'PUSH_ASK' });
  assert.equal(body.aps['mutable-content'], 1);
  assert.equal(body.aps['thread-id'], 'mac-abc');
  assert.equal(body.aps.sound, 'default');
  assert.deepEqual(body.ah, { f: 'macid', k: 1, n: 'bm9uY2U', c: 'Y2lwaGVy' });
});

test('replace pushes are passive, silent and low priority', () => {
  const cfg = core.parseConfig(makeEnv());
  const { handle } = registerOk(cfg);
  const req = core.buildPush(pushBody(handle, { kind: 'replace', locKey: 'PUSH_RESOLVED' }), cfg, NOW);
  const body = JSON.parse(req.body);
  assert.equal(body.aps['interruption-level'], 'passive');
  assert.equal(body.aps.sound, undefined);
  assert.equal(req.headers['apns-priority'], '5');
  assert.equal(req.headers['apns-expiration'], String(NOW + 600));
});

test('buildPush drops unknown fields so a Mac cannot inject alert text', () => {
  const cfg = core.parseConfig(makeEnv());
  const { handle } = registerOk(cfg);
  const body = pushBody(handle, { alert: 'pwned', aps: { alert: 'pwned' } });
  body.ah.extra = 'x'.repeat(10);
  const req = core.buildPush(body, cfg, NOW);
  const parsed = JSON.parse(req.body);
  assert.deepEqual(Object.keys(parsed).sort(), ['ah', 'aps']);
  assert.equal(parsed.aps.alert['loc-key'], 'PUSH_ASK');
  assert.equal(parsed.ah.extra, undefined);
});

test('buildPush validation errors', () => {
  const cfg = core.parseConfig(makeEnv());
  const { handle } = registerOk(cfg);
  const bad = (extra, status = 400) =>
    assert.throws(
      () => core.buildPush(pushBody(handle, extra), cfg, NOW),
      (e) => e instanceof core.RelayError && e.status === status,
    );
  bad({ locKey: 'PUSH_EVIL' });
  bad({ kind: 'silent' });
  bad({ threadId: 'bad thread!' });
  bad({ threadId: 'x'.repeat(65) });
  bad({ collapseId: '' });
  bad({ collapseId: 'x'.repeat(65) });
  bad({ collapseId: 'has space' });
  bad({ ah: { f: 'x', k: 'one', n: 'n', c: 'c' } });
  bad({ ah: null });
  bad({ ah: { f: 'x', k: 1, n: 'n', c: 'c'.repeat(4000) } }, 413);
});

test('buildPush rejects expired, revoked and foreign-topic handles', () => {
  const env = makeEnv();
  const cfg = core.parseConfig(env);
  const { handle, expiresAt } = registerOk(cfg);
  assert.throws(
    () => core.buildPush(pushBody(handle), cfg, expiresAt + 1),
    (e) => e.status === 401,
  );

  const rid = core.decodeHandle(cfg.handleKey, handle).r;
  const revokedCfg = core.parseConfig({ ...env, REVOKED_RIDS: `other, ${rid}` });
  assert.throws(
    () => core.buildPush(pushBody(handle), revokedCfg, NOW),
    (e) => e.status === 401,
  );

  const otherTopic = core.parseConfig({ ...env, APNS_TOPIC: 'com.other.app' });
  assert.throws(
    () => core.buildPush(pushBody(handle), otherTopic, NOW),
    (e) => e.status === 401,
  );
});

test('buildPush without APNs configuration reports not_configured', () => {
  const env = makeEnv();
  const cfg = core.parseConfig(env);
  const { handle } = registerOk(cfg);
  const noApns = core.parseConfig({ ...env, APNS_KEY_P8: '' });
  assert.throws(
    () => core.buildPush(pushBody(handle), noApns, NOW),
    (e) => e.status === 503,
  );
});

test('rotating the handle key invalidates existing handles', () => {
  const env = makeEnv();
  const { handle } = registerOk(core.parseConfig(env));
  const rotated = core.parseConfig({ ...env, RELAY_HANDLE_KEY: crypto.randomBytes(32).toString('base64') });
  assert.throws(
    () => core.buildPush(pushBody(handle), rotated, NOW),
    (e) => e.status === 401,
  );
});

test('mapApnsResult', () => {
  assert.deepEqual(core.mapApnsResult({ status: 200, apnsId: 'id1' }), {
    status: 200,
    body: { ok: true, apnsId: 'id1' },
  });
  for (const reason of ['BadDeviceToken', 'Unregistered', 'DeviceTokenNotForTopic']) {
    assert.equal(core.mapApnsResult({ status: 400, reason }).status, 410);
  }
  assert.equal(core.mapApnsResult({ status: 410, reason: 'Unregistered' }).status, 410);
  assert.equal(core.mapApnsResult({ status: 413 }).status, 413);
  const other = core.mapApnsResult({ status: 403, reason: 'InvalidProviderToken' });
  assert.equal(other.status, 502);
  assert.deepEqual(other.body, { error: 'apns_error', status: 403, reason: 'InvalidProviderToken' });
});

test('JWT is ES256 with the key id, team id and a quantized iat', () => {
  const cfg = core.parseConfig(makeEnv());
  const sign = core.makeJwtSigner(cfg.apns);
  const now = 1_800_000_123;
  const token = sign(now);
  const [h, c, s] = token.split('.');
  assert.deepEqual(JSON.parse(Buffer.from(h, 'base64url')), { alg: 'ES256', kid: 'ABC123DEFG' });
  const claims = JSON.parse(Buffer.from(c, 'base64url'));
  assert.equal(claims.iss, 'TEAM123456');
  assert.equal(claims.iat, Math.floor(now / 1800) * 1800);
  const pub = crypto.createPublicKey(cfg.apns.p8);
  assert.ok(
    crypto.verify('sha256', Buffer.from(`${h}.${c}`), { key: pub, dsaEncoding: 'ieee-p1363' }, Buffer.from(s, 'base64url')),
  );
});

test('JWT is cached within a window and renewed in the next one', () => {
  const cfg = core.parseConfig(makeEnv());
  const sign = core.makeJwtSigner(cfg.apns);
  const base = Math.floor(1_800_000_000 / 1800) * 1800;
  const a = sign(base + 10);
  assert.equal(sign(base + 1700), a);
  assert.notEqual(sign(base + 1800), a);
});

test('ipBucketKey keeps IPv4 addresses and rejects everything that is not an IP literal', () => {
  assert.equal(core.ipBucketKey('203.0.113.9'), '203.0.113.9');
  for (const bad of ['', 'localhost', '203.0.113.9:443', '203.0.113', '1.2.3.4.5', '[::1]', 'unknown']) {
    assert.equal(core.ipBucketKey(bad), null, bad);
  }
  for (const notString of [undefined, null, 42, {}]) {
    assert.equal(core.ipBucketKey(notString), null);
  }
});

test('ipBucketKey collapses IPv6 addresses of one /64 into one bucket', () => {
  const a = core.ipBucketKey('2001:db8:1:2:aaaa:bbbb:cccc:dddd');
  assert.equal(a, 'v6:2001:db8:1:2');
  assert.equal(core.ipBucketKey('2001:DB8:1:2::1'), a);
  assert.equal(core.ipBucketKey('2001:db8:0001:0002:0:0:0:ffff'), a);
  assert.notEqual(core.ipBucketKey('2001:db8:1:3::1'), a);
  // Zero compression in every position.
  assert.equal(core.ipBucketKey('::1'), 'v6:0:0:0:0');
  assert.equal(core.ipBucketKey('::'), 'v6:0:0:0:0');
  assert.equal(core.ipBucketKey('2001:db8::'), 'v6:2001:db8:0:0');
  assert.equal(core.ipBucketKey('1:2:3:4:5:6:7::'), 'v6:1:2:3:4');
  assert.equal(core.ipBucketKey('fe80::1%en0'), 'v6:fe80:0:0:0');
  // Compression must not change which /64 an address belongs to.
  assert.equal(core.ipBucketKey('2001:db8:0:0:1::1'), 'v6:2001:db8:0:0');
});

test('ipBucketKey maps IPv4-mapped IPv6 addresses back to IPv4', () => {
  assert.equal(core.ipBucketKey('::ffff:203.0.113.9'), '203.0.113.9');
  assert.equal(core.ipBucketKey('::ffff:cb00:7109'), '203.0.113.9');
  assert.equal(core.ipBucketKey('0:0:0:0:0:ffff:1.2.3.4'), '1.2.3.4');
  // Other embedded-IPv4 forms are ordinary IPv6 addresses.
  assert.equal(core.ipBucketKey('64:ff9b::1.2.3.4'), 'v6:64:ff9b:0:0');
});

test('token buckets refill over time and evict old keys', () => {
  const b = new core.TokenBuckets({ capacity: 2, refillPerSec: 1, maxKeys: 2 });
  assert.equal(b.allow('a', 0), true);
  assert.equal(b.allow('a', 0), true);
  assert.equal(b.allow('a', 0), false);
  assert.equal(b.allow('a', 1000), true);
  b.allow('b', 0);
  b.allow('c', 0); // evicts the oldest key ('a')
  assert.equal(b.map.size, 2);
});
