---
name: relay-release
description: Publish a new version of the production AskHuman push relay (Tencent SCF function askhuman-relay), move its aliases, roll back, or change its reserved quota or per-instance concurrency, behind read-back gates that stop a release which would shrink the 16 concurrent slots. Use for any relay deployment or capacity-setting change.
---

# Relay release

Operational boundaries for `askhuman-relay` (Tencent SCF, `ap-hongkong` `rid=5`, namespace `default`, 128 MB memory):

## Hard safety rules
1. **No API keys**: Access the Tencent console only via the Owner's QR-logged-in browser tab. Even read-only API keys can read production `Environment`/`Variables` (APNs private key).
2. **No secret exposure**: Never print, log, store on `window`, or return `Environment`/`Variables` or raw `GetFunction` responses, and never call `GetFunctionAddress`.
3. **Fail closed**: Any unreadable value fails the gate. Never skip a failed gate or report release done before all gates pass.
4. **Manual writes only**: Publishing, moving aliases (`live` and `$DEFAULT`, single version, zero split), and changing quota/concurrency are done manually in the console. Scripts (`scripts/console-readback.js`, `scripts/probe.mjs`) are strictly read/probe only.
5. **Quota & concurrency**: Default capacity is 256 MB reserved quota × concurrency 8 = 16 slots (never set 128 MB quota — wedges in HTTP 432). Concurrency is copied from `$LATEST` at publish time and is immutable on published versions. Do not create temporary test functions without Owner approval (432s trigger real alarms).
6. **Rollback order**: Rolling back to a concurrency-1 version (v1/v2) must raise quota to 512 MB **before** moving aliases (4 slots); moving back to concurrency-8 moves aliases **first**, then restores quota to 256 MB.

## Release gate order
1. `cd relay && npm test && relay/scripts/build-zip.sh` on a clean commit.
2. Console `status` read-back via `scripts/console-readback.js` (note rollback version).
3. Ensure `$LATEST` concurrency is 8, upload zip, publish version N.
4. Gate 1 (`pre`, version N) → move `live` → `probe.mjs --url https://askhuman-relay.maipo.me` → move `$DEFAULT`.
5. Gate 2 (`post`, version N) → Gate 3 (`node .agents/skills/relay-release/scripts/probe.mjs`) → final `status` read-back.
