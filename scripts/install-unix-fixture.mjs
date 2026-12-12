// Shared fixture of the install.sh tests (install-unix-*.node-test.mjs): a throwaway checkout, an
// install directory and stubbed tools, so the real installer runs without builds, keychain access
// or production processes. The tests are split over several files so the test runner can run them
// in parallel: each installer run takes seconds and the runs inside one file are serial.

import assert from "node:assert/strict";
import {
  chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync,
  symlinkSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { after, before } from "node:test";
import { fileURLToPath } from "node:url";

const installer = fileURLToPath(new URL("./install.sh", import.meta.url));
export const oldBinary = "#!/bin/sh\n# old binary\nexit 0\n";
export const newBinary = "#!/bin/sh\n# new binary\nexit 0\n";
export const unixOnly = { skip: process.platform === "win32" };

export function executable(file, source) {
  writeFileSync(file, source);
  chmodSync(file, 0o755);
}

function shellQuote(value) {
  return "'" + value.replaceAll("'", "'\\''") + "'";
}

function git(cwd, ...args) {
  const result = spawnSync("git", ["-c", "user.name=test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", ...args],
    { cwd, encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
}

// "main": a plain git checkout. "worktree": a linked worktree of a separate main checkout.
function initCheckout(root, repo, kind) {
  if (kind === "main") {
    mkdirSync(repo, { recursive: true });
    git(repo, "init", "-q");
    return;
  }
  const main = path.join(root, "main");
  mkdirSync(main);
  git(main, "init", "-q");
  git(main, "commit", "-q", "--allow-empty", "-m", "init");
  git(main, "worktree", "add", "-q", repo);
}

// Replays scripted sizes for `du -sk <dir>`: calls for a matching directory return the `first`
// size once, then `after` (what Cargo's cleanup is expected to leave behind). Other paths use the
// real du so unrelated directories behave normally.
export function duStub(rules) {
  const resolved = spawnSync("sh", ["-c", "command -v du"], { encoding: "utf8" });
  assert.equal(resolved.status, 0, resolved.stderr);
  const realDu = "'" + resolved.stdout.trim().replaceAll("'", "'\\''") + "'";
  const cases = rules.map(({ match, first, after }, i) => `*${match}*)
    n=$(cat "$TEST_DU_STATE.${i}" 2>/dev/null || echo 0)
    echo $((n + 1)) > "$TEST_DU_STATE.${i}"
    if [ "$n" -eq 0 ]; then size=${first}; else size=${after}; fi
    printf '%s\\t%s\\n' "$size" "$dir"
    exit 0 ;;`).join("\n");
  return `#!/bin/sh
dir="$2"
case "$dir" in
${cases}
esac
exec ${realDu} "$@"
`;
}

// What `cargo build --message-format=json-render-diagnostics` prints on stdout: install.sh reads
// the path of the binary from it. TEST_CARGO_ARTIFACT is the file the fake build "produced"; set it
// empty and cargo reports no executable.
const reportArtifact = `if [ "\${1:-}" = "build" ] && [ -n "\${TEST_CARGO_ARTIFACT:-}" ]; then
  printf '%s\\n' '{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"humaninloop"},"executable":null,"fresh":true}'
  printf '{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"AskHuman"},"executable":"%s","fresh":false}\\n' "$TEST_CARGO_ARTIFACT"
  printf '%s\\n' '{"reason":"build-finished","success":true}'
fi
`;

// Records every cargo invocation, the RUSTC_BOOTSTRAP value `cargo build` saw, and can replay
// cargo-sweep output.
export const recordingCargo = `#!/bin/sh
printf '%s\\n' "$*" >> "$TEST_CARGO_LOG"
if [ "\${1:-}" = "build" ]; then printf '%s\\n' "\${RUSTC_BOOTSTRAP-<unset>}" > "$TEST_CARGO_BUILD_ENV"; fi
${reportArtifact}if [ "\${1:-}" = "sweep" ] && [ -n "\${TEST_SWEEP_OUTPUT:-}" ]; then printf '%s\\n' "$TEST_SWEEP_OUTPUT"; fi
exit 0
`;

export const MIB = 1024; // du -sk reports KiB

// A RUSTC_BOOTSTRAP exported in the shell running the suite must not leak into the installer.
const inheritedEnv = (() => {
  const env = { ...process.env };
  delete env.RUSTC_BOOTSTRAP;
  return env;
})();

// install.sh compiles install-linux.rs on every Linux run. Compile it once per test file and let
// the fixture's rustc stub copy the result, so the timed install path does not depend on rustc
// compile speed under load.
export const rustcAvailable = process.platform === "linux" && spawnSync("rustc", ["--version"]).status === 0;
const realRustc = rustcAvailable
  ? (spawnSync("sh", ["-c", "command -v rustc"], { encoding: "utf8" }).stdout || "").trim()
  : "";
let publisherDir;
let prebuiltPublisher;
// Call once, at the top of a test file that runs Linux installs: it compiles the publisher for that
// file's fixtures. A file that never runs one skips the compile, and its fixtures get no rustc stub.
export function usePublisher() {
  before(() => {
    if (!rustcAvailable) return;
    publisherDir = mkdtempSync(path.join(tmpdir(), "askhuman-install-publisher-"));
    prebuiltPublisher = path.join(publisherDir, "install-linux");
    const build = spawnSync("rustc", [
      "--edition=2021",
      fileURLToPath(new URL("./install-linux.rs", import.meta.url)),
      "-o", prebuiltPublisher,
    ], { encoding: "utf8", env: inheritedEnv });
    assert.equal(build.status, 0, build.stderr);
  });
  after(() => {
    if (publisherDir) rmSync(publisherDir, { recursive: true, force: true });
  });
}

export function fixture(t, { linked = false, fresh = false, os = "Darwin", checkout = "none", stubs: extraStubs = {} } = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "askhuman-install-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const repo = path.join(root, "repo");
  const bin = path.join(root, "installed bin");
  const stubs = path.join(root, "stubs");
  const targetDir = linked ? path.join(root, "npm package") : bin;
  if (checkout !== "none") initCheckout(root, repo, checkout);
  for (const dir of [path.join(repo, "scripts"),
    path.join(repo, "src-tauri/target/local-install"), bin, stubs, targetDir]) {
    mkdirSync(dir, { recursive: true });
  }
  copyFileSync(installer, path.join(repo, "scripts/install.sh"));
  copyFileSync(new URL("./install-linux.rs", import.meta.url), path.join(repo, "scripts/install-linux.rs"));
  copyFileSync(new URL("./cargo-artifact.mjs", import.meta.url), path.join(repo, "scripts/cargo-artifact.mjs"));
  writeFileSync(path.join(repo, "scripts/build-frontend-if-needed.mjs"), "");
  executable(path.join(repo, "src-tauri/target/local-install/AskHuman"), newBinary);
  const target = path.join(targetDir, "AskHuman");
  const entry = path.join(bin, "AskHuman");
  if (!fresh) executable(target, oldBinary);
  if (linked) {
    const links = path.join(root, "links");
    mkdirSync(links);
    symlinkSync(target, path.join(links, "current"));
    symlinkSync("../links/current", entry);
  }
  const oldCopy = path.join(root, "old-copy");
  if (!fresh) writeFileSync(oldCopy, oldBinary);
  const state = path.join(bin, ".askhuman-install-state");
  if (!fresh) writeFileSync(state, "source=previous\ninstalled=previous\n");

  // Exercise the real installer without builds, keychain access, or production processes.
  for (const name of ["pnpm", "cargo-sweep", "xattr"]) {
    executable(path.join(stubs, name), "#!/bin/sh\nexit 0\n");
  }
  executable(path.join(stubs, "cargo"), `#!/bin/sh\n${reportArtifact}exit 0\n`);
  if (prebuiltPublisher) {
    executable(path.join(stubs, "rustc"), `#!/bin/sh
set -eu
case "\${1:-}" in
  -V|--version)
    if [ -n ${shellQuote(realRustc)} ]; then exec ${shellQuote(realRustc)} "$@"; fi
    printf '%s\\n' "rustc unknown (test stub)"
    exit 0
    ;;
esac
out=""; src=""; prev=""
for arg in "$@"; do
  if [ "$prev" = "-o" ]; then
    out="$arg"
  else
    case "$arg" in
      --edition=2021|-o) ;;
      */install-linux.rs|install-linux.rs) src="$arg" ;;
      *) echo "unexpected rustc argument: $arg" >&2; exit 2 ;;
    esac
  fi
  prev="$arg"
done
[ -n "$out" ] && [ -n "$src" ] || { echo "unexpected rustc invocation: $*" >&2; exit 2; }
printf '%s\\n' "$*" >> "\${TEST_RUSTC_LOG:-/dev/null}"
cp ${shellQuote(prebuiltPublisher)} "$out"
chmod 0755 "$out"
`);
  }
  symlinkSync(process.execPath, path.join(stubs, "node"));
  for (const [name, source] of Object.entries(extraStubs)) executable(path.join(stubs, name), source);
  executable(path.join(stubs, "uname"), '#!/bin/sh\nprintf "%s\\n" "$TEST_OS"\n');
  executable(path.join(stubs, "codesign"), `#!/bin/sh
set -eu
for target; do :; done
if [ "\${1:-}" = "-d" ] || [ "\${1:-}" = "-dvvv" ]; then
  if [ "\${2:-}" = "-r-" ]; then
    if [ -e "$TEST_INSTALL_TARGET" ] && [ "$target" -ef "$TEST_INSTALL_TARGET" ] && [ -n "\${TEST_INSTALLED_DR:-}" ]; then
      printf 'designated => %s\\n' "$TEST_INSTALLED_DR"
    elif { [ ! -e "$TEST_INSTALL_TARGET" ] || [ ! "$target" -ef "$TEST_INSTALL_TARGET" ]; } && [ -n "\${TEST_STAGED_DR:-}" ]; then
      printf 'designated => %s\\n' "$TEST_STAGED_DR"
    fi
  elif [ -e "$TEST_INSTALL_TARGET" ] && [ "$target" -ef "$TEST_INSTALL_TARGET" ] && [ -n "\${TEST_INSTALLED_CODESIGN_INFO:-}" ]; then
    printf '%s\\n' "$TEST_INSTALLED_CODESIGN_INFO"
  fi
  exit 0
fi
[ "$target" != "$TEST_INSTALL_TARGET" ]
if [ -f "$TEST_OLD_COPY" ]; then
  cmp "$TEST_INSTALL_TARGET" "$TEST_OLD_COPY"
else
  [ ! -e "$TEST_INSTALL_TARGET" ]
fi
if [ "$1" = "--verify" ]; then
  [ "\${TEST_FAIL_VERIFY:-0}" != "1" ]
else
  [ "\${TEST_FAIL_SIGN:-0}" != "1" ]
  prev=""
  sign_id=""
  for arg in "$@"; do
    if [ "$prev" = "--sign" ]; then sign_id="$arg"; fi
    prev="$arg"
  done
  if [ -n "\${TEST_CODESIGN_LOG:-}" ]; then
    printf '%s\\n' "$sign_id" >> "$TEST_CODESIGN_LOG"
  fi
  printf '# signed\\n' >> "$target"
fi
`);
  const cacheLog = path.join(repo, "src-tauri/target/askhuman-cache.log");
  const cargoLog = path.join(root, "cargo.log");
  const rustcLog = path.join(root, "rustc.log");
  const cargoBuildEnv = path.join(root, "cargo-build-env");
  return {
    bin, target, targetDir, entry, state, repo, cacheLog, cargoLog,
    cargoCalls: () => (existsSync(cargoLog) ? readFileSync(cargoLog, "utf8").trim().split("\n") : []),
    cargoBuildEnv: () => readFileSync(cargoBuildEnv, "utf8").trim(),
    rustcCalls: () => (existsSync(rustcLog) ? readFileSync(rustcLog, "utf8").trim().split("\n").filter(Boolean) : []),
    cacheLines: () => (existsSync(cacheLog) ? readFileSync(cacheLog, "utf8").trim().split("\n") : []),
    run(extraEnv = {}) {
      return spawnSync("bash", [path.join(repo, "scripts/install.sh")], {
        cwd: repo,
        encoding: "utf8",
        // The suite runs on busy developer machines where the installer alone can take seconds.
        timeout: 30_000,
        env: {
          ...inheritedEnv,
          PATH: [stubs, bin, inheritedEnv.PATH].join(path.delimiter),
          INSTALL_DIR: bin,
          CODESIGN_IDENTITY: "-",
          TEST_OS: os,
          TEST_INSTALL_TARGET: target,
          TEST_OLD_COPY: oldCopy,
          TEST_DU_STATE: path.join(root, "du-state"),
          TEST_CARGO_LOG: cargoLog,
          TEST_CARGO_BUILD_ENV: cargoBuildEnv,
          TEST_CARGO_ARTIFACT: path.join(repo, "src-tauri/target/local-install/AskHuman"),
          TEST_RUSTC_LOG: rustcLog,
          ...extraEnv,
        },
      });
    },
  };
}

export function assertSuccess(result) {
  assert.equal(result.error, undefined);
  assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
}

export function assertNoStage(f) {
  assert.deepEqual(readdirSync(f.targetDir).filter(name => name.startsWith("AskHuman.new.")), []);
}

export const securityStub = `#!/bin/sh
set -eu
case "\${1:-}" in
  find-identity)
    printf '%s\\n' "\${TEST_FIND_IDENTITY_OUT:-}"
    ;;
  find-certificate)
    printf '%s\\n' "\${TEST_FIND_CERTIFICATE_OUT:-}"
    ;;
  *)
    echo "unexpected security command: $*" >&2
    exit 2
    ;;
esac
`;

export const SHARED_CACHE = "src-tauri/target/swift-module-cache";
