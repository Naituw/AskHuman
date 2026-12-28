#!/usr/bin/env python3
"""
Live supervised Stop verification in an isolated --internal-system-fixture-v2 home.

1. A real agy finishes with fullyIdle=true and a working Codex child. Confirming
   Stop releases via idleWake within 20 seconds of adoption, leaving the
   supervisor idle and waitingChildren. No background task or forced idle.
2. A human InterjectSubmit wakes it via antigravityLs. Verify the model's
   finished response and a fresh Stop release. A blocking child ask then wakes
   it through the same transport. Check inbox/reply calls and the child's answer.

Leave two ordering checks to Rust unit tests:
3. P1-1 needs a pending child pointer at the instant a --no-reply note is
   acknowledged. The live inbox wake can consume the pointer first.
4. P1-2 needs a Lossless human entry after the last PreInvocation and before
   natural Stop. A revisioned queue edit can force hook delivery, but the
   live client cannot fence the last PreInvocation against Stop.

Usage:
  python3 scripts/antigravity-supervised-stop-e2e.py [--binary PATH] [--agy PATH] [--keep-temp]
"""

import argparse
import fcntl
import json
import os
import pty
import re
import select
import shlex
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
CHILD_SID = "01990000-0000-7000-8000-000000000002"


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
            r"^(ASKHUMAN_|CODEX_|CLAUDE_|CLAUDECODE$|CURSOR_|GROK_|PI_|ANTIGRAVITY_|DSH_|REX_|TMUX)",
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


def send_human_steer(binary: str, sock_path: Path, session_id: str) -> None:
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.settimeout(15)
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
        with sock.makefile("rb") as reader:
            ack = json.loads(reader.readline())
            if ack["type"] != "helloAck" or ack["status"] != "ok":
                raise RuntimeError(f"Fixture handshake failed: {ack}")
            msg = {
                "type": "interjectSubmit",
                "session_id": session_id,
                "text": "Reply only HUMAN_STEER_OK_1. Do not use tools or touch the child.",
            }
            sock.sendall((json.dumps(msg) + "\n").encode())
            reply = json.loads(reader.readline())
            receipt = reply.get("result", {}).get("Ok", {})
            delivery = receipt.get("delivery", {})
            if not (
                reply["type"] == "agentMessage"
                and receipt.get("status") == "accepted"
                and delivery.get("status") in ("delivered", "nativeQueued")
                and delivery.get("transport") == "antigravityLs"
            ):
                raise AssertionError(f"Expected native human wake, got {reply}")
            print(f"[human] {delivery}", flush=True)
    finally:
        sock.close()


def responses(transcript: Path) -> list:
    """Read only completed model steps, excluding prompt echoes and tool output."""
    if not transcript.exists():
        return []
    steps = []
    with transcript.open() as stream:
        for line in stream:
            if not line.endswith("\n"):
                break  # The live writer is still appending this record.
            step = json.loads(line)
            if step.get("type") == "PLANNER_RESPONSE" and step.get("status") == "DONE":
                steps.append(step)
    return steps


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
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        res = fn()
        if res and time.monotonic() <= deadline:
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
    if "unidentifiedCaller" in res.stdout or "unidentifiedCaller" in res.stderr:
        raise RuntimeError(
            f"Detached caller verification failed (leaked agent env?): {res.stdout or res.stderr}"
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
        description="Live E2E verification for Antigravity supervised Stop and idle wake."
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
        print("SKIP: Antigravity supervised-stop E2E requires POSIX PTY and Unix sockets.")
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
    tmp_root = Path(tempfile.mkdtemp(dir=tmp_base, prefix="ah-agy-stop-"))
    tmp_home = tmp_root / "h"
    workdir = tmp_root / "w"
    tmp_home.mkdir()
    workdir.mkdir()
    # A binary living inside `.askhuman-dev/bin/` auto-detects its sibling workspace manifest
    # and rejects `--internal-system-fixture-v2` with a different HOME; stage a copy inside
    # the isolated temp dir so Dev Instance binaries work directly.
    binary_path = Path(binary)
    if (binary_path.parent.parent / "workspace.json").exists():
        staged = tmp_root / "AskHuman"
        shutil.copy2(binary_path, staged)
        os.chmod(staged, 0o755)
        binary = str(staged)
    prefix = ["--development-capabilities", "--internal-system-fixture-v2", str(tmp_home), "--"]
    prefix_shell = shlex.join([binary, *prefix])
    print(f"[setup] binary={binary}", flush=True)
    print(f"[setup] agy={agy_bin}", flush=True)
    print(f"[setup] fixture_home={tmp_home}", flush=True)

    # Configure isolated AskHuman daemon: collaboration auto-allowed, no GUI/tray/IM side effects.
    ah_dir = tmp_home / ".askhuman"
    ah_dir.mkdir(mode=0o700)
    (ah_dir / "stop-preferences.json").write_text(json.dumps({"antigravity": True}))
    (ah_dir / "config.json").write_text(
        json.dumps(
            {
                "experimental": {"agentNotes": True},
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
        json.dumps({"name": "askhuman", "description": "isolated supervised Stop verification"})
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
                            "command": f"{prefix_shell} __stop-hook antigravity track confirm",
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
    ready_fd = None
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
        if ready_fd is not None:
            os.close(ready_fd)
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

        # Gate only the foreground adopt command so even a fast model cannot
        # race child registration. The FIFO contains one line and starts no task.
        ready = workdir / "child-ready"
        os.mkfifo(ready)
        ready_fd = os.open(ready, os.O_RDWR)
        prompt = (
            "Automated AskHuman verification. Never start background tasks. "
            "Run this exact foreground command once with WaitMsBeforeAsync=30000:\n"
            f"read ready < {shlex.quote(str(ready))} && {prefix_shell} agents adopt codex:{CHILD_SID} --json\n"
            "After success reply only SUPERVISED_READY and finish your turn. Do not wait for the child. "
            "On a later [AskHuman Inbox] notification, run these two foreground commands in order:\n"
            f"{prefix_shell} agents inbox --json\n"
            f"{prefix_shell} agents reply <requestId> -o 1\n"
            "Substitute the actual pending request ID from inbox. Then finish your turn."
        )
        print("[agy] launching real agy CLI...", flush=True)
        agy_proc, pty_master, out_chunks = spawn_pty_agy(agy_bin, workdir, env, prompt)
        procs.append(agy_proc)

        dismiss_stage = [0]

        def agy_registered():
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
            return find_session(binary, prefix, env, "antigravity")

        sup = wait_for("agy registered", agy_registered, timeout=120)
        sid = sup["sessionId"]
        tag = f"sup=antigravity:{sup['shortId']} "
        transcript = agy_dir / "brain" / sid / ".system_generated/logs/transcript_full.jsonl"
        print(f"[agy] registered {sid}", flush=True)

        child_env = env.copy()
        child_env["CODEX_THREAD_ID"] = CHILD_SID
        start = run_detached_cli(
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
        if start.returncode:
            raise RuntimeError(f"Child registration failed: {start.stderr}")

        def sessions():
            return {row["sessionId"]: row for row in agents_list(binary, prefix, env)}

        wait_for(
            "Codex child working before adoption",
            lambda: sessions().get(CHILD_SID, {}).get("state") == "working",
            timeout=10,
            interval=0.2,
        )

        def supervised(idle=False):
            rows = sessions()
            child = rows.get(CHILD_SID, {})
            parent = rows.get(sid, {})
            return (
                child.get("state") == "working"
                and child.get("supervisorSessionId") == sid
                and (not idle or (
                    parent.get("state") == "idle"
                    and parent.get("quiescence") == "waitingChildren"
                ))
            )

        def logged(offset, *parts):
            with daemon_log.open("rb") as stream:
                stream.seek(offset)
                for raw in stream:
                    line = raw.decode(errors="replace")
                    if tag in line and all(part in line for part in parts):
                        return line.strip()
            return None

        def await_release(label, offset, since, budget=20):
            def released():
                line = logged(offset, "collab stop: released", "mode=idleWake wake=antigravityLs")
                return line if line and supervised(idle=True) else None

            line = wait_for(
                f"{label} idle + waitingChildren and Stop release",
                released,
                timeout=max(1.0, budget - (time.monotonic() - since)),
                interval=0.2,
            )
            print(f"[{label}] {time.monotonic() - since:.2f}s {line}", flush=True)

        offset = daemon_log.stat().st_size
        os.write(ready_fd, b"ready\n")
        wait_for("working child adopted by agy", supervised, timeout=90, interval=0.2)
        await_release("initial", offset, time.monotonic(), budget=20)

        # Require fresh evidence for each wake, even if a working transition
        # was too short to observe through agents list.
        before = len(responses(transcript))
        offset = daemon_log.stat().st_size
        since = time.monotonic()
        send_human_steer(binary, sock_path, sid)
        await_release("human", offset, since, budget=60)
        wait_for(
            "finished human steer response",
            lambda: any(
                "HUMAN_STEER_OK_1" in step.get("content", "")
                for step in responses(transcript)[before:]
            ),
            timeout=5,
        )

        # The detached CLI blocks for its answer while the PTY reader and
        # supervisor run independently. No default option can auto-approve.
        before = len(responses(transcript))
        offset = daemon_log.stat().st_size
        since = time.monotonic()
        token = "CHILD_ASK_APPROVED_2"
        answer = run_detached_cli(
            binary, prefix,
            ["-q", "Supervisor, select option 1 to approve.", "-o", token, "-o", "Deny"],
            child_env, timeout=90,
        )
        if answer.returncode != 0 or token not in answer.stdout:
            raise AssertionError(
                f"Child ask failed: rc={answer.returncode} stdout={answer.stdout!r} stderr={answer.stderr!r}"
            )
        wake = wait_for(
            "native idle inbox wake",
            lambda: logged(offset, "collab wake:", "state=Idle ", "outcome=delivered(antigravityLs)")
            or logged(offset, "collab wake:", "state=Idle ", "outcome=nativeQueued(antigravityLs)"),
            timeout=5,
        )
        print(f"[child] {time.monotonic() - since:.2f}s {wake}", flush=True)

        def inbox_then_reply():
            commands = [
                call["args"]["CommandLine"]
                for step in responses(transcript)[before:]
                for call in step.get("tool_calls", [])
                if call.get("name") == "run_command"
            ]
            return re.search(r"\bagents\s+inbox\b.*\bagents\s+reply\b", "\n".join(commands), re.S)

        wait_for("agy agents inbox followed by agents reply", inbox_then_reply, timeout=10)
        print("PASS: supervised Stop released, human steer answered and child ask approved.", flush=True)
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
