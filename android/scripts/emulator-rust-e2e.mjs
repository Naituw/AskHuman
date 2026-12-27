#!/usr/bin/env node
// Drives LiveRustGatewayEmulatorE2ETest on a connected Android emulator against the real
// compiled AskHuman daemon and local-broker over `adb reverse`.

import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '../..');
const binaryPath = process.env.ASKHUMAN_E2E_BINARY || path.join(repoRoot, 'src-tauri/target/debug/AskHuman');
const brokerScript = path.join(repoRoot, 'ios/Tools/local-broker/broker.js');
const shotDir = process.env.ASKHUMAN_E2E_SHOT_DIR || '';

const USERNAME = 'e2euser';
const PASSWORD = 'e2esecret';
const PACKAGE_ID = 'com.naituw.humaninloop.android';
const TEST_RUNNER = `${PACKAGE_ID}.test/androidx.test.runner.AndroidJUnitRunner`;

function fail(message) {
  console.error(`[emulator-rust-e2e] ERROR: ${message}`);
  process.exit(1);
}

if (!fs.existsSync(binaryPath)) {
  fail(`Compiled AskHuman binary not found at ${binaryPath}. Run cargo build --bin AskHuman first.`);
}

function adb(args, opts = {}) {
  return execFileSync('adb', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], ...opts }).trim();
}

function cleanEnv(rootDir) {
  return {
    PATH: process.env.PATH || '/usr/bin:/bin',
    HOME: rootDir,
    LANG: 'en_US.UTF-8',
  };
}

function cli(rootDir, homeDir, args, stdin = '') {
  return execFileSync(
    binaryPath,
    ['--instance', 'isolated', '--home', homeDir, ...args],
    {
      cwd: rootDir,
      env: cleanEnv(rootDir),
      input: stdin,
      encoding: 'utf8',
      timeout: 30_000,
    },
  ).trim();
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function awaitStatus(rootDir, homeDir, what, predicate, timeoutMs = 30_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const parsed = JSON.parse(cli(rootDir, homeDir, ['channel', 'ios', 'status', '--json']));
      if (predicate(parsed)) return parsed;
    } catch {
      // Retry until daemon reports expected state.
    }
    await sleep(200);
  }
  throw new Error(`Timed out waiting for ${what}`);
}

function startBroker() {
  return new Promise((resolve, reject) => {
    const child = spawn(
      process.execPath,
      [brokerScript, '--port', '0', '--host', '127.0.0.1', '--user', `${USERNAME}:${PASSWORD}`],
      { stdio: ['ignore', 'pipe', 'inherit'] },
    );
    let buffer = '';
    const timer = setTimeout(() => {
      child.kill('SIGTERM');
      reject(new Error('Timed out waiting for local-broker READY'));
    }, 15_000);
    child.stdout.on('data', (chunk) => {
      buffer += chunk.toString('utf8');
      const nl = buffer.indexOf('\n');
      if (nl >= 0) {
        clearTimeout(timer);
        const line = buffer.slice(0, nl).trim();
        if (!line.startsWith('READY ')) {
          reject(new Error(`Unexpected broker line: ${line}`));
          return;
        }
        const info = JSON.parse(line.slice('READY '.length));
        resolve({ child, port: info.port });
      }
    });
    child.on('error', (err) => {
      clearTimeout(timer);
      reject(err);
    });
  });
}

async function main() {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ah-emu-e2e-'));
  const homeDir = path.join(rootDir, 'home');
  fs.mkdirSync(homeDir, { recursive: true });
  if (shotDir) fs.mkdirSync(shotDir, { recursive: true });

  let broker = null;
  let controlServer = null;
  let foregroundAsk = null;
  let foregroundStdout = '';
  let foregroundExitPromise = null;
  let backgroundAsk = null;
  let brokerPort = 0;
  let controlPort = 0;

  try {
    broker = await startBroker();
    brokerPort = broker.port;
    console.log(`[emulator-rust-e2e] local-broker ready on 127.0.0.1:${brokerPort}`);

    // Seed the isolated desktop config for local loopback broker and immediate push alert delivery.
    fs.writeFileSync(
      path.join(homeDir, 'config.json'),
      JSON.stringify(
        {
          general: { language: 'en', menuBarIcon: 'off' },
          channels: {
            popup: { enabled: false },
            ios: { insecureLocal: true, alertAfterSecs: 0 },
          },
        },
        null,
        2,
      ),
    );

    cli(
      rootDir,
      homeDir,
      [
        'channel', 'set', 'ios', '--enable',
        '--host', '127.0.0.1',
        '--port', String(brokerPort),
        '--ws-port', '0',
        '--username', USERNAME,
        '--password-stdin',
        '--relay-url', 'http://127.0.0.1:9',
        '--mac-name', 'E2E Computer',
      ],
      PASSWORD,
    );

    await awaitStatus(rootDir, homeDir, 'Rust broker connection', (s) => s.connected === true);
    console.log('[emulator-rust-e2e] Rust daemon connected to local-broker');

    const pairCode = cli(rootDir, homeDir, ['channel', 'ios', 'pair', '--no-wait']);
    if (!pairCode.startsWith('ahpair1.')) {
      throw new Error(`Unexpected pair code: ${pairCode}`);
    }
    console.log('[emulator-rust-e2e] Generated real Rust pairing code');

    // Coordinator RPC server for deterministic synchronization with the emulator test.
    controlServer = net.createServer((socket) => {
      let buf = '';
      socket.on('data', async (chunk) => {
        buf += chunk.toString('utf8');
        const idx = buf.indexOf('\n');
        if (idx < 0) return;
        const line = buf.slice(0, idx).trim();
        buf = buf.slice(idx + 1);
        let reply = 'OK';
        try {
          if (line.startsWith('APPROVE_SAS ')) {
            const phoneSas = line.slice('APPROVE_SAS '.length).trim();
            const st = await awaitStatus(
              rootDir,
              homeDir,
              'Rust pairing pending stage',
              (s) => s.pairing && s.pairing.stage === 'pending',
            );
            const macSas = st.pairing.sas;
            if (macSas !== phoneSas) {
              throw new Error(`SAS mismatch: phone=${phoneSas} computer=${macSas}`);
            }
            cli(rootDir, homeDir, ['channel', 'ios', 'allow']);
            console.log(`[emulator-rust-e2e] SAS matched (${macSas}) and approved on the computer`);
          } else if (line === 'START_FOREGROUND_ASK') {
            const prompt = '# Deploy Check\n\n| Environment | Status |\n| --- | --- |\n| Staging | Ready |\n| Production | Waiting |';
            foregroundStdout = '';
            foregroundAsk = spawn(
              binaryPath,
              ['--instance', 'isolated', '--home', homeDir, '-o!', 'Staging', '-o', 'Production', prompt],
              { cwd: rootDir, env: cleanEnv(rootDir), stdio: ['ignore', 'pipe', 'inherit'] },
            );
            foregroundAsk.stdout.on('data', (d) => {
              foregroundStdout += d.toString('utf8');
            });
            foregroundExitPromise = new Promise((resolve, reject) => {
              foregroundAsk.on('close', (code) => resolve({ code, stdout: foregroundStdout.trim() }));
              foregroundAsk.on('error', reject);
            });
            console.log('[emulator-rust-e2e] Spawned foreground AskHuman CLI question');
          } else if (line === 'WAIT_FOREGROUND_ANSWER') {
            const res = await Promise.race([
              foregroundExitPromise,
              sleep(25_000).then(() => { throw new Error('Timed out waiting for AskHuman CLI answer'); }),
            ]);
            if (res.code !== 0) {
              throw new Error(`AskHuman CLI exited with ${res.code}`);
            }
            if (!res.stdout.includes('Staging')) {
              throw new Error(`Expected 'Staging' in AskHuman CLI output, got: ${res.stdout}`);
            }
            console.log(`[emulator-rust-e2e] AskHuman CLI received answer:\n${res.stdout}`);
          } else if (line === 'WAIT_BACKGROUND_PRESENCE') {
            await awaitStatus(
              rootDir,
              homeDir,
              'phone background presence (o=1, fg=0)',
              (s) => Array.isArray(s.phones) && s.phones.some((p) => p.online === true && p.foreground === false),
            );
            console.log('[emulator-rust-e2e] Confirmed the computer sees phone online in background (o=1, fg=0)');
          } else if (line === 'START_BACKGROUND_ASK') {
            backgroundAsk = spawn(
              binaryPath,
              ['--instance', 'isolated', '--home', homeDir, 'Background E2EE Alert: approve nightly canary?'],
              { cwd: rootDir, env: cleanEnv(rootDir), stdio: ['ignore', 'pipe', 'inherit'] },
            );
            console.log('[emulator-rust-e2e] Spawned background AskHuman CLI question');
          } else if (line === 'CANCEL_BACKGROUND_ASK') {
            if (backgroundAsk && !backgroundAsk.killed) {
              backgroundAsk.kill('SIGTERM');
              await sleep(500);
            }
            console.log('[emulator-rust-e2e] Cancelled background AskHuman CLI question');
          } else if (line.startsWith('SHOT ')) {
            const name = line.slice('SHOT '.length).trim().replace(/[^A-Za-z0-9._-]/g, '_');
            if (shotDir) {
              const dest = path.join(shotDir, `${name}.png`);
              const png = execFileSync('adb', ['exec-out', 'screencap', '-p'], { maxBuffer: 20 * 1024 * 1024 });
              fs.writeFileSync(dest, png);
              console.log(`[emulator-rust-e2e] Captured screenshot ${dest} (${png.length} bytes)`);
            }
          } else {
            reply = `ERR_UNKNOWN_CMD ${line}`;
          }
        } catch (err) {
          reply = `ERR ${err.message}`;
        }
        socket.end(`${reply}\n`);
      });
    });

    await new Promise((resolve) => controlServer.listen(0, '127.0.0.1', resolve));
    controlPort = controlServer.address().port;
    console.log(`[emulator-rust-e2e] Coordinator listening on 127.0.0.1:${controlPort}`);

    adb(['reverse', `tcp:${brokerPort}`, `tcp:${brokerPort}`]);
    adb(['reverse', `tcp:${controlPort}`, `tcp:${controlPort}`]);

    // Run LiveRustGatewayEmulatorE2ETest asynchronously so the coordinator TCP server stays responsive.
    const instArgs = [
      'shell', 'am', 'instrument', '-w', '-r',
      '-e', 'class', `${PACKAGE_ID}.LiveRustGatewayEmulatorE2ETest`,
      '-e', 'pair_code', pairCode,
      '-e', 'control_port', String(controlPort),
      TEST_RUNNER,
    ];
    console.log('[emulator-rust-e2e] Running LiveRustGatewayEmulatorE2ETest on emulator...');
    const output = await new Promise((resolve, reject) => {
      const child = spawn('adb', instArgs, { stdio: ['ignore', 'pipe', 'pipe'] });
      let out = '';
      let err = '';
      const timer = setTimeout(() => {
        child.kill('SIGTERM');
        reject(new Error(`Timed out running instrumentation test.\nSTDOUT:\n${out}\nSTDERR:\n${err}`));
      }, 180_000);
      child.stdout.on('data', (d) => {
        const s = d.toString('utf8');
        out += s;
        process.stdout.write(s);
      });
      child.stderr.on('data', (d) => {
        const s = d.toString('utf8');
        err += s;
        process.stderr.write(s);
      });
      child.on('error', (e) => {
        clearTimeout(timer);
        reject(e);
      });
      child.on('close', (code) => {
        clearTimeout(timer);
        if (code !== 0) {
          reject(new Error(`adb am instrument exited with code ${code}\nSTDOUT:\n${out}\nSTDERR:\n${err}`));
        } else {
          resolve(out);
        }
      });
    });
    if (!output.includes('OK (1 test)')) {
      throw new Error('LiveRustGatewayEmulatorE2ETest did not report OK (1 test)');
    }
    console.log('[emulator-rust-e2e] LIVE EMULATOR <-> RUST GATEWAY E2E PASSED!');
  } finally {
    if (foregroundAsk && !foregroundAsk.killed) foregroundAsk.kill('SIGTERM');
    if (backgroundAsk && !backgroundAsk.killed) backgroundAsk.kill('SIGTERM');
    try { cli(rootDir, homeDir, ['daemon', 'stop', '--force']); } catch { /* ignore */ }
    if (controlServer) controlServer.close();
    if (broker && broker.child && !broker.child.killed) broker.child.kill('SIGTERM');
    if (brokerPort) { try { adb(['reverse', '--remove', `tcp:${brokerPort}`]); } catch { /* ignore */ } }
    if (controlPort) { try { adb(['reverse', '--remove', `tcp:${controlPort}`]); } catch { /* ignore */ } }
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  fail(err.stack || err.message);
});
