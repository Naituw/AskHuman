#!/usr/bin/env node
// Two-Daemon + local-broker end-to-end verification for Mac Multiplex (P7 Case 14).
// Spawns two completely isolated AskHuman daemons (Mac A & Mac B) against ios/Tools/local-broker
// with ASKHUMAN_NO_KEYCHAIN=1 and verifies:
//   1. Async invite -> join (stdin) -> matching 6-digit SAS -> approve -> mutual online sync
//   2. Secret redaction (invite code never leaks into status JSON or daemon.log)
//   3. Pause / Resume / Rename via CLI and reflection on both sides
//   4. Cross-Mac Away fan-out & Console v7 stream over live Unix socket IPC
//   5. Revoke propagation & clean teardown

import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "../..");
const defaultBin = fs.existsSync(path.join(repoRoot, "src-tauri/target/local-install/AskHuman"))
  ? path.join(repoRoot, "src-tauri/target/local-install/AskHuman")
  : path.join(repoRoot, ".askhuman-dev/bin/AskHuman");
const bin = process.env.ASKHUMAN_E2E_BIN || defaultBin;
const brokerScript = path.join(repoRoot, "ios/Tools/local-broker/broker.js");

if (!fs.existsSync(bin)) {
  throw new Error(`AskHuman binary not found at ${bin}; run ./scripts/install.sh first`);
}

function assert(cond, msg) {
  if (!cond) throw new Error(`Assertion failed: ${msg}`);
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

async function waitFor(label, fn, timeoutMs = 15_000, intervalMs = 200) {
  const deadline = Date.now() + timeoutMs;
  let lastErr = null;
  while (Date.now() < deadline) {
    try {
      const val = await fn();
      if (val) return val;
    } catch (e) {
      lastErr = e;
    }
    await sleep(intervalMs);
  }
  throw new Error(`Timed out waiting for ${label}${lastErr ? `: ${lastErr}` : ""}`);
}

function envFor(home) {
  const env = { ...process.env };
  for (const k of Object.keys(env)) {
    if (k.startsWith("ASKHUMAN_")) delete env[k];
  }
  env.ASKHUMAN_HOME = home;
  env.ASKHUMAN_NO_KEYCHAIN = "1";
  return env;
}

function runCli(home, args, input = undefined) {
  const res = spawnSync(bin, args, {
    cwd: home,
    env: envFor(home),
    input,
    encoding: "utf8",
    timeout: 20_000,
  });
  if (res.error) throw res.error;
  if (res.status !== 0) {
    throw new Error(
      `CLI failed (${args.join(" ")}): exit=${res.status}\nstdout=${res.stdout}\nstderr=${res.stderr}`,
    );
  }
  return res.stdout.trim();
}

function startBroker() {
  return new Promise((resolve, reject) => {
    const child = spawn(
      process.execPath,
      [brokerScript, "--port", "0", "--host", "127.0.0.1", "--user", "macuser:secret123"],
      { stdio: ["ignore", "pipe", "pipe"] },
    );
    let buf = "";
    let stderr = "";
    const timer = setTimeout(() => {
      child.kill("SIGTERM");
      reject(new Error(`local-broker did not become ready: ${stderr}`));
    }, 10_000);
    child.stdout.on("data", (chunk) => {
      buf += chunk.toString("utf8");
      const m = buf.match(/READY (\{[^\n]+\})/);
      if (m) {
        clearTimeout(timer);
        const { port } = JSON.parse(m[1]);
        resolve({ child, port });
      }
    });
    child.stderr.on("data", (c) => (stderr += c.toString("utf8")));
    child.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`local-broker exited early (${code}): ${stderr}`));
    });
  });
}

function connectV7(socketPath) {
  return new Promise((resolve, reject) => {
    const sock = net.createConnection(socketPath);
    let buf = "";
    const queue = [];
    const waiters = [];
    const pushLine = (line) => {
      if (!line.trim()) return;
      const msg = JSON.parse(line);
      if (waiters.length) waiters.shift()(msg);
      else queue.push(msg);
    };
    sock.on("data", (chunk) => {
      buf += chunk.toString("utf8");
      let nl;
      while ((nl = buf.indexOf("\n")) >= 0) {
        const line = buf.slice(0, nl);
        buf = buf.slice(nl + 1);
        pushLine(line);
      }
    });
    sock.on("error", reject);
    sock.on("connect", () => {
      const send = (obj) => sock.write(`${JSON.stringify(obj)}\n`);
      const next = (timeoutMs = 10_000) =>
        new Promise((res, rej) => {
          if (queue.length) return res(queue.shift());
          const t = setTimeout(() => rej(new Error("IPC v7 read timed out")), timeoutMs);
          waiters.push((m) => {
            clearTimeout(t);
            res(m);
          });
        });
      resolve({ sock, send, next, close: () => sock.destroy() });
    });
  });
}

async function main() {
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "askhuman-mx-e2e-"));
  const homeA = path.join(tmpRoot, "macA");
  const homeB = path.join(tmpRoot, "macB");
  fs.mkdirSync(homeA, { recursive: true });
  fs.mkdirSync(homeB, { recursive: true });

  const { child: broker, port } = await startBroker();
  console.log(`[e2e] local-broker ready on 127.0.0.1:${port}`);

  try {
    // Configure both isolated Macs to share the local broker account (zero phones!)
    for (const [label, home] of [
      ["Studio Mac A", homeA],
      ["Laptop Mac B", homeB],
    ]) {
      runCli(
        home,
        [
          "channel",
          "set",
          "ios",
          "--host",
          "127.0.0.1",
          "--port",
          String(port),
          "--ws-port",
          String(port),
          "--username",
          "macuser",
          "--password-stdin",
          "--mac-name",
          label,
        ],
        "secret123\n",
      );
      runCli(home, ["channel", "enable", "ios"]);
      // Plain TCP on loopback is opt-in via insecureLocal (never honored for non-loopback hosts).
      const cfgPath = path.join(home, "config.json");
      const cfg = JSON.parse(fs.readFileSync(cfgPath, "utf8"));
      cfg.channels.ios.insecureLocal = true;
      fs.writeFileSync(cfgPath, JSON.stringify(cfg, null, 2));
      runCli(home, ["daemon", "start"]);
    }

    // Wait for both daemons to connect to the local broker
    await waitFor("Mac A broker connected", () => {
      const s = JSON.parse(runCli(homeA, ["channel", "ios", "status", "--json"]));
      return s && s.connected ? s : null;
    });
    await waitFor("Mac B broker connected", () => {
      const s = JSON.parse(runCli(homeB, ["channel", "ios", "status", "--json"]));
      return s && s.connected ? s : null;
    });
    console.log("[e2e] both daemons connected to local-broker");

    // 1. Mac A creates a 24h invite
    const inviteJson = JSON.parse(runCli(homeA, ["channel", "ios", "mac", "invite", "--json"]));
    assert(inviteJson.code?.startsWith("ahmac1."), "invite code must start with ahmac1.");
    const statusJsonRaw = runCli(homeA, ["channel", "ios", "status", "--json"]);
    assert(!statusJsonRaw.includes(inviteJson.code), "invite secret must never appear in status --json");

    // 2. Mac B joins via stdin (never argv)
    const joinOut = runCli(homeB, ["channel", "ios", "mac", "join", "-"], `${inviteJson.code}\n`);
    const sasMatchB = joinOut.match(/(\d{3})\s+(\d{3})/);
    assert(sasMatchB, `expected 6-digit SAS in join output: ${joinOut}`);
    const sasB = sasMatchB[1] + sasMatchB[2];

    // 3. Wait for Mac A to observe the claim and verify identical 6-digit SAS
    const claim = await waitFor("Mac A pending claim", () => {
      const st = JSON.parse(runCli(homeA, ["channel", "ios", "mac", "status", "--json"]));
      const inv = (st.invites || []).find((i) => i.ticketId === inviteJson.ticketId);
      if (!inv || inv.stage !== "requested") return null;
      const entries = Object.entries(inv.claims || {});
      return entries.length ? { claimId: entries[0][0], info: entries[0][1] } : null;
    });
    assert(claim.info.sas === sasB, `SAS mismatch: A=${claim.info.sas} B=${sasB}`);
    console.log(`[e2e] SAS verified on both Macs (${sasB})`);

    // 4. Mac A approves -> both Macs become active & online!
    runCli(homeA, ["channel", "ios", "mac", "approve", claim.claimId]);

    const peerOnA = await waitFor("Mac A sees Mac B online", () => {
      const devs = JSON.parse(runCli(homeA, ["channel", "ios", "devices", "--json"]));
      return devs.find((d) => d.type === "mac" && d.state === "active" && d.online);
    });
    const peerOnB = await waitFor("Mac B sees Mac A online", () => {
      const devs = JSON.parse(runCli(homeB, ["channel", "ios", "devices", "--json"]));
      return devs.find((d) => d.type === "mac" && d.state === "active" && d.online);
    });
    console.log(`[e2e] paired & online: A sees ${peerOnA.name} (${peerOnA.hostId}), B sees ${peerOnB.name} (${peerOnB.hostId})`);

    // 5. Pause / Resume / Rename via CLI
    runCli(homeA, ["channel", "ios", "mac", "pause", peerOnA.hostId]);
    let devsA = JSON.parse(runCli(homeA, ["channel", "ios", "devices", "--json"]));
    assert(devsA.find((d) => d.hostId === peerOnA.hostId)?.receivePaused === true, "pause should set receivePaused=true");
    runCli(homeA, ["channel", "ios", "mac", "resume", peerOnA.hostId]);
    devsA = JSON.parse(runCli(homeA, ["channel", "ios", "devices", "--json"]));
    assert(devsA.find((d) => d.hostId === peerOnA.hostId)?.receivePaused === false, "resume should set receivePaused=false");
    runCli(homeA, ["channel", "ios", "mac", "rename", peerOnA.hostId, "Work Laptop"]);
    devsA = JSON.parse(runCli(homeA, ["channel", "ios", "devices", "--json"]));
    assert(devsA.find((d) => d.hostId === peerOnA.hostId)?.alias === "Work Laptop", "rename should persist alias");
    console.log("[e2e] pause / resume / rename verified");

    // 6. IPC v7 ConsoleSubscribeV7 + Cross-Mac TargetAway fan-out from Mac B -> Mac A!
    const v7 = await connectV7(path.join(homeB, "daemon.sock"));
    try {
      v7.send({ type: "desktopHello", protocol_version: 7 });
      const ack = await v7.next();
      assert(ack.type === "helloAck" && ack.protocolVersion === 7, `unexpected helloAck: ${JSON.stringify(ack)}`);

      v7.send({ type: "desktopV7", op: "consoleSubscribeV7" });
      const snap = await v7.next();
      assert(snap.type === "desktopV7" && snap.event === "consoleState", `expected consoleState: ${JSON.stringify(snap)}`);
      assert(
        snap.hosts.some((h) => h.hostId === peerOnB.hostId && h.online),
        "consoleState on Mac B should report Mac A online",
      );

      // Turn on Away across AllOnline from Mac B -> Mac A should enter Away mode!
      v7.send({
        type: "desktopV7",
        op: "targetAway",
        scope: { kind: "allOnline" },
        opId: "e2e-away-1",
        operation: { op: "start", note: "e2e" },
      });
      let awayRes;
      for (let i = 0; i < 10; i++) {
        const ev = await v7.next();
        if (ev.type === "desktopV7" && ev.event === "targetAwayResult" && ev.opId === "e2e-away-1") {
          awayRes = ev;
          break;
        }
      }
      assert(awayRes?.resultsByHost?.local?.status === "applied", `local away failed: ${JSON.stringify(awayRes)}`);
      assert(
        awayRes?.resultsByHost?.[peerOnB.hostId]?.status === "applied",
        `remote away on Mac A failed: ${JSON.stringify(awayRes)}`,
      );
      console.log("[e2e] IPC v7 ConsoleSubscribeV7 & cross-Mac TargetAway fan-out verified");
    } finally {
      v7.close();
    }

    // 7. Revoke on Mac A -> propagates unpair to Mac B
    runCli(homeA, ["channel", "ios", "revoke", "Work Laptop"]);
    await waitFor("Mac B observes unpair", () => {
      const devs = JSON.parse(runCli(homeB, ["channel", "ios", "devices", "--json"]));
      return devs.filter((d) => d.type === "mac").length === 0;
    });
    console.log("[e2e] revoke & encrypted unpair propagation verified");

    // 8. Verify invite secret never reached daemon logs
    for (const home of [homeA, homeB]) {
      const logPath = path.join(home, "daemon.log");
      if (fs.existsSync(logPath)) {
        const text = fs.readFileSync(logPath, "utf8");
        assert(!text.includes(inviteJson.code), `invite secret leaked in ${logPath}`);
      }
    }
    console.log("[e2e] PASS: all Two-Daemon + local-broker Mac Multiplex checks succeeded!");
  } catch (err) {
    for (const [label, home] of [
      ["Mac A", homeA],
      ["Mac B", homeB],
    ]) {
      try {
        console.error(`[e2e diag] ${label} status:`, runCli(home, ["channel", "ios", "status", "--json"]));
      } catch (e) {
        console.error(`[e2e diag] ${label} status err:`, e.message);
      }
      const logPath = path.join(home, "daemon.log");
      if (fs.existsSync(logPath)) {
        console.error(`[e2e diag] ${label} daemon.log:\n${fs.readFileSync(logPath, "utf8").slice(-2000)}`);
      }
    }
    throw err;
  } finally {
    for (const home of [homeA, homeB]) {
      try {
        spawnSync(bin, ["daemon", "stop", "--force"], { env: envFor(home), timeout: 5_000 });
      } catch {
        /* best effort */
      }
    }
    broker.kill("SIGTERM");
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(`[e2e] FAIL: ${err.stack || err}`);
  process.exit(1);
});
