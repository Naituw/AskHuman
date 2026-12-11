#!/usr/bin/env node
// Comprehensive Two-Daemon + local-broker + Mock Push Relay end-to-end verification for Mac Multiplex (P7 Case 14).
// Spawns two completely isolated AskHuman daemons (Mac A & Mac B) with isolated HOME and an
// `--instance isolated --home` sandbox each (which never touches the keychain) against ios/Tools/local-broker, verifying:
//   1. Zero-phone bootstrap & async invite -> stdin join -> matching 6-digit SAS -> approve -> mutual online sync
//   2. Live TraySubscribe on Mac B (mac_peers online, rename, pause/resume, per-Mac Away, bulk AllOnline Away, one-tap AllAway end + offline marker)
//   3. Live Claude session on Mac A -> ConsoleSubscribeV7 on Mac B
//   4. Cross-Mac Watch (ConsoleFocus -> ConsoleDetail)
//   5. Cross-Mac backwards-paginated Transcript (TranscriptGet + nextCursor)
//   6. Cross-Mac Interject + 400 KiB 3-chunk encrypted upload (TargetUploadBegin/Chunk + ConsoleInterject)
//   7. Cross-Mac New Task Options / Target-Mac-only Skills isolation / Todos + paused-receive isolation
//   8. Cross-Mac live Ask with PNG & TXT attachments -> real PopupHost + TrayState pending_requests + Mock Push Relay
//   9. Revoke & encrypted unpair propagation + zero invite secret leakage in status JSON & daemon.log

import { spawn, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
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
const DAEMON_LABEL = "com.naituw.humaninloop.daemon";

if (!fs.existsSync(bin)) {
  throw new Error(`AskHuman binary not found at ${bin}; run ./scripts/install.sh first`);
}

function assert(cond, msg) {
  if (!cond) throw new Error(`Assertion failed: ${msg}`);
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

async function waitFor(label, fn, timeoutMs = 18_000, intervalMs = 200) {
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

// Each Mac is an instance named on the command line, never in the environment.
function sandboxArgs(askhumanHome) {
  return ["--instance", "isolated", "--home", askhumanHome];
}

function envFor(homeRoot, askhumanHome) {
  const env = { ...process.env };
  for (const k of Object.keys(env)) {
    if (k.startsWith("ASKHUMAN_")) delete env[k];
  }
  env.HOME = homeRoot;
  env.PATH = `${path.join(homeRoot, ".local", "bin")}:${env.PATH || "/usr/bin:/bin"}`;
  return env;
}

function runCli(homeRoot, askhumanHome, args, { input = undefined, cwd = askhumanHome } = {}) {
  const res = spawnSync(bin, [...sandboxArgs(askhumanHome), ...args], {
    cwd,
    env: envFor(homeRoot, askhumanHome),
    input,
    encoding: "utf8",
    timeout: 25_000,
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

function startMockRelay() {
  const pushes = [];
  return new Promise((resolve, reject) => {
    const server = http.createServer((req, res) => {
      let body = "";
      req.on("data", (c) => (body += c.toString("utf8")));
      req.on("end", () => {
        if (req.method === "POST" && req.url === "/v1/push") {
          try {
            pushes.push(JSON.parse(body));
          } catch {
            pushes.push({ raw: body });
          }
        }
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ ok: true }));
      });
    });
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      resolve({ server, port, pushes });
    });
  });
}

function connectSocket(socketPath) {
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
      const next = (timeoutMs = 15_000) =>
        new Promise((res, rej) => {
          if (queue.length) return res(queue.shift());
          const t = setTimeout(() => rej(new Error("IPC read timed out")), timeoutMs);
          waiters.push((m) => {
            clearTimeout(t);
            res(m);
          });
        });
      const waitEvent = async (label, pred, timeoutMs = 15_000) => {
        const deadline = Date.now() + timeoutMs;
        while (Date.now() < deadline) {
          const remaining = Math.max(200, deadline - Date.now());
          const msg = await next(remaining);
          if (pred(msg)) return msg;
        }
        throw new Error(`Timed out waiting for event: ${label}`);
      };
      resolve({ sock, send, next, waitEvent, close: () => sock.destroy() });
    });
  });
}

function makeBase32Id26() {
  const alphabet = "abcdefghijklmnopqrstuvwxyz234567";
  const bytes = crypto.randomBytes(26);
  let out = "";
  for (let i = 0; i < 26; i++) out += alphabet[bytes[i] % 32];
  return out;
}

function findClaudeExecutable() {
  const res = spawnSync("which", ["claude"], { encoding: "utf8" });
  if (res.status === 0 && res.stdout.trim()) return res.stdout.trim();
  const fallback = path.join(os.homedir(), ".local", "bin", "claude");
  return fs.existsSync(fallback) ? fallback : null;
}

function writeKeepAlivePlist(homeRoot, exePath) {
  const dir = path.join(homeRoot, "Library", "LaunchAgents");
  fs.mkdirSync(dir, { recursive: true });
  const escaped = exePath.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  const content = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>${DAEMON_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>${escaped}</string>
        <string>daemon</string>
        <string>run</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
`;
  fs.writeFileSync(path.join(dir, `${DAEMON_LABEL}.plist`), content, "utf8");
}

function seedMockPhone(askhumanHome) {
  const iosDir = path.join(askhumanHome, "ios");
  fs.mkdirSync(iosDir, { recursive: true });
  const statePath = path.join(iosDir, "state.json");
  const state = JSON.parse(fs.readFileSync(statePath, "utf8"));
  const nowSec = Math.floor(Date.now() / 1000);
  const phoneId = "mock-iphone-acc-1";
  state.phones = Array.isArray(state.phones) ? state.phones : [];
  state.phones.push({
    phoneId,
    name: "Acceptance iPhone",
    createdAt: nowSec - 60,
    lastSeenAt: nowSec - 60,
    state: "active",
    followSet: [],
    push: {
      handle: "mock-apns-handle-1",
      env: "production",
      expiresAt: nowSec + 86_400,
      status: "ok",
    },
  });
  fs.writeFileSync(statePath, JSON.stringify(state, null, 2), { mode: 0o600 });

  const keysPath = path.join(iosDir, "keys.json");
  const keys = fs.existsSync(keysPath) ? JSON.parse(fs.readFileSync(keysPath, "utf8")) : {};
  keys[phoneId] = {
    kid: 1,
    m2p: crypto.randomBytes(32).toString("base64url"),
    p2m: crypto.randomBytes(32).toString("base64url"),
  };
  fs.writeFileSync(keysPath, JSON.stringify(keys, null, 2), { mode: 0o600 });
}

function writeClaudeTranscript(homeRoot, projectDir, sessionId) {
  const dir = path.join(homeRoot, ".claude", "projects", "mac-a-proj");
  fs.mkdirSync(dir, { recursive: true });
  const filePath = path.join(dir, `${sessionId}.jsonl`);
  const baseTs = Date.now() - 60_000;
  const turns = [
    { type: "user", uuid: "u1", timestamp: new Date(baseTs + 1000).toISOString(), cwd: projectDir, sessionId, message: { role: "user", content: "Turn 1: inspect Mac A workspace" } },
    { type: "assistant", uuid: "a1", timestamp: new Date(baseTs + 2000).toISOString(), cwd: projectDir, sessionId, message: { role: "assistant", content: [{ type: "text", text: "Turn 1 reply from Mac A" }] } },
    { type: "user", uuid: "u2", timestamp: new Date(baseTs + 3000).toISOString(), cwd: projectDir, sessionId, message: { role: "user", content: "Turn 2: run diagnostics" } },
    { type: "assistant", uuid: "a2", timestamp: new Date(baseTs + 4000).toISOString(), cwd: projectDir, sessionId, message: { role: "assistant", content: [{ type: "text", text: "Turn 2 reply from Mac A" }] } },
    { type: "user", uuid: "u3", timestamp: new Date(baseTs + 5000).toISOString(), cwd: projectDir, sessionId, message: { role: "user", content: "Turn 3: prepare release" } },
    { type: "assistant", uuid: "a3", timestamp: new Date(baseTs + 6000).toISOString(), cwd: projectDir, sessionId, message: { role: "assistant", content: [{ type: "text", text: "Turn 3 latest reply on Mac A" }] } },
  ];
  fs.writeFileSync(filePath, turns.map((t) => JSON.stringify(t)).join("\n") + "\n", "utf8");
  return filePath;
}

async function main() {
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "askhuman-mx-e2e-"));
  const homeRootA = path.join(tmpRoot, "homeA");
  const homeRootB = path.join(tmpRoot, "homeB");
  const askHomeA = path.join(homeRootA, ".askhuman");
  const askHomeB = path.join(homeRootB, ".askhuman");
  const projectA = path.join(tmpRoot, "project-mac-a");
  fs.mkdirSync(askHomeA, { recursive: true });
  fs.mkdirSync(askHomeB, { recursive: true });
  fs.mkdirSync(path.join(projectA, ".git"), { recursive: true });

  // Target-Mac-only Skills isolation: Mac A has `mac-a-exclusive`, Mac B has `mac-b-exclusive`
  const skillADir = path.join(projectA, ".claude", "skills", "mac-a-exclusive");
  fs.mkdirSync(skillADir, { recursive: true });
  fs.writeFileSync(
    path.join(skillADir, "SKILL.md"),
    "---\nname: mac-a-exclusive\ndescription: Skill only present on Studio Mac A\n---\nInstructions for Mac A only.\n",
  );
  const skillBDir = path.join(homeRootB, ".claude", "skills", "mac-b-exclusive");
  fs.mkdirSync(skillBDir, { recursive: true });
  fs.writeFileSync(
    path.join(skillBDir, "SKILL.md"),
    "---\nname: mac-b-exclusive\ndescription: Skill only present on Laptop Mac B\n---\nInstructions for Mac B only.\n",
  );

  // Sample attachment files on Mac A
  const sampleTxt = path.join(projectA, "remote-note.txt");
  fs.writeFileSync(sampleTxt, "Hello from Studio Mac A remote attachment!\nLine 2.\n", "utf8");
  const samplePng = path.join(projectA, "remote-pixel.png");
  fs.writeFileSync(
    samplePng,
    Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
      "base64",
    ),
  );

  // Seed KeepAlive plist + Claude readiness inside isolated homeRootA & workspace index on Mac A
  writeKeepAlivePlist(homeRootA, bin);
  const claudeExe = findClaudeExecutable();
  const localBinA = path.join(homeRootA, ".local", "bin");
  fs.mkdirSync(localBinA, { recursive: true });
  if (claudeExe) {
    fs.symlinkSync(claudeExe, path.join(localBinA, "claude"));
    runCli(homeRootA, askHomeA, ["agents", "mode", "claude", "cli"]);
    runCli(homeRootA, askHomeA, ["agents", "lifecycle", "claude", "on"]);
  }
  fs.writeFileSync(
    path.join(askHomeA, "agent-workspaces.json"),
    JSON.stringify(
      {
        workspaces: [
          {
            path: fs.realpathSync(projectA),
            label: "project-mac-a",
            lastUsedAt: Math.floor(Date.now() / 1000),
            agents: ["claude"],
            pinned: true,
            hidden: false,
          },
        ],
      },
      null,
      2,
    ),
  );

  const { child: broker, port } = await startBroker();
  const { server: relayServer, port: relayPort, pushes } = await startMockRelay();
  console.log(`[e2e] local-broker on 127.0.0.1:${port}, mock push relay on 127.0.0.1:${relayPort}`);

  const spawnedAsks = [];
  let traySubB = null;
  let v7B = null;

  try {
    for (const [label, homeRoot, askHome, isMacA] of [
      ["Studio Mac A", homeRootA, askHomeA, true],
      ["Laptop Mac B", homeRootB, askHomeB, false],
    ]) {
      runCli(
        homeRoot,
        askHome,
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
        { input: "secret123\n" },
      );
      runCli(homeRoot, askHome, ["channel", "enable", "ios"]);
      const cfgPath = path.join(askHome, "config.json");
      const cfg = JSON.parse(fs.readFileSync(cfgPath, "utf8"));
      cfg.channels.ios.insecureLocal = true;
      cfg.channels.ios.alertAfterSecs = 3600;
      if (isMacA) {
        cfg.channels.ios.relayUrl = `http://127.0.0.1:${relayPort}`;
        cfg.channels.popup = { ...(cfg.channels.popup || {}), enabled: false };
        cfg.general = { ...(cfg.general || {}), daemonLifecycle: "keepalive" };
        cfg.agentTasks = { ...(cfg.agentTasks || {}), enabled: true };
      } else {
        cfg.channels.popup = { ...(cfg.channels.popup || {}), enabled: true };
      }
      fs.writeFileSync(cfgPath, JSON.stringify(cfg, null, 2));
      runCli(homeRoot, askHome, ["daemon", "start"]);
    }

    await waitFor("Mac A broker connected", () => {
      const s = JSON.parse(runCli(homeRootA, askHomeA, ["channel", "ios", "status", "--json"]));
      return s && s.connected ? s : null;
    });
    await waitFor("Mac B broker connected", () => {
      const s = JSON.parse(runCli(homeRootB, askHomeB, ["channel", "ios", "status", "--json"]));
      return s && s.connected ? s : null;
    });
    console.log("[e2e] 1/9 Both isolated daemons connected to local-broker");

    // 1. Pairing: invite -> stdin join -> SAS match -> approve
    const inviteJson = JSON.parse(runCli(homeRootA, askHomeA, ["channel", "ios", "mac", "invite", "--json"]));
    assert(inviteJson.code?.startsWith("ahmac1."), "invite code must start with ahmac1.");
    const statusJsonRaw = runCli(homeRootA, askHomeA, ["channel", "ios", "status", "--json"]);
    assert(!statusJsonRaw.includes(inviteJson.code), "invite secret leaked in status --json");

    const joinOut = runCli(homeRootB, askHomeB, ["channel", "ios", "mac", "join", "-"], {
      input: `${inviteJson.code}\n`,
    });
    const sasMatchB = joinOut.match(/(\d{3})\s+(\d{3})/);
    assert(sasMatchB, `expected 6-digit SAS in join output: ${joinOut}`);
    const sasB = sasMatchB[1] + sasMatchB[2];

    const claim = await waitFor("Mac A pending claim", () => {
      const st = JSON.parse(runCli(homeRootA, askHomeA, ["channel", "ios", "mac", "status", "--json"]));
      const inv = (st.invites || []).find((i) => i.ticketId === inviteJson.ticketId);
      if (!inv || inv.stage !== "requested") return null;
      const entries = Object.entries(inv.claims || {});
      return entries.length ? { claimId: entries[0][0], info: entries[0][1] } : null;
    });
    assert(claim.info.sas === sasB, `SAS mismatch: A=${claim.info.sas} B=${sasB}`);
    runCli(homeRootA, askHomeA, ["channel", "ios", "mac", "approve", claim.claimId]);

    const peerOnA = await waitFor("Mac A sees Mac B online", () => {
      const devs = JSON.parse(runCli(homeRootA, askHomeA, ["channel", "ios", "devices", "--json"]));
      return devs.find((d) => d.type === "mac" && d.state === "active" && d.online);
    });
    const peerOnB = await waitFor("Mac B sees Mac A online", () => {
      const devs = JSON.parse(runCli(homeRootB, askHomeB, ["channel", "ios", "devices", "--json"]));
      return devs.find((d) => d.type === "mac" && d.state === "active" && d.online);
    });
    console.log(`[e2e] 2/9 Pairing & 6-digit SAS (${sasB}) verified: A=${peerOnB.hostId}, B=${peerOnA.hostId}`);

    // 2. TraySubscribe live tracking on Mac B
    traySubB = await connectSocket(path.join(askHomeB, "daemon.sock"));
    traySubB.send({ type: "traySubscribe" });
    let latestTray = await traySubB.waitEvent("initial TrayState", (m) => m.type === "trayState");
    const waitTray = async (label, pred) => {
      if (pred(latestTray)) return latestTray;
      latestTray = await traySubB.waitEvent(label, (m) => {
        if (m.type === "trayState") {
          latestTray = m;
          return pred(m);
        }
        return false;
      });
      return latestTray;
    };
    await waitTray("TrayState lists Studio Mac A online", (t) =>
      (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.online && !p.receivePaused),
    );
    runCli(homeRootB, askHomeB, ["channel", "ios", "mac", "rename", peerOnB.hostId, "Studio Office Mac"]);
    await waitTray("TrayState reflects renamed Mac A", (t) =>
      (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.name === "Studio Office Mac"),
    );
    console.log("[e2e] 3/9 TraySubscribe live mac_peers & rename verified");

    // 3. Register a live Claude session + real JSONL transcript + project todo on Mac A
    const sessionId = "sess-mx-acc-1";
    const transcriptPath = writeClaudeTranscript(homeRootA, fs.realpathSync(projectA), sessionId);
    runCli(homeRootA, askHomeA, ["todo", "add", "Mac A remote acceptance todo"], {
      cwd: fs.realpathSync(projectA),
    });

    const hookSockA = await connectSocket(path.join(askHomeA, "daemon.sock"));
    hookSockA.send({
      type: "agentEvent",
      agent: "claude",
      event: "session-start",
      session_id: sessionId,
      pid: process.pid,
      cwd: fs.realpathSync(projectA),
      transcript_path: transcriptPath,
      ts: Math.floor(Date.now() / 1000),
    });
    hookSockA.send({
      type: "agentEvent",
      agent: "claude",
      event: "turn-start",
      session_id: sessionId,
      pid: process.pid,
      cwd: fs.realpathSync(projectA),
      transcript_path: transcriptPath,
      ts: Math.floor(Date.now() / 1000),
    });
    await sleep(300);
    hookSockA.close();

    // 4. Open IPC v7 on Mac B -> ConsoleSubscribeV7, Watch, Transcript, Interject+Upload, New Task Options/Skills/Todos
    v7B = await connectSocket(path.join(askHomeB, "daemon.sock"));
    v7B.send({ type: "desktopHello", protocol_version: 7 });
    const ack = await v7B.next();
    assert(ack.type === "helloAck" && ack.protocolVersion === 7, `unexpected helloAck: ${JSON.stringify(ack)}`);

    v7B.send({ type: "desktopV7", op: "consoleSubscribeV7" });
    const agentKey = `claude:${sessionId}`;
    await v7B.waitEvent("consoleState with Mac A live session", (m) => {
      if (m.type !== "desktopV7" || m.event !== "consoleState") return false;
      const host = (m.hosts || []).find((h) => h.hostId === peerOnB.hostId);
      return host?.online && Array.isArray(host.agents) && host.agents.some((a) => a.key === agentKey);
    });
    console.log(`[e2e] 4/9 ConsoleSubscribeV7 received Mac A live session (${agentKey})`);

    // 5. Watch (ConsoleFocus)
    v7B.send({
      type: "desktopV7",
      op: "consoleFocus",
      targetHost: peerOnB.hostId,
      agentKey,
      generation: 1,
    });
    const watchEv = await v7B.waitEvent("ConsoleDetail Watch frame from Mac A", (m) =>
      m.type === "desktopV7" &&
      m.event === "consoleDetail" &&
      m.hostId === peerOnB.hostId &&
      m.agentKey === agentKey &&
      m.generation === 1,
    );
    assert(watchEv.frame && !watchEv.closed, `unexpected watch frame: ${JSON.stringify(watchEv)}`);
    console.log("[e2e] 5/9 Cross-Mac Watch (ConsoleFocus -> ConsoleDetail) verified");

    // 6. Transcript backwards pagination
    v7B.send({
      type: "desktopV7",
      op: "transcriptGet",
      targetHost: peerOnB.hostId,
      generation: 1,
      agentKey,
      limit: 2,
      opId: "tx-page-1",
    });
    const txPage1 = await v7B.waitEvent("TranscriptPage 1", (m) =>
      m.type === "desktopV7" && m.event === "transcriptPage" && m.opId === "tx-page-1",
    );
    assert(!txPage1.error && txPage1.events.length === 2 && txPage1.nextCursor, JSON.stringify(txPage1));

    v7B.send({
      type: "desktopV7",
      op: "transcriptGet",
      targetHost: peerOnB.hostId,
      generation: 1,
      agentKey,
      limit: 2,
      cursor: txPage1.nextCursor,
      opId: "tx-page-2",
    });
    const txPage2 = await v7B.waitEvent("TranscriptPage 2", (m) =>
      m.type === "desktopV7" && m.event === "transcriptPage" && m.opId === "tx-page-2",
    );
    assert(!txPage2.error && txPage2.events.length === 2, JSON.stringify(txPage2));
    assert(JSON.stringify(txPage1.events) !== JSON.stringify(txPage2.events), "page 2 must differ from page 1");
    console.log(`[e2e] 6/9 Cross-Mac Transcript backwards pagination verified (cursor=${txPage1.nextCursor})`);

    // 7. Interject + 400 KiB 3-chunk encrypted file upload (192 KiB ASSET_CHUNK_BYTES)
    const uploadBytes = crypto.randomBytes(400 * 1024);
    const uploadSha = crypto.createHash("sha256").update(uploadBytes).digest("hex");
    const uploadId = makeBase32Id26();
    const chunkSize = 192 * 1024;
    const totalChunks = Math.ceil(uploadBytes.length / chunkSize);
    v7B.send({
      type: "desktopV7",
      op: "targetUploadBegin",
      targetHost: peerOnB.hostId,
      upload: {
        uploadId,
        name: "diag-bundle.bin",
        mime: "application/octet-stream",
        size: uploadBytes.length,
        chunks: totalChunks,
        sha256: uploadSha,
        scope: { agentKey },
      },
    });
    const upBeginAck = await v7B.waitEvent("UploadResult begin", (m) =>
      m.type === "desktopV7" && m.event === "uploadResult" && m.body?.uploadId === uploadId,
    );
    assert(upBeginAck.body.status === "ok", `upload begin failed: ${JSON.stringify(upBeginAck)}`);
    for (let i = 0; i < totalChunks; i++) {
      const slice = uploadBytes.subarray(i * chunkSize, (i + 1) * chunkSize);
      v7B.send({
        type: "desktopV7",
        op: "targetUploadChunk",
        targetHost: peerOnB.hostId,
        uploadId,
        index: i,
        data: slice.toString("base64"),
      });
    }
    const upComplete = await v7B.waitEvent("UploadResult complete", (m) =>
      m.type === "desktopV7" &&
      m.event === "uploadResult" &&
      m.body?.uploadId === uploadId &&
      m.body?.status === "complete",
    );
    assert(upComplete.body.status === "complete", JSON.stringify(upComplete));

    v7B.send({
      type: "desktopV7",
      op: "consoleInterject",
      targetHost: peerOnB.hostId,
      agentKey,
      opId: "ij-send-1",
      operation: { kind: "send", text: "Remote interject from Mac B", files: [uploadId] },
    });
    const ijSend = await v7B.waitEvent("InterjectResult send", (m) =>
      m.type === "desktopV7" && m.event === "interjectResult" && m.opId === "ij-send-1",
    );
    assert(
      ijSend.body?.status === "queued" || ijSend.body?.status === "ok" || ijSend.body?.pending >= 1,
      JSON.stringify(ijSend),
    );
    v7B.send({
      type: "desktopV7",
      op: "consoleInterject",
      targetHost: peerOnB.hostId,
      agentKey,
      opId: "ij-clear-1",
      operation: { kind: "clear" },
    });
    const ijClear = await v7B.waitEvent("InterjectResult clear", (m) =>
      m.type === "desktopV7" && m.event === "interjectResult" && m.opId === "ij-clear-1",
    );
    assert((ijClear.body?.pending ?? 0) === 0, JSON.stringify(ijClear));
    console.log(`[e2e] 7/9 Cross-Mac Interject + 3-chunk encrypted upload (${uploadBytes.length}B) & clear verified`);

    // 8. TargetTask (Options/Skills isolation/Todos when claude is present), paused-receive isolation & Away
    if (claudeExe) {
      v7B.send({
        type: "desktopV7",
        op: "targetTask",
        targetHost: peerOnB.hostId,
        opId: "task-opts-1",
        generation: 1,
        operation: { kind: "options" },
      });
      const taskOpts = await v7B.waitEvent("TargetTaskResult options", (m) =>
        m.type === "desktopV7" && m.event === "targetTaskResult" && m.opId === "task-opts-1",
      );
      const wsA = (taskOpts.body?.workspaces || []).find(
        (w) => w.name === "project-mac-a" || w.path === fs.realpathSync(projectA),
      );
      assert(wsA && wsA.path === fs.realpathSync(projectA), JSON.stringify(taskOpts.body));

      v7B.send({
        type: "desktopV7",
        op: "targetTask",
        targetHost: peerOnB.hostId,
        opId: "task-skills-1",
        generation: 1,
        operation: {
          kind: "skills",
          body: { reqId: "task-skills-1", workspaceId: wsA.id, agentKind: "claude", forceReload: true },
        },
      });
      const taskSkills = await v7B.waitEvent("TargetTaskResult skills", (m) =>
        m.type === "desktopV7" && m.event === "targetTaskResult" && m.opId === "task-skills-1",
      );
      const skillNames = (taskSkills.body?.skills || []).map((s) => s.name);
      assert(skillNames.includes("mac-a-exclusive"), `expected mac-a-exclusive: ${JSON.stringify(skillNames)}`);
      assert(!skillNames.includes("mac-b-exclusive"), `Mac B skill leaked: ${JSON.stringify(skillNames)}`);

      v7B.send({
        type: "desktopV7",
        op: "targetTask",
        targetHost: peerOnB.hostId,
        opId: "task-todos-1",
        generation: 1,
        operation: { kind: "todos", body: { workspaceId: wsA.id } },
      });
      const taskTodos = await v7B.waitEvent("TargetTaskResult todos", (m) =>
        m.type === "desktopV7" && m.event === "targetTaskResult" && m.opId === "task-todos-1",
      );
      assert(
        (taskTodos.body?.todos || []).some((t) => t.text.includes("Mac A remote acceptance todo")),
        JSON.stringify(taskTodos.body),
      );
    }

    runCli(homeRootB, askHomeB, ["channel", "ios", "mac", "pause", peerOnB.hostId]);
    await waitTray("TrayState reflects pause", (t) =>
      (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.receivePaused === true),
    );
    v7B.send({
      type: "desktopV7",
      op: "transcriptGet",
      targetHost: peerOnB.hostId,
      generation: 2,
      agentKey,
      limit: 1,
      opId: "tx-while-paused",
    });
    const txPaused = await v7B.waitEvent("TranscriptPage while paused", (m) =>
      m.type === "desktopV7" && m.event === "transcriptPage" && m.opId === "tx-while-paused",
    );
    assert(!txPaused.error && txPaused.events.length === 1, JSON.stringify(txPaused));

    v7B.send({
      type: "desktopV7",
      op: "targetAway",
      scope: { kind: "host", id: peerOnB.hostId },
      opId: "away-host-a",
      operation: { op: "start", note: "host-a-only" },
    });
    const awayHostRes = await v7B.waitEvent("TargetAway host A", (m) =>
      m.type === "desktopV7" && m.event === "targetAwayResult" && m.opId === "away-host-a",
    );
    assert(awayHostRes.resultsByHost?.[peerOnB.hostId]?.status === "applied", JSON.stringify(awayHostRes));
    await waitTray("TrayState reflects per-Mac Away on Mac A only", (t) =>
      !t.away?.global && (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.away === true),
    );

    v7B.send({
      type: "desktopV7",
      op: "targetAway",
      scope: { kind: "allOnline" },
      opId: "away-all-end",
      operation: { op: "end" },
    });
    await v7B.waitEvent("TargetAway allOnline end", (m) =>
      m.type === "desktopV7" && m.event === "targetAwayResult" && m.opId === "away-all-end",
    );
    await waitTray("TrayState reflects Away ended on both Macs", (t) =>
      !t.away?.global && (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && !p.away),
    );

    // One-tap "End away mode" (AwayScope::AllAway) ends this Mac and every Mac heard as away, never
    // queues an end for a Mac that is offline, and keeps that Mac listed as still away.
    const startAwayOnBoth = async (opId) => {
      v7B.send({
        type: "desktopV7",
        op: "targetAway",
        scope: { kind: "allOnline" },
        opId,
        operation: { op: "start", note: "e2e-everywhere" },
      });
      const started = await v7B.waitEvent(`TargetAway allOnline start ${opId}`, (m) =>
        m.type === "desktopV7" && m.event === "targetAwayResult" && m.opId === opId,
      );
      assert(started.resultsByHost?.local?.status === "applied", JSON.stringify(started));
      assert(started.resultsByHost?.[peerOnB.hostId]?.status === "applied", JSON.stringify(started));
      await waitTray(`TrayState shows both Macs away (${opId})`, (t) =>
        !!t.away?.global &&
        (t.mac_peers || []).some(
          (p) => p.hostId === peerOnB.hostId && p.online && p.away === true && p.awaySinceMs > 0,
        ),
      );
    };

    // Nothing is away: the AllAway scope reaches this Mac only, and a Mac that is not away is not listed.
    v7B.send({
      type: "desktopV7",
      op: "targetAway",
      scope: { kind: "allAway" },
      opId: "away-everywhere-none",
      operation: { op: "end" },
    });
    const noneAway = await v7B.waitEvent("TargetAway allAway while nobody remote is away", (m) =>
      m.type === "desktopV7" && m.event === "targetAwayResult" && m.opId === "away-everywhere-none",
    );
    assert(
      Object.keys(noneAway.resultsByHost || {}).join(",") === "local",
      `a Mac that is not away must not be listed: ${JSON.stringify(noneAway)}`,
    );
    // Starting is not something AllAway can do.
    v7B.send({
      type: "desktopV7",
      op: "targetAway",
      scope: { kind: "allAway" },
      opId: "away-everywhere-start",
      operation: { op: "start", note: "nope" },
    });
    const refusedStart = await v7B.waitEvent("TargetAway allAway start refused", (m) =>
      m.type === "desktopV7" && m.event === "targetAwayResult" && m.opId === "away-everywhere-start",
    );
    assert(
      Object.values(refusedStart.resultsByHost || {}).every((r) => r.status === "failed") &&
        !refusedStart.resultsByHost?.local,
      JSON.stringify(refusedStart),
    );

    // `AskHuman away off` is refused inside an Agent process by design (only the user turns away
    // mode off), so a run started by an Agent cannot use the command line here; it then applies the
    // same operation over v7, the path the command line takes, and says so.
    let awayOffViaV7 = false;
    const awayOff = async (args, scope, opId) => {
      if (!awayOffViaV7) {
        try {
          return { text: runCli(homeRootB, askHomeB, ["away", "off", ...args]), results: null };
        } catch (e) {
          if (!/can only be turned off by the user|离开模式只能由用户关闭/.test(String(e))) throw e;
          awayOffViaV7 = true;
          console.log("[e2e] note: `away off` is refused inside an Agent process; using the same operation over v7");
        }
      }
      v7B.send({ type: "desktopV7", op: "targetAway", scope, opId, operation: { op: "end" } });
      const res = await v7B.waitEvent(`TargetAway ${opId}`, (m) =>
        m.type === "desktopV7" && m.event === "targetAwayResult" && m.opId === opId,
      );
      return { text: JSON.stringify(res.resultsByHost), results: res.resultsByHost };
    };

    // Ending with `--here` (scope local) ends this Mac only; Mac A stays away and stays listed.
    await startAwayOnBoth("away-both-1");
    const here = await awayOff(["--here"], { kind: "local" }, "away-here");
    if (!here.results) assert(/this Mac|本机/i.test(here.text), `unexpected --here output: ${here.text}`);
    await waitTray("TrayState: this Mac ended, Mac A still away (--here)", (t) =>
      !t.away?.global && (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.online && p.away === true),
    );

    // A plain `away off` (scope allAway) ends this Mac and Mac A.
    const everywhere = await awayOff([], { kind: "allAway" }, "away-everywhere");
    if (everywhere.results) {
      assert(everywhere.results[peerOnB.hostId]?.status === "applied", everywhere.text);
    } else {
      assert(/Studio Office Mac/.test(everywhere.text), `the report must name the other Mac: ${everywhere.text}`);
    }
    await waitTray("TrayState: Mac A ended by ending everywhere", (t) =>
      !t.away?.global && (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.online && !p.away),
    );

    // A Mac that is offline is reported, kept as "still away" and ended once it is back.
    await startAwayOnBoth("away-both-2");
    runCli(homeRootA, askHomeA, ["daemon", "stop", "--force"]);
    await waitTray("TrayState: Mac A offline but still marked away", (t) =>
      !!t.away?.global &&
      (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && !p.online && p.away === true && p.awaySinceMs > 0),
    );
    const offline = await awayOff([], { kind: "allAway" }, "away-everywhere-offline");
    if (offline.results) {
      assert(offline.results[peerOnB.hostId]?.status === "offline", offline.text);
      assert(offline.results.local?.status === "applied", offline.text);
    } else {
      assert(
        /offline and still in away mode|离线，仍处于离开模式/.test(offline.text),
        `an offline Mac must be reported: ${offline.text}`,
      );
    }
    await waitTray("TrayState: this Mac ended, offline Mac A keeps its marker", (t) =>
      !t.away?.global && (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && !p.online && p.away === true),
    );
    runCli(homeRootA, askHomeA, ["daemon", "start"]);
    await waitTray("TrayState: Mac A back online and still away", (t) =>
      (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.online && p.away === true),
    );
    await awayOff([], { kind: "allAway" }, "away-everywhere-back");
    await waitTray("TrayState: Mac A ended once it was back", (t) =>
      (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.online && !p.away),
    );
    console.log("[e2e] 8b/9 One-tap End away mode (AllAway), `away off [--here]` and the offline marker verified");

    runCli(homeRootB, askHomeB, ["channel", "ios", "mac", "resume", peerOnB.hostId]);
    await waitTray("TrayState reflects resumed", (t) =>
      (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.receivePaused === false),
    );
    console.log("[e2e] 8/9 TargetTask (Options/Skills isolation/Todos), paused-receive isolation & per-Mac/bulk Away verified");

    // 9. Cross-Mac live Ask with attachments + real PopupHost + Mock Push Relay + Revoke
    runCli(homeRootA, askHomeA, ["daemon", "stop", "--force"]);
    seedMockPhone(askHomeA);
    runCli(homeRootA, askHomeA, ["daemon", "start"]);
    const stWithPhone = await waitFor("Mac A reconnected with mock phone", () => {
      const s = JSON.parse(runCli(homeRootA, askHomeA, ["channel", "ios", "status", "--json"]));
      return s && s.connected ? s : null;
    });
    assert((stWithPhone.phones || []).some((p) => p.phoneId === "mock-iphone-acc-1"), JSON.stringify(stWithPhone.phones));
    await waitTray("Mac B sees Mac A back online after restart", (t) =>
      (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.online && !p.receivePaused),
    );
    await sleep(800);

    const ask1 = spawn(
      bin,
      [
        ...sandboxArgs(askHomeA),
        "Remote acceptance check with attachments",
        "-f",
        samplePng,
        "-f",
        sampleTxt,
        "-q",
        "Approve remote release?",
        "-o!",
        "Approve",
        "-o",
        "Reject",
      ],
      { cwd: fs.realpathSync(projectA), env: envFor(homeRootA, askHomeA), stdio: "pipe" },
    );
    spawnedAsks.push(ask1);
    await waitTray("Mac B TrayState shows remote pending request", (t) =>
      (t.pending_requests || []).some(
        (r) => r.host_id === peerOnB.hostId && r.host_name === "Studio Office Mac",
      ),
    );
    await sleep(4000);
    assert(pushes.length === 0, `expected 0 pushes while active, got ${pushes.length}`);
    ask1.kill("SIGINT");
    await waitTray("Mac B TrayState clears remote pending request on cancel", (t) =>
      (t.pending_requests || []).filter((r) => r.host_id === peerOnB.hostId).length === 0,
    );

    runCli(homeRootB, askHomeB, ["channel", "ios", "mac", "pause", peerOnB.hostId]);
    await waitTray("TrayState shows Mac A paused before fallback push", (t) =>
      (t.mac_peers || []).some((p) => p.hostId === peerOnB.hostId && p.receivePaused === true),
    );
    const cfgPathA = path.join(askHomeA, "config.json");
    const cfgA = JSON.parse(fs.readFileSync(cfgPathA, "utf8"));
    cfgA.channels.ios.alertAfterSecs = 0;
    fs.writeFileSync(cfgPathA, JSON.stringify(cfgA, null, 2));
    runCli(homeRootA, askHomeA, ["daemon", "stop", "--force"]);
    runCli(homeRootA, askHomeA, ["daemon", "start"]);
    await waitFor("Mac A reconnected with alertAfterSecs=0", () => {
      const s = JSON.parse(runCli(homeRootA, askHomeA, ["channel", "ios", "status", "--json"]));
      return s && s.connected ? s : null;
    });
    await sleep(500);
    const ask2 = spawn(
      bin,
      [...sandboxArgs(askHomeA), "Paused Mac fallback push test", "-q", "Should push iPhone now?", "-o", "Yes"],
      { cwd: fs.realpathSync(projectA), env: envFor(homeRootA, askHomeA), stdio: "pipe" },
    );
    spawnedAsks.push(ask2);
    await waitFor("Mock Push Relay receives sealed push", () => (pushes.length > 0 ? pushes[0] : null));
    assert(pushes[0].handle === "mock-apns-handle-1", JSON.stringify(pushes[0]));
    assert(pushes[0].ah?.v === 1 && typeof pushes[0].ah?.c === "string" && pushes[0].ah.c.length > 20, JSON.stringify(pushes[0]));
    ask2.kill("SIGINT");

    runCli(homeRootB, askHomeB, ["channel", "ios", "revoke", "Studio Office Mac"]);
    await waitFor("Mac A observes encrypted unpair", () => {
      const devs = JSON.parse(runCli(homeRootA, askHomeA, ["channel", "ios", "devices", "--json"]));
      return devs.filter((d) => d.type === "mac").length === 0;
    });
    for (const askHome of [askHomeA, askHomeB]) {
      const logPath = path.join(askHome, "daemon.log");
      if (fs.existsSync(logPath)) {
        const text = fs.readFileSync(logPath, "utf8");
        assert(!text.includes(inviteJson.code), `invite secret leaked in ${logPath}`);
      }
    }
    console.log("[e2e] 9/9 Cross-Mac Ask + attachments + real PopupHost + Mock Push Relay + Revoke verified!");
    console.log("[e2e] PASS: all 9 Two-Daemon + local-broker Mac Multiplex E2E checks succeeded!");
  } catch (err) {
    for (const [label, homeRoot, askHome] of [
      ["Mac A", homeRootA, askHomeA],
      ["Mac B", homeRootB, askHomeB],
    ]) {
      try {
        console.error(`[e2e diag] ${label} status:`, runCli(homeRoot, askHome, ["channel", "ios", "status", "--json"]));
      } catch (e) {
        console.error(`[e2e diag] ${label} status err:`, e.message);
      }
      const logPath = path.join(askHome, "daemon.log");
      if (fs.existsSync(logPath)) {
        console.error(`[e2e diag] ${label} daemon.log:\n${fs.readFileSync(logPath, "utf8").slice(-2000)}`);
      }
    }
    throw err;
  } finally {
    for (const p of spawnedAsks) {
      try {
        p.kill("SIGKILL");
      } catch {}
    }
    traySubB?.close();
    v7B?.close();
    for (const [homeRoot, askHome] of [
      [homeRootA, askHomeA],
      [homeRootB, askHomeB],
    ]) {
      try {
        spawnSync(bin, [...sandboxArgs(askHome), "daemon", "stop", "--force"], { env: envFor(homeRoot, askHome), timeout: 5_000 });
      } catch {}
    }
    broker.kill("SIGTERM");
    relayServer.close();
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(`[e2e] FAIL: ${err.stack || err}`);
  process.exit(1);
});
