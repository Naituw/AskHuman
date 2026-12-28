#!/usr/bin/env python3
"""
Isolated live E2E verification for Antigravity (`agy`) parked-supervisor inbox
wakeup against AskHuman's sanctioned `--internal-system-fixture-v2` mode.

Verifies two real-world flows on a live `agy` CLI session without touching the
user's system AskHuman daemon (`~/.askhuman`) or `~/.gemini` state:
  1. Standalone `agy` parked on a 120s background command (`sleep 120`) wakes
     immediately via native `antigravityLs` on a supervised child blocking ask,
     answers the child long before `sleep 120` finishes, and stays parked.
  2. Forcing the parked supervisor's registry state to `idle` (`AgentForceIdle`,
     simulating a 30-min working backstop demotion while still parked) still
     resolves `Parked` and wakes via `antigravityLs` with zero `stateChanged`
     rejection.
  3. Structured `collab wake:` lines are recorded in the fixture `daemon.log`.

Usage:
  python3 scripts/antigravity-parked-wake-e2e.py [--binary PATH] [--agy PATH] [--keep-temp]
"""

import argparse
import fcntl
import json
import os
import pty
import re
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
CHILD_SID = "01990000-0000-7000-8000-000000000001"


def default_binary() -> Path:
    candidates = [
        REPO_ROOT / "src-tauri/target/local-install/AskHuman",
        REPO_ROOT / "src-tauri/target/debug/AskHuman",
        Path.home() / ".local/bin/AskHuman",
    ]
    for path in candidates:
        if path.is_file() and os.access(path, os.X_OK):
            return path
    return candidates[0]


def clean_env(tmp_home: Path) -> dict:
    env = os.environ.copy()
    env["HOME"] = str(tmp_home)
    for key in list(env.keys()):
        if re.match(
            r"^(ASKHUMAN_|CODEX_|CLAUDE_|CURSOR_|GROK_|PI_|ANTIGRAVITY_|REX_|TMUX)",
            key,
        ):
            env.pop(key, None)
    return env


def run_detached_cli(binary: str, prefix: list, args: list, env: dict, stdin_text=None, timeout=15):
    """Run AskHuman reparented to PID 1 so an outer host agent is never in its process ancestry."""
    out_r, out_w = os.pipe()
    err_r, err_w = os.pipe()
    rc_r, rc_w = os.pipe()
    in_bytes = stdin_text.encode() if stdin_text is not None else None
    pid = os.fork()
    if pid == 0:
        try:
            os.setsid()
            pid2 = os.fork()
            if pid2 == 0:
                os.close(out_r)
                os.close(err_r)
                os.close(rc_r)
                try:
                    proc = subprocess.run(
                        [binary, *prefix, *args],
                        env=env,
                        input=in_bytes,
                        capture_output=True,
                        timeout=timeout,
                    )
                    os.write(out_w, proc.stdout)
                    os.write(err_w, proc.stderr)
                    os.write(rc_w, str(proc.returncode).encode())
                except Exception as exc:
                    os.write(err_w, str(exc).encode())
                    os.write(rc_w, b"124")
                finally:
                    os.close(out_w)
                    os.close(err_w)
                    os.close(rc_w)
                    os._exit(0)
            os._exit(0)
        except Exception:
            os._exit(1)
    os.waitpid(pid, 0)
    os.close(out_w)
    os.close(err_w)
    os.close(rc_w)

    def read_all(fd: int) -> str:
        chunks = []
        while True:
            chunk = os.read(fd, 65536)
            if not chunk:
                break
            chunks.append(chunk)
        os.close(fd)
        return b"".join(chunks).decode(errors="replace")

    stdout = read_all(out_r)
    stderr = read_all(err_r)
    rc_str = read_all(rc_r).strip()
    rc = int(rc_str) if rc_str.lstrip("-").isdigit() else 1
    return subprocess.CompletedProcess([binary, *prefix, *args], rc, stdout, stderr)


def send_force_idle(binary: str, sock_path: Path, session_id: str) -> None:
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.settimeout(5)
    sock.connect(str(sock_path))
    try:
        hello = {
            "type": "hello",
            "protocolVersion": 7,
            "clientVersion": "0.0.0",
            "binaryPath": binary,
            "fingerprint": {"size": 0, "hash": 0},
            "pid": os.getpid(),
        }
        sock.sendall((json.dumps(hello) + "\n").encode())
        buf = b""
        while b"\n" not in buf:
            chunk = sock.recv(4096)
            if not chunk:
                break
            buf += chunk
        ack = buf.split(b"\n", 1)[0].decode(errors="replace")
        print(f"[ipc] hello ack: {ack}", flush=True)
        msg = {"type": "agentForceIdle", "session_id": session_id}
        sock.sendall((json.dumps(msg) + "\n").encode())
        time.sleep(0.3)
    finally:
        sock.close()


def spawn_pty_agy(agy_bin: str, workdir: Path, env: dict, prompt: str):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
    cmd = [
        agy_bin,
        "--no-server",
        "--dangerously-skip-permissions",
        "--effort",
        "low",
        "-i",
        prompt,
    ]
    proc = subprocess.Popen(
        cmd,
        cwd=str(workdir),
        env=env,
        stdin=slave,
        stdout=slave,
        stderr=slave,
        close_fds=True,
        start_new_session=True,
    )
    os.close(slave)
    output_chunks = []

    def reader():
        while True:
            try:
                ready, _, _ = select.select([master], [], [], 0.2)
                if ready:
                    data = os.read(master, 4096)
                    if not data:
                        break
                    output_chunks.append(data.decode(errors="replace"))
                elif proc.poll() is not None:
                    break
            except OSError:
                break

    threading.Thread(target=reader, daemon=True).start()
    return proc, master, output_chunks


def wait_for(desc: str, fn, timeout=120, interval=0.5):
    deadline = time.time() + timeout
    while time.time() < deadline:
        res = fn()
        if res:
            return res
        time.sleep(interval)
    raise RuntimeError(f"Timeout waiting for: {desc}")


def agents_list(binary: str, prefix: list, env: dict, verbose=False) -> list:
    res = run_detached_cli(binary, prefix, ["agents", "list", "--json"], env)
    if verbose or res.returncode != 0:
        print(
            f"[agents_list] rc={res.returncode} out={res.stdout[:300]!r} err={res.stderr[:200]!r}",
            flush=True,
        )
    if res.returncode != 0:
        return []
    try:
        return json.loads(res.stdout).get("sessions", [])
    except Exception:
        return []


def find_session(binary: str, prefix: list, env: dict, kind: str, exclude=()):
    for sess in agents_list(binary, prefix, env):
        if sess.get("kind") == kind and sess.get("sessionId") not in exclude:
            return sess
    return None


def parse_args():
    parser = argparse.ArgumentParser(
        description="Live E2E verification for Antigravity parked-supervisor inbox wakeup."
    )
    parser.add_argument(
        "--binary",
        default=str(default_binary()),
        help="Path to the AskHuman binary to verify (default: local-install, debug, or ~/.local/bin/AskHuman).",
    )
    parser.add_argument(
        "--agy",
        default=shutil.which("agy") or str(Path.home() / ".local/bin/agy"),
        help="Path to the Antigravity CLI (`agy`) binary.",
    )
    parser.add_argument(
        "--keep-temp",
        action="store_true",
        help="Keep the temporary fixture directory after exit for post-mortem inspection.",
    )
    return parser.parse_args()


def main() -> int:
    if sys.platform == "win32":
        print("SKIP: Antigravity parked-wake E2E requires POSIX PTY and Unix sockets.")
        return 0

    args = parse_args()
    binary = str(Path(args.binary).expanduser().resolve())
    agy_bin = str(Path(args.agy).expanduser().resolve())
    if not os.access(binary, os.X_OK):
        raise SystemExit(f"AskHuman binary is not executable: {binary}")
    if not os.access(agy_bin, os.X_OK):
        raise SystemExit(f"Antigravity CLI binary is not executable: {agy_bin}")

    real_agy_dir = Path.home() / ".gemini/antigravity-cli"
    oauth_src = real_agy_dir / "antigravity-oauth-token"
    if not oauth_src.is_file():
        raise SystemExit(f"Missing Antigravity OAuth token for live verification: {oauth_src}")

    # Keep the fixture path short on macOS so Unix daemon.sock stays within SUN_LEN (104 bytes).
    tmp_base = "/tmp" if sys.platform == "darwin" else tempfile.gettempdir()
    tmp_root = Path(tempfile.mkdtemp(dir=tmp_base, prefix="ah-agy-wake-"))
    tmp_home = tmp_root / "h"
    workdir = tmp_root / "w"
    tmp_home.mkdir()
    workdir.mkdir()
    prefix = ["--development-capabilities", "--internal-system-fixture-v2", str(tmp_home), "--"]
    prefix_shell = " ".join(f'"{part}"' for part in [binary, *prefix])
    print(f"[setup] binary={binary}", flush=True)
    print(f"[setup] agy={agy_bin}", flush=True)
    print(f"[setup] fixture_home={tmp_home}", flush=True)

    # Configure isolated AskHuman daemon: collaboration auto-allowed, no GUI/tray/IM side effects.
    ah_dir = tmp_home / ".askhuman"
    ah_dir.mkdir(mode=0o700)
    (ah_dir / "config.json").write_text(
        json.dumps(
            {
                "agentCollaboration": {
                    "enabled": True,
                    "defaultPolicy": "allow",
                    "adoptPolicy": "allow",
                },
                "general": {
                    "menuBarIcon": "off",
                    "popupPrewarm": False,
                    "alwaysOnTop": False,
                },
                "channels": {
                    "popup": {"enabled": False},
                    "autoActivation": False,
                },
            },
            indent=2,
        )
    )

    # Copy minimal agy auth/onboarding state and wire managed hooks to the candidate binary.
    agy_dir = tmp_home / ".gemini/antigravity-cli"
    agy_dir.mkdir(parents=True)
    for fname, mode in [
        ("antigravity-oauth-token", 0o600),
        ("jetski_state.pbtxt", 0o600),
        ("installation_id", 0o644),
    ]:
        src = real_agy_dir / fname
        if src.exists():
            shutil.copy2(src, agy_dir / fname)
            os.chmod(agy_dir / fname, mode)
    (agy_dir / "settings.json").write_text(
        json.dumps(
            {
                "theme": "dark",
                "toolPermission": "always-proceed",
                "trustedWorkspaces": [str(workdir.resolve()), str(workdir)],
            },
            indent=2,
        )
    )

    cfg_dir = tmp_home / ".gemini/config"
    cfg_dir.mkdir(parents=True, exist_ok=True)
    (cfg_dir / ".migrated").write_text("")
    (cfg_dir / "config.json").write_text(
        json.dumps({"plugins": {"askhuman": {"enabled": True}}}, indent=2)
    )
    plugin_dir = cfg_dir / "plugins/askhuman"
    plugin_dir.mkdir(parents=True)
    (plugin_dir / "plugin.json").write_text(
        json.dumps({"name": "askhuman", "description": "isolated parked wake verification"})
    )
    (plugin_dir / "hooks.json").write_text(
        json.dumps(
            {
                "askhuman": {
                    "SessionStart": [
                        {
                            "command": f"{prefix_shell} __agent-hook antigravity session-start",
                            "type": "command",
                        }
                    ],
                    "PreInvocation": [
                        {
                            "command": f"{prefix_shell} __agent-hook antigravity pre-invocation",
                            "timeout": 86400,
                            "type": "command",
                        }
                    ],
                    "Stop": [
                        {
                            "command": f"{prefix_shell} __stop-hook antigravity track",
                            "timeout": 86400,
                            "type": "command",
                        }
                    ],
                }
            },
            indent=2,
        )
    )

    env = clean_env(tmp_home)
    daemon_log = ah_dir / "daemon.log"
    daemon_log_fp = open(daemon_log, "w+")
    procs = []
    pty_master = None
    out_chunks = []

    def cleanup():
        for proc in procs:
            try:
                os.killpg(proc.pid, signal.SIGTERM)
            except Exception:
                try:
                    proc.terminate()
                except Exception:
                    pass
        time.sleep(0.5)
        for proc in procs:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except Exception:
                try:
                    proc.kill()
                except Exception:
                    pass
        if pty_master is not None:
            try:
                os.close(pty_master)
            except OSError:
                pass
        daemon_log_fp.close()
        if args.keep_temp:
            print(f"[cleanup] kept fixture directory: {tmp_root}", flush=True)
        else:
            shutil.rmtree(tmp_root, ignore_errors=True)

    try:
        daemon = subprocess.Popen(
            [binary, *prefix, "daemon", "run"],
            env=env,
            stdout=daemon_log_fp,
            stderr=daemon_log_fp,
            start_new_session=True,
        )
        procs.append(daemon)
        sock_path = ah_dir / "daemon.sock"
        wait_for("isolated daemon ready", lambda: sock_path.exists(), timeout=15)
        status = run_detached_cli(binary, prefix, ["daemon", "status"], env)
        print(f"[daemon]\n{status.stdout.strip()}", flush=True)

        # Register a supervised child session (codex) in idle state.
        child_env = env.copy()
        child_env["CODEX_THREAD_ID"] = CHILD_SID
        r1 = run_detached_cli(
            binary,
            prefix,
            ["__agent-hook", "codex", "turn-start"],
            child_env,
            stdin_text=json.dumps(
                {
                    "session_id": CHILD_SID,
                    "cwd": str(workdir),
                    "hook_event_name": "UserPromptSubmit",
                    "prompt": "live verification child",
                }
            ),
        )
        r2 = run_detached_cli(
            binary,
            prefix,
            ["__agent-hook", "codex", "turn-end"],
            child_env,
            stdin_text=json.dumps(
                {
                    "session_id": CHILD_SID,
                    "cwd": str(workdir),
                    "hook_event_name": "Stop",
                }
            ),
        )
        if r1.returncode != 0 or r2.returncode != 0:
            raise RuntimeError(f"Failed to register child session: r1={r1.returncode} r2={r2.returncode}")

        # Launch real agy supervisor in a PTY.
        prompt = (
            "You are running an automated AskHuman verification test. Follow these exact steps:\n"
            f"1. Run command: `{prefix_shell} agents adopt codex:{CHILD_SID} --json`\n"
            "2. Run command `sleep 120` with WaitMsBeforeAsync=500 so it continues in the background.\n"
            "3. Once `sleep 120` is running as a background task, reply ONLY with `PARKED_READY` and stop calling tools. Do NOT kill `sleep 120`.\n"
            f"4. Whenever you later receive an `[AskHuman Inbox]` message, run `{prefix_shell} agents inbox --json`, "
            f"then for each pending request run `{prefix_shell} agents reply <requestId> -o 1`, "
            "then reply ONLY `REPLIED:<requestId>` and stop calling tools (keep `sleep 120` running)."
        )
        print("[agy] launching real agy CLI...", flush=True)
        agy_proc, pty_master, out_chunks = spawn_pty_agy(agy_bin, workdir, env, prompt)
        procs.append(agy_proc)

        dismiss_stage = [0]

        def agy_parked():
            if out_chunks:
                tail = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", "".join(out_chunks)[-1200:])
                if dismiss_stage[0] == 0 and ("[Next]" in tail or "enter Confirm" in tail):
                    try:
                        os.write(pty_master, b"\r")
                        dismiss_stage[0] = 1
                        print("[agy] dismissed first-run theme prompt", flush=True)
                        time.sleep(0.8)
                    except OSError:
                        pass
                elif dismiss_stage[0] == 1 and "[Done]" in tail:
                    try:
                        os.write(pty_master, b"\x1b[B")
                        time.sleep(0.2)
                        os.write(pty_master, b"\x1b[C")
                        time.sleep(0.2)
                        os.write(pty_master, b"\r")
                        dismiss_stage[0] = 2
                        print("[agy] dismissed first-run ToS prompt", flush=True)
                        time.sleep(1.0)
                    except OSError:
                        pass
                elif dismiss_stage[0] == 2 and "Yes, I trust this folder" in tail:
                    try:
                        os.write(pty_master, b"\r")
                        dismiss_stage[0] = 3
                        print("[agy] dismissed workspace trust prompt", flush=True)
                        time.sleep(0.8)
                    except OSError:
                        pass
            sess = find_session(binary, prefix, env, "antigravity")
            if not sess:
                return None
            child = find_session(binary, prefix, env, "codex")
            adopted = child and child.get("supervisorSessionId") == sess["sessionId"]
            if adopted and sess.get("quiescence") == "parkedOnBackground":
                return sess
            return None

        sup = wait_for("agy adopted child and parkedOnBackground", agy_parked, timeout=120)
        sup_sid = sup["sessionId"]
        parked_at = time.time()
        print(
            f"[agy] PARKED sid={sup_sid} state={sup['state']} quiescence={sup['quiescence']}",
            flush=True,
        )

        # Scenario 1: blocking child ask while parked on sleep 120.
        print("\n=== Scenario 1: Blocking child ask while parked on sleep 120 ===", flush=True)
        t1 = time.time()
        res1 = run_detached_cli(
            binary,
            prefix,
            ["-q", "Live E2E Test 1: Approve parked wake?", "-o!", "Approve", "-o", "Deny"],
            child_env,
            timeout=90,
        )
        elapsed1 = time.time() - t1
        print(
            f"[scenario1] rc={res1.returncode} latency={elapsed1:.2f}s (since parked: {time.time() - parked_at:.1f}s)",
            flush=True,
        )
        if res1.returncode != 0 or "Approve" not in res1.stdout:
            raise AssertionError(
                f"Scenario 1 failed: rc={res1.returncode} stdout={res1.stdout!r} stderr={res1.stderr!r}"
            )
        if time.time() - parked_at >= 110:
            raise AssertionError("Scenario 1 did not wake before the 120s background task expired")

        sup_again = wait_for(
            "agy re-parked on sleep 120",
            lambda: (
                s
                if (s := find_session(binary, prefix, env, "antigravity"))
                and s.get("quiescence") == "parkedOnBackground"
                else None
            ),
            timeout=60,
        )
        print(
            f"[agy] RE-PARKED state={sup_again['state']} quiescence={sup_again['quiescence']}",
            flush=True,
        )

        # Scenario 2: force registry idle while still parked on sleep 120 (backstop parity check).
        print("\n=== Scenario 2: force_idle while still parked on sleep 120 ===", flush=True)
        send_force_idle(binary, sock_path, sup_sid)
        sup_idle = wait_for(
            "agy state==idle while quiescence==parkedOnBackground",
            lambda: (
                s
                if (s := find_session(binary, prefix, env, "antigravity"))
                and s.get("state") == "idle"
                and s.get("quiescence") == "parkedOnBackground"
                else None
            ),
            timeout=10,
        )
        print(
            f"[scenario2] forced state={sup_idle['state']} quiescence={sup_idle['quiescence']}",
            flush=True,
        )
        t2 = time.time()
        res2 = run_detached_cli(
            binary,
            prefix,
            ["-q", "Live E2E Test 2: Approve idle+parked parity?", "-o!", "Approve", "-o", "Deny"],
            child_env,
            timeout=90,
        )
        elapsed2 = time.time() - t2
        print(
            f"[scenario2] rc={res2.returncode} latency={elapsed2:.2f}s (since parked: {time.time() - parked_at:.1f}s)",
            flush=True,
        )
        if res2.returncode != 0 or "Approve" not in res2.stdout:
            raise AssertionError(
                f"Scenario 2 failed: rc={res2.returncode} stdout={res2.stdout!r} stderr={res2.stderr!r}"
            )
        if time.time() - parked_at >= 115:
            raise AssertionError("Scenario 2 did not wake before the 120s background task expired")

        # Verify structured daemon.log wake entries.
        daemon_log_fp.flush()
        wake_lines = [
            line
            for line in daemon_log.read_text(errors="replace").splitlines()
            if "collab wake:" in line
        ]
        print("\n=== daemon.log collab wake lines ===", flush=True)
        for line in wake_lines:
            print("  " + line, flush=True)
        delivered = [
            line
            for line in wake_lines
            if "state=Parked" in line and "outcome=delivered(antigravityLs)" in line
        ]
        if len(delivered) < 2:
            raise AssertionError(
                f"Expected >= 2 state=Parked delivered(antigravityLs) wake logs, got {len(delivered)}"
            )
        if any("stateChanged" in line for line in wake_lines):
            raise AssertionError(f"Unexpected stateChanged rejection in wake logs: {wake_lines}")

        print(
            f"\nPASS: {len(delivered)} live parked antigravityLs wakes confirmed.",
            flush=True,
        )
        return 0
    except Exception:
        daemon_log_fp.flush()
        print("\n=== daemon.log tail ===", file=sys.stderr, flush=True)
        print(
            "\n".join(daemon_log.read_text(errors="replace").splitlines()[-80:]),
            file=sys.stderr,
            flush=True,
        )
        print("=== agents list ===", file=sys.stderr, flush=True)
        print(json.dumps(agents_list(binary, prefix, env), indent=2), file=sys.stderr, flush=True)
        if out_chunks:
            joined = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", "".join(out_chunks))
            print("=== agy PTY tail ===", file=sys.stderr, flush=True)
            print(joined[-1500:], file=sys.stderr, flush=True)
        raise
    finally:
        cleanup()


if __name__ == "__main__":
    raise SystemExit(main())
