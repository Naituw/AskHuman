// Drift check of the AskHuman DeepSeek Harness plugin against an installed DeepSeek Harness.
//
// DeepSeek Harness is a fast-moving preview and AskHuman never ties a feature to its version: the
// plugin probes what the host offers and switches off only what is missing. This test is the
// maintainers' early warning for the same thing. It only runs when a `dsh` install is found
// (`DSH_BIN=/path/to/dsh`, or `dsh` on PATH) and is skipped otherwise, so it never gates a build
// and it never changes what the product does.
//
// It checks that the host still names every event and service the plugin uses, and that the
// shipped `bash-sandbox` row still carries exactly the one setting AskHuman restates in the CLI
// mode patch (a patch row replaces the whole `config` of the row it targets).
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const PLUGIN = fs.readFileSync(fileURLToPath(new URL('../src-tauri/resources/integrations/dsh/plugin.mjs', import.meta.url)), 'utf8');
const RUST = fs.readFileSync(fileURLToPath(new URL('../src-tauri/src/integrations/dsh_plugin.rs', import.meta.url)), 'utf8');
const MAX_FILE_BYTES = 2 * 1024 * 1024;

function findDsh() {
  const candidates = [];
  if (process.env.DSH_BIN) candidates.push(process.env.DSH_BIN);
  for (const dir of (process.env.PATH ?? '').split(path.delimiter)) {
    if (dir) candidates.push(path.join(dir, 'dsh'));
  }
  for (const candidate of candidates) {
    try {
      if (fs.statSync(candidate).isFile()) return fs.realpathSync(candidate);
    } catch {
      // Not there.
    }
  }
  return undefined;
}

function packageRootOf(binary) {
  let dir = path.dirname(binary);
  for (let depth = 0; depth < 8; depth += 1) {
    const file = path.join(dir, 'package.json');
    if (fs.existsSync(file) && JSON.parse(fs.readFileSync(file, 'utf8')).name === '@deepseek-ai/dsh') return dir;
    const parent = path.dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return undefined;
}

function* sourceFiles(root) {
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    if (entry.name === 'node_modules' || entry.name.startsWith('.')) continue;
    const full = path.join(root, entry.name);
    if (entry.isDirectory()) yield* sourceFiles(full);
    else if (/\.(m?js|cjs|d\.ts|ya?ml)$/.test(entry.name)) yield full;
  }
}

const binary = findDsh();
const skip = binary ? undefined : 'no DeepSeek Harness install found (set DSH_BIN or put dsh on PATH)';
let corpus;

function hostSources() {
  if (corpus) return corpus;
  const root = packageRootOf(binary);
  assert.ok(root, `${binary} is not part of a @deepseek-ai/dsh package`);
  const base = createRequire(path.join(root, 'package.json')).resolve('@deepseek-ai/dsh-base/package.json');
  const scope = path.dirname(path.dirname(base));
  const texts = [];
  let patch = '';
  for (const name of fs.readdirSync(scope)) {
    const dir = path.join(scope, name);
    if (!fs.statSync(dir).isDirectory()) continue;
    for (const file of sourceFiles(dir)) {
      if (fs.statSync(file).size > MAX_FILE_BYTES) continue;
      const text = fs.readFileSync(file, 'utf8');
      texts.push(text);
      if (name === 'dsh-base' && path.basename(file) === 'cordis.patch.yml') patch = text;
    }
  }
  corpus = { all: texts.join('\n'), patch };
  return corpus;
}

test('the host still names every event the plugin listens to', { skip }, () => {
  const events = [...PLUGIN.matchAll(/ctx\.on\(\s*"([^"]+)"/g)].map((match) => match[1]);
  assert.ok(events.length >= 8, 'the plugin listens to its events');
  const { all } = hostSources();
  const missing = events.filter((event) => !all.includes(`"${event}"`) && !all.includes(`'${event}'`));
  assert.deepEqual(missing, [], `events the installed host no longer mentions: ${missing.join(', ')}`);
});

test('the host still offers the services and methods the plugin calls', { skip }, () => {
  const services = new Set([...PLUGIN.matchAll(/(?:service|ctx\.get)\("([A-Za-z]+)"\)/g)].map((match) => match[1]));
  assert.ok(services.size >= 5, 'the plugin looks up its services');
  // `SessionRenameRequest` is what the session controller's `rename` takes; the bare word `rename` would
  // match anywhere in the host.
  const methods = [
    'registerWritableRoot',
    'modelCatalog',
    'selectModel',
    'SessionRenameRequest',
    'snapshotEvents',
    'onReady',
    'inject',
    'steer',
    'fileUploads',
    'receiptId',
    'rpcId',
  ];
  const { all } = hostSources();
  const missing = [...services, ...methods].filter((name) => !new RegExp(`\\b${name}\\b`).test(all));
  assert.deepEqual(missing, [], `names the installed host no longer mentions: ${missing.join(', ')}`);
});

test('the shipped bash-sandbox row still carries only the setting the CLI patch restates', { skip }, () => {
  const { patch } = hostSources();
  const start = patch.indexOf('id: bash-sandbox');
  assert.ok(start >= 0, 'the host no longer ships a bash-sandbox row');
  const rest = patch.slice(start).split('\n');
  const row = [rest[0]];
  for (const line of rest.slice(1)) {
    if (/^\s*- id:/.test(line)) break;
    row.push(line);
  }
  const text = row.join('\n');
  assert.match(text, /name:\s*'?@deepseek-ai\/dsh-bash-sandbox'?/);
  const config = text.slice(text.indexOf('config:') + 'config:'.length);
  const keys = [...config.matchAll(/^\s+([A-Za-z]+):\s*(.*)$/gm)].map((match) => [match[1], match[2].trim()]);
  const restated = Number(RUST.match(/BASH_DEFAULT_TIMEOUT_MS:\s*u64\s*=\s*([\d_]+)/)?.[1].replaceAll('_', ''));
  assert.deepEqual(
    keys,
    [['timeoutMs', String(restated)]],
    'a patch row replaces the whole config of the row it targets: a new default in the shipped row must be restated by AskHuman too',
  );
});
