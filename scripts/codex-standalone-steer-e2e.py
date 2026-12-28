#!/usr/bin/env python3
"""
Isolated live E2E verification for Codex CLI steering and fallback against
AskHuman's sanctioned `--internal-system-fixture-v2` mode.

Runs a real isolated `codex app-server` alongside a real standalone `codex` CLI
process and an isolated candidate `AskHuman` daemon without touching the user's
system `~/.askhuman` daemon or mutating `~/.codex`:
  1. Working standalone `codex` CLI while `codex app-server` reports
     `thread/read -> status.type == "notLoaded"` and `turns/list -> ["interrupted"]`:
     - `agents send --no-wake --dry-run --json` plans `losslessHook` (not `stateChanged`)
     - `agents send --no-wake --json` queues `hookQueued` / `losslessHook`
     - the running standalone `codex` receives the injected token via `PostToolUse`
       and echoes it verbatim in its final response
  2. Hosted `idle` thread on the same real `codex app-server` with stale `Working`
     hooks still refuses `--no-wake` (`stateChanged` on dry-run, `notWorking` on
     send) with zero orphan hooks queued.
  3. Hosted `active` thread on the same real `codex app-server` with a mismatched
     `activeTurnId` refuses `--no-wake` (`stateChanged` on dry-run, `notWorking`
     on send) with zero steer sent and zero orphan hooks queued, while matching
     `activeTurnId` plans `codexCli`.

Usage:
  python3 scripts/codex-standalone-steer-e2e.py [--binary PATH] [--codex PATH] [--model MODEL] [--keep-temp]
"""

import argparse
import base64
import hashlib
import json
import os
import re
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
STEER_TOKEN = "LIVE_CODEX_STEER_OK_4291"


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


def detect_default_model() -> str:
    config_path = Path.home() / ".codex/config.toml"
    if config_path.is_file():
        for line in config_path.read_text(errors="replace").splitlines():
            match = re.match(r'^\s*model\s*=\s*"([^"]+)"', line)
            if match:
                return match.group(1)
    return "gpt-5.4"


def clean_env(tmp_home: Path) -> dict:
    env = os.environ.copy()
    env["HOME"] = str(tmp_home)
    env["CODEX_HOME"] = str(tmp_home / ".codex")
    for key in list(env.keys()):
        if re.match(
            r"^(ASKHUMAN_|CLAUDECODE$|CLAUDE_|CURSOR_|DSH_|GROK_|PI_|ANTIGRAVITY_|REX_|TMUX)",
            key,
        ):
            env.pop(key, None)
    for key in list(env.keys()):
        if key.startswith("CODEX_") and key != "CODEX_HOME":
            env.pop(key, None)
    return env


def run_detached_cli(
    binary: str,
    prefix: list,
    args: list,
    env: dict,
    stdin_text=None,
    timeout: int = 25,
) -> subprocess.CompletedProcess:
    """Double-fork so an outer host agent is never in the CLI's process ancestry."""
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


def codex_trusted_hash(event_name: str, command: str, timeout: int) -> str:
    payload = {
        "event_name": event_name,
        "hooks": [
            {
                "async": False,
                "command": command,
                "timeout": timeout,
                "type": "command",
            }
        ],
    }
    serialized = json.dumps(payload, separators=(",", ":"), sort_keys=True, ensure_ascii=False)
    return "sha256:" + hashlib.sha256(serialized.encode()).hexdigest()


class UnixWebSocket:
    """Minimal RFC 6455 client over a Unix domain socket (stdlib only)."""

    def __init__(self, sock_path: Path, timeout: float = 10.0):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(timeout)
        self.sock.connect(str(sock_path))
        self.buf = bytearray()
        key = base64.b64encode(os.urandom(16)).decode()
        req = (
            "GET / HTTP/1.1\r\n"
            "Host: localhost\r\n"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\n"
            "Sec-WebSocket-Version: 13\r\n\r\n"
        )
        self.sock.sendall(req.encode())
        while b"\r\n\r\n" not in self.buf:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise RuntimeError("EOF during websocket handshake")
            self.buf.extend(chunk)
        header_end = self.buf.index(b"\r\n\r\n") + 4
        header = bytes(self.buf[:header_end]).decode(errors="replace")
        del self.buf[:header_end]
        if " 101 " not in header.splitlines()[0]:
            raise RuntimeError(f"websocket upgrade rejected: {header}")

    def _recv_exact(self, n: int) -> bytes:
        while len(self.buf) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise RuntimeError("EOF reading websocket frame")
            self.buf.extend(chunk)
        out = bytes(self.buf[:n])
        del self.buf[:n]
        return out

    def send_text(self, text: str) -> None:
        payload = text.encode()
        mask = os.urandom(4)
        header = bytearray([0x81])
        length = len(payload)
        if length < 126:
            header.append(0x80 | length)
        elif length < 65536:
            header.append(0x80 | 126)
            header.extend(struct.pack("!H", length))
        else:
            header.append(0x80 | 127)
            header.extend(struct.pack("!Q", length))
        header.extend(mask)
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        self.sock.sendall(bytes(header) + masked)

    def recv_text(self) -> str:
        while True:
            b1, b2 = self._recv_exact(2)
            opcode = b1 & 0x0F
            masked = bool(b2 & 0x80)
            length = b2 & 0x7F
            if length == 126:
                length = struct.unpack("!H", self._recv_exact(2))[0]
            elif length == 127:
                length = struct.unpack("!Q", self._recv_exact(8))[0]
            mask = self._recv_exact(4) if masked else None
            data = self._recv_exact(length)
            if mask:
                data = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
            if opcode == 0x09:
                self._send_pong(data)
                continue
            if opcode == 0x08:
                raise RuntimeError("websocket closed by peer")
            if opcode == 0x01:
                return data.decode()

    def _send_pong(self, payload: bytes) -> None:
        mask = os.urandom(4)
        header = bytes([0x8A, 0x80 | len(payload)]) + mask
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        self.sock.sendall(header + masked)

    def rpc(self, req_id: int, method: str, params: dict) -> dict:
        self.send_text(
            json.dumps(
                {"jsonrpc": "2.0", "id": req_id, "method": method, "params": params}
            )
        )
        while True:
            msg = json.loads(self.recv_text())
            if msg.get("id") == req_id:
                return msg

    def notify(self, method: str, params=None) -> None:
        body = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            body["params"] = params
        self.send_text(json.dumps(body))

    def close(self) -> None:
        try:
            mask = os.urandom(4)
            self.sock.sendall(bytes([0x88, 0x80]) + mask)
        except Exception:
            pass
        try:
            self.sock.close()
        except Exception:
            pass


def app_server_session(sock_path: Path) -> UnixWebSocket:
    ws = UnixWebSocket(sock_path, timeout=10.0)
    resp = ws.rpc(
        1,
        "initialize",
        {
            "clientInfo": {"name": "askhuman-codex-e2e", "version": "0.1.0"},
            "capabilities": {"experimentalApi": True},
        },
    )
    if "error" in resp:
        raise RuntimeError(f"app-server initialize failed: {resp}")
    ws.notify("initialized")
    return ws


def setup_fixture(tmp_home: Path, binary: str, prefix: list, auth_src: Path, model: str) -> Path:
    ah_dir = tmp_home / ".askhuman"
    ah_dir.mkdir(mode=0o700, exist_ok=True)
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

    codex_home = tmp_home / ".codex"
    codex_home.mkdir(parents=True, exist_ok=True)
    (codex_home / "app-server-control").mkdir(parents=True, exist_ok=True)

    auth_dst = codex_home / "auth.json"
    shutil.copyfile(auth_src, auth_dst)
    os.chmod(auth_dst, 0o600)

    prefix_str = " ".join(f'"{part}"' for part in prefix)
    base_cmd = f'"{binary}" {prefix_str}'

    hook_specs = [
        ("SessionStart", "session_start", f"{base_cmd} __agent-hook codex session-start", 600),
        ("UserPromptSubmit", "user_prompt_submit", f"{base_cmd} __agent-hook codex turn-start", 600),
        ("PreToolUse", "pre_tool_use", f"{base_cmd} __agent-hook codex activity", 86400),
        ("PostToolUse", "post_tool_use", f"{base_cmd} __agent-hook codex activity", 600),
        ("Interrupt", "interrupt", f"{base_cmd} __agent-hook codex turn-end", 3),
        ("SessionEnd", "session_end", f"{base_cmd} __agent-hook codex session-end", 3),
        ("Stop", "stop", f"{base_cmd} __stop-hook codex track", 600),
    ]

    hooks_obj = {"hooks": {}}
    trust_lines = []
    hooks_path = codex_home / "hooks.json"

    for event_key, label, cmd, timeout in hook_specs:
        entry = {"type": "command", "command": cmd}
        if timeout != 600:
            entry["timeout"] = timeout
        hooks_obj["hooks"][event_key] = [{"hooks": [entry]}]
        digest = codex_trusted_hash(label, cmd, timeout)
        trust_lines.append(
            f'[hooks.state."{hooks_path}:{label}:0:0"]\ntrusted_hash = "{digest}"\n'
        )

    hooks_path.write_text(json.dumps(hooks_obj, indent=2) + "\n")
    (codex_home / "config.toml").write_text(
        f'model = "{model}"\n'
        'model_reasoning_effort = "low"\n'
        "\n[hooks]\n\n[hooks.state]\n\n"
        + "\n".join(trust_lines)
    )
    return codex_home


def assert_zero_queued_hooks(tmp_home: Path, session_id: str) -> None:
    interject_path = tmp_home / ".askhuman/state/interject.json"
    if not interject_path.exists():
        return
    data = json.loads(interject_path.read_text())
    entries = (data.get("sessions") or {}).get(session_id) or []
    assert isinstance(entries, list), f"unexpected interject sessions shape for {session_id}: {entries!r}"
    assert len(entries) == 0, f"orphan hook queued for {session_id}: {entries}"


def wait_for_agent_record(
    tmp_home: Path,
    session_id: str,
    expected_state: str,
    expected_turn_id=None,
    timeout: float = 10.0,
) -> dict:
    """Wait until the daemon persists the expected registry state and turn identity."""
    agents_path = tmp_home / ".askhuman/agents.json"
    deadline = time.time() + timeout
    last_record = None
    while time.time() < deadline:
        if agents_path.exists():
            try:
                data = json.loads(agents_path.read_text())
                for rec in data.get("active", []):
                    if rec.get("kind") == "codex" and rec.get("sessionId") == session_id:
                        last_record = rec
                        state_ok = rec.get("state") == expected_state
                        turn_ok = (
                            expected_turn_id is None
                            or rec.get("activeTurnId") == expected_turn_id
                        )
                        if state_ok and turn_ok:
                            return rec
            except Exception:
                pass
        time.sleep(0.1)
    raise RuntimeError(
        f"timed out waiting for codex:{session_id} state={expected_state} "
        f"turn={expected_turn_id!r}; last_record={last_record!r}"
    )


def parse_args():
    parser = argparse.ArgumentParser(
        description="Live E2E verification for standalone and hosted Codex CLI steering."
    )
    parser.add_argument(
        "--binary",
        default=str(default_binary()),
        help="Path to the AskHuman binary to verify.",
    )
    parser.add_argument(
        "--codex",
        default=shutil.which("codex") or str(Path.home() / ".local/bin/codex"),
        help="Path to the Codex CLI (`codex`) binary.",
    )
    parser.add_argument(
        "--model",
        default=detect_default_model(),
        help="Model name to configure in the isolated Codex fixture.",
    )
    parser.add_argument(
        "--keep-temp",
        action="store_true",
        help="Keep the temporary fixture directory after exit for post-mortem inspection.",
    )
    return parser.parse_args()


def main() -> int:
    if sys.platform == "win32":
        print("SKIP: Codex standalone steer E2E requires POSIX Unix sockets.")
        return 0

    args = parse_args()
    binary = str(Path(args.binary).expanduser().resolve())
    codex_bin = str(Path(args.codex).expanduser().resolve())
    auth_src = Path.home() / ".codex/auth.json"
    if not os.access(binary, os.X_OK):
        raise SystemExit(f"AskHuman binary is not executable: {binary}")
    if not os.access(codex_bin, os.X_OK):
        raise SystemExit(f"Codex CLI binary is not executable: {codex_bin}")
    if not auth_src.is_file():
        raise SystemExit(f"Missing Codex auth file for live verification: {auth_src}")

    # Resolve `/tmp` to canonical `/private/tmp` on macOS so Codex hook trust keys match,
    # while keeping socket paths comfortably under SUN_LEN (104 bytes).
    tmp_base = "/tmp" if sys.platform == "darwin" else tempfile.gettempdir()
    tmp_home = Path(tempfile.mkdtemp(prefix="ah-codex-", dir=tmp_base)).resolve()
    workdir = tmp_home / "work"
    workdir.mkdir()
    prefix = ["--development-capabilities", "--internal-system-fixture-v2", str(tmp_home), "--"]
    env = clean_env(tmp_home)

    print(f"[setup] binary={binary}", flush=True)
    print(f"[setup] codex={codex_bin} model={args.model}", flush=True)
    print(f"[setup] fixture_home={tmp_home}", flush=True)

    procs = []
    app_server_log = None
    daemon_log = None

    try:
        codex_home = setup_fixture(tmp_home, binary, prefix, auth_src, args.model)
        control_sock = codex_home / "app-server-control/app-server-control.sock"

        print(f"[1] Starting isolated real codex app-server on {control_sock}", flush=True)
        app_server_log = open(tmp_home / "app-server.log", "w")
        app_server_proc = subprocess.Popen(
            [codex_bin, "app-server", "--listen", f"unix://{control_sock}"],
            env=env,
            cwd=str(workdir),
            stdout=app_server_log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        procs.append(app_server_proc)

        deadline = time.time() + 15
        while time.time() < deadline:
            if control_sock.exists():
                try:
                    ws = app_server_session(control_sock)
                    loaded = ws.rpc(2, "thread/loaded/list", {})
                    ws.close()
                    print(f"    app-server ready: loaded={loaded.get('result')}", flush=True)
                    break
                except Exception:
                    pass
            time.sleep(0.2)
        else:
            raise RuntimeError("timed out waiting for isolated codex app-server")

        print(f"[2] Starting isolated AskHuman daemon in {tmp_home}", flush=True)
        daemon_log = open(tmp_home / "daemon-stderr.log", "w")
        daemon_proc = subprocess.Popen(
            [binary, *prefix, "daemon", "run"],
            env=env,
            cwd=str(workdir),
            stdout=daemon_log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        procs.append(daemon_proc)

        sock_path = tmp_home / ".askhuman/daemon.sock"
        deadline = time.time() + 15
        while time.time() < deadline:
            if sock_path.exists():
                res = run_detached_cli(binary, prefix, ["agents", "list", "--json"], env)
                if res.returncode == 0:
                    print("    AskHuman daemon ready", flush=True)
                    break
            time.sleep(0.3)
        else:
            daemon_log.flush()
            tail = (tmp_home / "daemon-stderr.log").read_text(errors="replace")[-1000:]
            raise RuntimeError(f"timed out waiting for isolated AskHuman daemon:\n{tail}")

        # --- Test A: Working standalone `codex exec` ---
        print("[3] Test A: Launching real standalone `codex exec` (unhosted, non-Rex)", flush=True)
        prompt = (
            "First run the shell command `sleep 10 && echo STEP1_DONE`. "
            "After that command finishes, reply concisely with STEP1_DONE and also echo verbatim "
            "any additional instructions or LIVE_CODEX_STEER token delivered to you during this turn."
        )
        codex_proc = subprocess.Popen(
            [
                codex_bin,
                "exec",
                "--dangerously-bypass-approvals-and-sandbox",
                "--skip-git-repo-check",
                "-C",
                str(workdir),
                prompt,
            ],
            env=env,
            cwd=str(workdir),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
        )
        procs.append(codex_proc)

        sid = None
        deadline = time.time() + 45
        while time.time() < deadline:
            if codex_proc.poll() is not None:
                out, err = codex_proc.communicate()
                raise RuntimeError(
                    f"codex exited prematurely ({codex_proc.returncode})\nSTDOUT:\n{out}\nSTDERR:\n{err}"
                )
            res = run_detached_cli(binary, prefix, ["agents", "list", "--json"], env)
            if res.returncode == 0 and res.stdout.strip():
                data = json.loads(res.stdout)
                for item in data.get("sessions", []):
                    if item.get("kind") == "codex" and item.get("state") == "working":
                        sid = item["sessionId"]
                        break
            if sid:
                break
            time.sleep(0.4)
        if not sid:
            raise RuntimeError("timed out waiting for standalone codex session to register as working")
        print(f"    live working standalone codex session: {sid}", flush=True)

        ws = app_server_session(control_sock)
        tread = ws.rpc(2, "thread/read", {"threadId": sid, "includeTurns": False})
        tlist = ws.rpc(3, "thread/turns/list", {"threadId": sid})
        ws.close()
        thread_status = (tread.get("result") or {}).get("thread", {}).get("status", {}).get("type")
        turn_statuses = [t.get("status") for t in (tlist.get("result") or {}).get("data", [])]
        print(f"    app-server thread/read status={thread_status} turns/list={turn_statuses}", flush=True)
        assert thread_status == "notLoaded", f"expected notLoaded, got: {tread}"
        assert "interrupted" in turn_statuses, f"expected interrupted turn status from unhosted app-server, got: {tlist}"

        dry = run_detached_cli(
            binary,
            prefix,
            ["agents", "send", f"codex:{sid}", "--no-wake", "--dry-run", "--json", "probe"],
            env,
        )
        assert dry.returncode == 0, f"dry-run failed: {dry.stderr}"
        dry_json = json.loads(dry.stdout)
        print(f"    dry-run: {json.dumps(dry_json)}", flush=True)
        assert dry_json.get("quiescence") == "working", dry_json
        assert dry_json.get("transport") == "losslessHook", dry_json
        assert dry_json.get("reason") is None, dry_json

        msg = (
            f"IMPORTANT SUPERVISOR STEER: Please echo the exact token {STEER_TOKEN} "
            "verbatim in your final reply right after STEP1_DONE."
        )
        sent = run_detached_cli(
            binary,
            prefix,
            ["agents", "send", f"codex:{sid}", "--no-wake", "--json", msg],
            env,
        )
        assert sent.returncode == 0, f"real send failed: {sent.stdout} {sent.stderr}"
        sent_json = json.loads(sent.stdout)
        print(f"    send: {json.dumps(sent_json)}", flush=True)
        delivery = sent_json.get("delivery") or {}
        assert delivery.get("tier") == "losslessHook", sent_json
        assert delivery.get("status") == "hookQueued", sent_json
        assert delivery.get("pending") == 1, sent_json

        codex_stdout, codex_stderr = codex_proc.communicate(timeout=90)
        assert codex_proc.returncode == 0, f"codex failed: {codex_stderr}"
        assert STEER_TOKEN in codex_stdout, (
            f"standalone codex did not echo {STEER_TOKEN}\nSTDOUT:\n{codex_stdout}\nSTDERR:\n{codex_stderr}"
        )
        op_id = sent_json.get("operationId")
        hist = run_detached_cli(
            binary,
            prefix,
            ["agents", "send", "--history", "--session", sid, "--json"],
            env,
        )
        assert hist.returncode == 0, f"send history failed: {hist.stderr}"
        hist_json = json.loads(hist.stdout)
        rows = hist_json.get("entries") or hist_json.get("history") or []
        matched = next((row for row in rows if row.get("id") == op_id), None)
        print(f"    audit row: {json.dumps(matched)}", flush=True)
        assert matched is not None, f"missing audit entry for {op_id}: {hist_json}"
        assert matched.get("consumedHookEvent") == "PostToolUse", (
            f"expected mid-turn PostToolUse consumption (not Stop fallback), got: {matched}"
        )
        print(f"    PASS Test A: standalone codex consumed via PostToolUse and echoed {STEER_TOKEN} live!", flush=True)

        # --- Test B: Hosted idle thread on same real app-server ---
        print("[4] Test B: Hosted idle thread on same codex app-server blocks --no-wake", flush=True)
        ws = app_server_session(control_sock)
        started = ws.rpc(2, "thread/start", {"cwd": str(workdir)})
        hosted_idle_id = (started.get("result") or {}).get("thread", {}).get("id")
        assert hosted_idle_id, f"thread/start failed: {started}"
        hosted_read = ws.rpc(3, "thread/read", {"threadId": hosted_idle_id, "includeTurns": False})
        ws.close()
        hosted_status = (hosted_read.get("result") or {}).get("thread", {}).get("status", {}).get("type")
        assert hosted_status == "idle", f"expected idle, got: {hosted_read}"

        for ev, payload in [
            ("session-start", {"session_id": hosted_idle_id, "cwd": str(workdir), "hook_event_name": "SessionStart"}),
            ("turn-start", {"session_id": hosted_idle_id, "cwd": str(workdir), "hook_event_name": "UserPromptSubmit", "prompt": "stale idle test"}),
        ]:
            hres = run_detached_cli(
                binary, prefix, ["__agent-hook", "codex", ev], env, stdin_text=json.dumps(payload)
            )
            assert hres.returncode == 0, f"hook {ev} failed: {hres.stderr}"
        wait_for_agent_record(tmp_home, hosted_idle_id, "working")

        dry_hosted = run_detached_cli(
            binary,
            prefix,
            ["agents", "send", f"codex:{hosted_idle_id}", "--no-wake", "--dry-run", "--json", "probe"],
            env,
        )
        dry_hosted_json = json.loads(dry_hosted.stdout)
        print(f"    hosted-idle dry-run: {json.dumps(dry_hosted_json)}", flush=True)
        assert dry_hosted_json.get("transport") is None, dry_hosted_json
        assert dry_hosted_json.get("reason") == "stateChanged", dry_hosted_json

        send_hosted = run_detached_cli(
            binary,
            prefix,
            ["agents", "send", f"codex:{hosted_idle_id}", "--no-wake", "--json", "MUST_NOT_QUEUE"],
            env,
        )
        print(f"    hosted-idle send rc={send_hosted.returncode} out={send_hosted.stdout.strip()}", flush=True)
        assert send_hosted.returncode != 0, send_hosted.stdout
        assert "notWorking" in (send_hosted.stdout + send_hosted.stderr), send_hosted.stdout
        assert_zero_queued_hooks(tmp_home, hosted_idle_id)
        print("    PASS Test B: hosted idle thread rejected with zero orphan hooks!", flush=True)

        # --- Test C: Hosted active thread turn-ID mismatch vs match ---
        print("[5] Test C: Hosted active thread enforces native activeTurnId on --no-wake", flush=True)
        ws = app_server_session(control_sock)
        tstart = ws.rpc(2, "thread/start", {"cwd": str(workdir)})
        hosted_active_id = (tstart.get("result") or {}).get("thread", {}).get("id")
        assert hosted_active_id, f"thread/start failed: {tstart}"
        turn_resp = ws.rpc(
            3,
            "turn/start",
            {
                "threadId": hosted_active_id,
                "approvalPolicy": "never",
                "sandboxPolicy": {"type": "dangerFullAccess"},
                "input": [
                    {
                        "type": "text",
                        "text": "Run the shell command `sleep 12 && echo HOSTED_DONE`, then reply HOSTED_DONE.",
                    }
                ],
            },
        )
        real_turn_id = (turn_resp.get("result") or {}).get("turn", {}).get("id")
        assert real_turn_id, f"turn/start failed: {turn_resp}"
        # Wait briefly until app-server reports active + inProgress turn.
        active_ok = False
        for req_id in range(4, 24):
            tr = ws.rpc(req_id, "thread/read", {"threadId": hosted_active_id, "includeTurns": False})
            st = (tr.get("result") or {}).get("thread", {}).get("status", {}).get("type")
            if st == "active":
                active_ok = True
                break
            time.sleep(0.25)
        ws.close()
        assert active_ok, f"hosted active thread never reached status=active: {hosted_active_id}"
        print(f"    hosted active thread={hosted_active_id} real_turn_id={real_turn_id}", flush=True)

        # Register stale Working hooks pointing at an older turn ID.
        for ev, payload in [
            ("session-start", {"session_id": hosted_active_id, "cwd": str(workdir), "hook_event_name": "SessionStart"}),
            (
                "turn-start",
                {
                    "session_id": hosted_active_id,
                    "cwd": str(workdir),
                    "hook_event_name": "UserPromptSubmit",
                    "turn_id": "stale-prior-turn-id",
                    "prompt": "old turn",
                },
            ),
        ]:
            hres = run_detached_cli(
                binary, prefix, ["__agent-hook", "codex", ev], env, stdin_text=json.dumps(payload)
            )
            assert hres.returncode == 0, f"hook {ev} failed: {hres.stderr}"
        wait_for_agent_record(tmp_home, hosted_active_id, "working", "stale-prior-turn-id")

        dry_mismatch = run_detached_cli(
            binary,
            prefix,
            ["agents", "send", f"codex:{hosted_active_id}", "--no-wake", "--dry-run", "--json", "probe"],
            env,
        )
        dry_mismatch_json = json.loads(dry_mismatch.stdout)
        print(f"    hosted-active mismatch dry-run: {json.dumps(dry_mismatch_json)}", flush=True)
        assert dry_mismatch_json.get("transport") is None, dry_mismatch_json
        assert dry_mismatch_json.get("reason") == "stateChanged", dry_mismatch_json

        send_mismatch = run_detached_cli(
            binary,
            prefix,
            ["agents", "send", f"codex:{hosted_active_id}", "--no-wake", "--json", "MUST_NOT_STEER_REPLACEMENT"],
            env,
        )
        print(
            f"    hosted-active mismatch send rc={send_mismatch.returncode} out={send_mismatch.stdout.strip()}",
            flush=True,
        )
        assert send_mismatch.returncode != 0, send_mismatch.stdout
        assert "notWorking" in (send_mismatch.stdout + send_mismatch.stderr), send_mismatch.stdout
        assert_zero_queued_hooks(tmp_home, hosted_active_id)

        # Now report the real active turn_id and confirm --no-wake --dry-run plans codexCli.
        hmatch = run_detached_cli(
            binary,
            prefix,
            ["__agent-hook", "codex", "turn-start"],
            env,
            stdin_text=json.dumps(
                {
                    "session_id": hosted_active_id,
                    "cwd": str(workdir),
                    "hook_event_name": "UserPromptSubmit",
                    "turn_id": real_turn_id,
                    "prompt": "real active turn",
                }
            ),
        )
        assert hmatch.returncode == 0, hmatch.stderr
        wait_for_agent_record(tmp_home, hosted_active_id, "working", real_turn_id)
        dry_match = run_detached_cli(
            binary,
            prefix,
            ["agents", "send", f"codex:{hosted_active_id}", "--no-wake", "--dry-run", "--json", "probe"],
            env,
        )
        dry_match_json = json.loads(dry_match.stdout)
        print(f"    hosted-active match dry-run: {json.dumps(dry_match_json)}", flush=True)
        assert dry_match_json.get("transport") == "codexCli", dry_match_json
        assert dry_match_json.get("reason") is None, dry_match_json
        print("    PASS Test C: hosted active thread rejects mismatched turn ID and plans codexCli on match!", flush=True)

        print("\nPASS: All live Codex CLI standalone & hosted E2E checks succeeded!", flush=True)
        return 0
    finally:
        for proc in reversed(procs):
            if proc and proc.poll() is None:
                try:
                    os.killpg(proc.pid, signal.SIGTERM)
                except Exception:
                    try:
                        proc.terminate()
                    except Exception:
                        pass
        time.sleep(0.5)
        for proc in reversed(procs):
            if proc and proc.poll() is None:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except Exception:
                    try:
                        proc.kill()
                    except Exception:
                        pass
        if app_server_log:
            app_server_log.close()
        if daemon_log:
            daemon_log.close()
        # Never retain copied credentials on disk, even when --keep-temp is requested.
        auth_copy = tmp_home / ".codex/auth.json"
        if auth_copy.exists():
            try:
                auth_copy.unlink()
            except OSError:
                pass
        if args.keep_temp:
            print(f"[cleanup] kept fixture directory: {tmp_home}", flush=True)
        else:
            shutil.rmtree(tmp_home, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
