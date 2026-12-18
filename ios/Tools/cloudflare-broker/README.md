# AskHuman Cloudflare Workers MQTT-over-WSS Broker

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/Naituw/AskHuman/tree/main/ios/Tools/cloudflare-broker)

A minimal, zero-runtime-dependency MQTT 3.1.1 over WSS (`/mqtt`) broker for AskHuman running on **Cloudflare Workers Free + SQLite Durable Objects (WebSocket Hibernation API)**.

## What it supports

- MQTT 3.1.1, clean session, QoS 0/1 (`CONNECT`, `CONNACK`, `PUBLISH`, `PUBACK`, `SUBSCRIBE`, `SUBACK`, `UNSUBSCRIBE`, `UNSUBACK`, `PINGREQ`, `PINGRESP`, `DISCONNECT`).
- Retained messages persisted in Durable Object SQLite (an empty retained payload clears the entry).
- QoS 1 retained Last Will & Testament (LWT): published on abrupt socket drop or keepalive timeout (`1.5x` keepalive via Durable Object Alarm); suppressed on clean `DISCONNECT`.
- Large messages up to 2 MiB (AskHuman's maximum envelope is 900,000 bytes).
- Strict `ah/<username>/#` namespace isolation built in (no separate ACL configuration required).
- Single-user secrets (`BROKER_USER` + `BROKER_PASS`, prompted automatically on one-click deploy) and optional multi-user `USERS` JSON secret (`{"alice":"...","bob":"..."}`) for sharing one deployment with friends.

## One-click deploy (recommended)

1. Click the **Deploy to Cloudflare** button above and sign in with Cloudflare and GitHub.
2. When prompted for secrets, set:
   - `BROKER_USER`: your broker username (letters and digits only, e.g. `ahuser1`).
   - `BROKER_PASS`: a strong password.
3. After deployment finishes, copy the generated `<name>.<subdomain>.workers.dev` host (without `https://`) into AskHuman with **TLS port `0`** and **WSS port `443`**.

> **Network note:** Best suited for overseas networks or environments with reliable international routing. Direct access to `*.workers.dev` from mainland China is generally unreachable.

### Sharing with multiple users (optional)

Add a `USERS` secret containing a JSON object of additional accounts (merged with `BROKER_USER` / `BROKER_PASS`):

```bash
npx wrangler secret put USERS
# Paste JSON such as: {"alice":"<strong-password-1>","bob":"<strong-password-2>"}
```

Each account is strictly isolated to `ah/<username>/#`.

## CLI deployment

Because `wrangler.jsonc` marks `BROKER_USER` and `BROKER_PASS` as required secrets, supply them during the first deploy (or set them with `wrangler secret put` before redeploying an existing Worker):

```bash
cd ios/Tools/cloudflare-broker
npm install
npx wrangler login
cat > .dev.vars <<'EOF'
BROKER_USER=<letters-and-digits-only>
BROKER_PASS=<strong-password>
EOF
npx wrangler deploy --secrets-file .dev.vars
rm -f .dev.vars
```

## Verification with `broker-probe`

### Local (`wrangler dev`)

```bash
cd ios/Tools/cloudflare-broker
npm install
npm test
npm run typecheck

cat > .dev.vars <<'EOF'
BROKER_USER=alice
BROKER_PASS=dev-pass-alice
USERS={"bob":"dev-pass-bob"}
EOF
npx wrangler dev --port 8787
```

In another terminal:

```bash
cd ios/Tools/broker-probe
AH_PROBE_PASSWORD='dev-pass-alice' AH_PROBE_PASSWORD2='dev-pass-bob' \
  node compat.cjs --host 127.0.0.1 --port 0 --ws-port 8787 --insecure-local \
  --user alice --user2 bob --slow --strict --markdown
```

### Live deployment

```bash
cd ios/Tools/broker-probe
AH_PROBE_PASSWORD='<password>' \
  node compat.cjs --host <your-worker>.workers.dev --port 0 --ws-port 443 \
  --user <BROKER_USER> --slow --strict --markdown
```
