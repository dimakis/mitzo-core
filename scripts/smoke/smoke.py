#!/usr/bin/env python3
"""End-to-end smoke test: the real pieces, run together.

Usage: smoke.py --bin-dir DIR   (normally run by scripts/smoke.sh)

It starts PostgreSQL, the real `mitzo-kerneld` and the real `mitzo-gateway`,
and drives the gateway over HTTP as a device would:

1. A request without a login is refused `not_signed_in`.
2. The owner signs in with the passphrase; the login is a row in PostgreSQL.
3. A device stream opens from the start of the log and stays open.
4. `session.open` answers what `scripts/smoke/expect.json` says for this
   platform. Any other answer fails, in either direction, so a change of
   behaviour is made there on purpose. On macOS the daemon has a launcher
   section (the real containment gate, `mitzo-fake-claude` as the harness,
   and an account enrolled with a placeholder credential), so the open is
   admitted and the session's launch is waited for. No model is called and
   no turn runs. Linux has no containment: the open is refused `self_test`.
5. A marker command is admitted, and a read from the start returns the log
   up to it. Its last cursor is saved.
6. The daemon is stopped (SIGTERM, as launchd stops it) and started again.
7. A refused `session.open` is refused again (an admitted session is not
   opened twice); the first marker, sent again
   with its command ID, is a duplicate with its original receipt.
8. A second marker is admitted. A read from the saved cursor, a read from
   the start, and the stream held open across the restart then agree: the
   record before the restart is unchanged, the read from the cursor is
   exactly what follows it (no gap, no duplicate), and it holds the
   restarted kernel's `kernel.started`.
9. macOS: the launch the restart left is recovered quiesced, never
   unavailable; the session is closed, and none of its processes is left.
   A session a failed run leaves open is closed during cleanup.

PostgreSQL is a throwaway cluster of its own, in a temporary directory, on a
Unix socket only, with no TCP listener: initdb, pg_ctl and psql found on
PATH, by pg_config, or in the usual install locations. It is provisioned with
the gateway's own provision.sql. CI and the Mac run it the same way.

Everything runs as the current user, under temporary directories that are
removed afterwards (kept on failure, or with MITZO_SMOKE_KEEP=1). Standard
library only.
"""

from __future__ import annotations

import argparse
import glob
import hashlib
import http.client
import json
import os
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from pathlib import Path
from typing import Any, Callable

ROOT = Path(__file__).resolve().parents[2]
EXPECT = ROOT / "scripts/smoke/expect.json"
PROVISION = ROOT / "apps/gateway/migrations/provision.sql"
HOST = "127.0.0.1"
OWNER = "owner"
DEVICE = "smoke"
ACCOUNT = "smoke"
MODEL = "claude-haiku-5-5"
# macOS: the enrolled account's value. A placeholder: no model is called. The
# relay takes 20 to 4096 printable characters with no provider's key prefix.
PLACEHOLDER_CREDENTIAL = "mitzo-smoke-placeholder-credential"
WAIT = 60.0
RETRYABLE = {"outcome_unknown", "kernel_unreachable"}


class Failure(Exception):
    """A smoke step that did not hold."""

    def __init__(self, stage: str, detail: str) -> None:
        super().__init__(f"{stage}: {detail}")
        self.stage = stage


class Interrupted(BaseException):
    """The driver was sent SIGTERM or SIGHUP. A BaseException, like
    KeyboardInterrupt, so no handler for ordinary errors swallows it."""


def interrupted(signum: int, _frame: Any) -> None:
    raise Interrupted(signal.Signals(signum).name)


def say(msg: str) -> None:
    print(f"smoke: {msg}", flush=True)


def deadline_loop(stage: str, what: str, timeout: float = WAIT):
    """Yields until the caller breaks out; fails after `timeout`."""
    end = time.monotonic() + timeout
    while True:
        yield
        if time.monotonic() > end:
            raise Failure(stage, f"{what} not within {timeout:.0f}s")
        time.sleep(0.1)


def short_tempdir(prefix: str) -> Path:
    """Under /tmp where it can be: a Unix socket's path is bounded (about
    104 bytes), and a host's own temporary directory can be long."""
    try:
        path = Path(tempfile.mkdtemp(prefix=prefix, dir="/tmp"))
    except OSError:
        path = Path(tempfile.mkdtemp(prefix=prefix))
    path.chmod(0o700)
    return path


def write_private(path: Path, text: str) -> None:
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(text)


# ---------------------------------------------------------------------------
# Processes


class Proc:
    """A long-running child, its output in a log file."""

    def __init__(self, name: str, argv: list[str], log: Path) -> None:
        self.name, self.argv, self.log = name, argv, log
        self.p: subprocess.Popen[bytes] | None = None

    def start(self) -> None:
        with self.log.open("ab") as out:
            out.write(f"--- start {' '.join(self.argv[:2])}\n".encode())
            out.flush()
            self.p = subprocess.Popen(
                self.argv,
                stdin=subprocess.DEVNULL,
                stdout=out,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )

    def alive(self, stage: str) -> None:
        if self.p is None or self.p.poll() is not None:
            code = None if self.p is None else self.p.returncode
            raise Failure(stage, f"{self.name} exited ({code}); see its log below")

    def stop(self, sig: int = signal.SIGTERM, timeout: float = 10.0) -> int | None:
        if self.p is None or self.p.poll() is not None:
            return None if self.p is None else self.p.returncode
        self.p.send_signal(sig)
        try:
            return self.p.wait(timeout)
        except subprocess.TimeoutExpired:
            self.p.kill()
            return self.p.wait(timeout)

    def tail(self, lines: int = 60) -> str:
        try:
            text = self.log.read_text(encoding="utf-8", errors="replace")
        except OSError as e:
            return f"(no log: {e})"
        return "\n".join(text.splitlines()[-lines:])


def run(
    stage: str, argv: list[str], stdin: str | None = None, env: dict[str, str] | None = None
) -> str:
    """Runs a short command; its standard output, or a Failure."""
    try:
        done = subprocess.run(
            argv, input=stdin, capture_output=True, text=True, timeout=WAIT, check=False, env=env
        )
    except (OSError, subprocess.TimeoutExpired) as e:
        raise Failure(stage, f"{Path(argv[0]).name}: {e}") from e
    if done.returncode != 0:
        raise Failure(
            stage,
            f"{Path(argv[0]).name} {' '.join(argv[1:3])} exited {done.returncode}: "
            f"{done.stderr.strip() or done.stdout.strip()}",
        )
    return done.stdout


# ---------------------------------------------------------------------------
# PostgreSQL


def pg_bindir() -> Path:
    """Where initdb, pg_ctl and psql are."""
    found = shutil.which("pg_ctl")
    if found:
        return Path(found).parent
    config = shutil.which("pg_config")
    if config:
        out = subprocess.run([config, "--bindir"], capture_output=True, text=True, check=False)
        if out.returncode == 0 and (Path(out.stdout.strip()) / "pg_ctl").exists():
            return Path(out.stdout.strip())
    candidates = []
    for pattern in (
        "/opt/homebrew/opt/postgresql@*/bin/pg_ctl",
        "/usr/local/opt/postgresql@*/bin/pg_ctl",
        "/usr/lib/postgresql/*/bin/pg_ctl",
    ):
        candidates += glob.glob(pattern)

    def version(path: str) -> int:
        digits = "".join(c for c in Path(path).parent.parent.name if c.isdigit())
        return int(digits or 0)

    if candidates:
        return Path(max(candidates, key=version)).parent
    raise Failure(
        "postgres",
        "no PostgreSQL server binaries (pg_ctl) found; install PostgreSQL "
        "(for example `brew install postgresql@17`) or put its bin directory on PATH",
    )


def pg_env() -> dict[str, str]:
    """The environment PostgreSQL's commands run with. On macOS a server
    started from a shell with no locale variables refuses to start ("postmaster
    became multithreaded during startup ... Set the LC_ALL environment variable
    to a valid locale"), so the cluster gets one there whatever the caller's
    shell has. en_US.UTF-8 is always installed on macOS. The cluster itself is
    made with --no-locale, so this changes nothing it stores."""
    env = dict(os.environ)
    if platform_key() == "macos":
        env["LC_ALL"] = "en_US.UTF-8"
    return env


class Postgres:
    """A throwaway database with the gateway's role and schema provisioned."""

    DB = "mitzo_smoke"

    ADMIN = "postgres"

    def __init__(self, work: Path) -> None:
        self.work = work
        self.cluster = work / "pg"
        self.log = work / "postgres.log"
        self.started = False
        self.pg_ctl = ""
        self.psql = ""
        self.server = ""
        self.env = pg_env()

    def start(self) -> None:
        bindir = pg_bindir()
        self.pg_ctl, self.psql = str(bindir / "pg_ctl"), str(bindir / "psql")
        sockets = self.work / "pgsock"
        sockets.mkdir(mode=0o700)
        run(
            "postgres",
            [
                str(bindir / "initdb"),
                "-D", str(self.cluster),
                "-U", self.ADMIN,
                "-A", "trust",
                "-E", "UTF8",
                "--no-locale",
                "--no-sync",
            ],
            env=self.env,
        )
        # A Unix socket in our own directory and no TCP listener, so nothing
        # else on the machine is touched or can connect.
        self.started = True
        run(
            "postgres",
            [
                self.pg_ctl, "-D", str(self.cluster),
                "-l", str(self.log),
                "-o", f"-h '' -k {sockets} -p 5432",
                "-w", "-t", "60", "start",
            ],
            env=self.env,
        )
        self.server = f"host={sockets} port=5432"
        version = run("postgres", [self.psql, "--version"], env=self.env).strip()
        say(f"postgres: a throwaway cluster ({version}), Unix socket only")
        self.sql("postgres", f"CREATE DATABASE {self.DB}")
        run(
            "postgres",
            [self.psql, "-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", self.conninfo(self.DB),
             "-f", str(PROVISION)],
            env=self.env,
        )

    def conninfo(self, db: str, user: str | None = None) -> str:
        return f"{self.server} dbname={db} user={user or self.ADMIN}"

    def sql(self, db: str, statement: str) -> str:
        return run(
            "postgres",
            [self.psql, "-X", "-q", "-A", "-t", "-v", "ON_ERROR_STOP=1",
             "-d", self.conninfo(db), "-c", statement],
            env=self.env,
        ).strip()

    def gateway_conninfo(self) -> str:
        return self.conninfo(self.DB, "mitzo_gateway")

    def stop(self) -> bool:
        """Stops the cluster; False, reported, if that failed."""
        if not self.started:
            return True
        try:
            run("postgres stop", [self.pg_ctl, "-D", str(self.cluster), "-m", "immediate", "stop"],
                env=self.env,
            )
        except Failure as e:
            say(f"cleanup: {e}")
            return False
        return True


# ---------------------------------------------------------------------------
# HTTP


class Gateway:
    """The gateway's HTTP interface, as a device uses it."""

    def __init__(self, port: int) -> None:
        self.port = port
        self.cookie: str | None = None

    def request(self, method: str, path: str, body: Any = None) -> tuple[int, dict[str, str], Any]:
        conn = http.client.HTTPConnection(HOST, self.port, timeout=WAIT)
        headers = {}
        data = None
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        if self.cookie:
            headers["Cookie"] = f"mitzo_login={self.cookie}"
        try:
            conn.request(method, path, body=data, headers=headers)
            r = conn.getresponse()
            raw = r.read()
            got = {k.lower(): v for k, v in r.getheaders()}
        finally:
            conn.close()
        try:
            parsed = json.loads(raw) if raw else None
        except ValueError:
            parsed = raw.decode(errors="replace")
        return r.status, got, parsed

    def me(self) -> tuple[int, Any]:
        status, _, body = self.request("GET", "/api/me")
        return status, body

    def connected(self, stage: str) -> dict:
        """Waits until the gateway is connected to the kernel; its status."""
        for _ in deadline_loop(stage, "the gateway connected to the kernel"):
            status, body = self.me()
            if status != 200:
                raise Failure(stage, f"/api/me answered {status}: {body}")
            if body["kernel"].get("state") == "connected":
                return body["kernel"]

    def command(self, cid: str, generation: int, command: dict) -> tuple[int, Any]:
        envelope = {"id": cid, "owner": OWNER, "generation": generation, "command": command}
        status, _, body = self.request("POST", "/api/command", envelope)
        return status, body

    def command_retrying(self, stage: str, cid: str, command: dict) -> tuple[int, Any]:
        """Sends a command, again with the same ID while the gateway cannot
        say whether it was admitted (the daemon restarting). The kernel
        returns the original receipt if it was."""
        for _ in deadline_loop(stage, f"an answer to {cid}"):
            generation = self.connected(stage)["generation"]
            status, body = self.command(cid, generation, command)
            code = body.get("gateway", {}).get("code") if isinstance(body, dict) else None
            if code in RETRYABLE:
                continue
            return status, body


class Stream:
    """One device event stream (`GET /api/events`), read on a thread."""

    def __init__(self, gw: Gateway, after: str, label: str) -> None:
        self.label = label
        self.kernel: list[dict] = []
        self.statuses: list[dict] = []
        self.problems: list[str] = []
        self.ended: str | None = None
        self.closing = False
        self.cv = threading.Condition()
        self.conn = http.client.HTTPConnection(HOST, gw.port, timeout=WAIT)
        self.conn.request(
            "GET",
            f"/api/events?after={after}",
            headers={"Cookie": f"mitzo_login={gw.cookie}", "Accept": "text/event-stream"},
        )
        self.resp = self.conn.getresponse()
        if self.resp.status != 200:
            body = self.resp.read().decode(errors="replace")
            raise Failure(label, f"/api/events answered {self.resp.status}: {body}")
        self.thread = threading.Thread(target=self._read, name=label, daemon=True)
        self.thread.start()

    def _read(self) -> None:
        event, ident, data = "message", None, []
        try:
            while True:
                raw = self.resp.readline()
                if not raw:
                    self._end("the stream closed")
                    return
                line = raw.decode().rstrip("\r\n")
                if line == "":
                    if data:
                        self._dispatch(event, ident, "\n".join(data))
                    event, ident, data = "message", None, []
                    continue
                if line.startswith(":"):
                    continue
                field, _, value = line.partition(":")
                value = value[1:] if value.startswith(" ") else value
                if field == "event":
                    event = value
                elif field == "id":
                    ident = value
                elif field == "data":
                    data.append(value)
        except Exception as e:  # noqa: BLE001 - reported, not swallowed
            if not self.closing:
                self._end(f"reading failed: {e!r}")

    def _end(self, why: str) -> None:
        with self.cv:
            self.ended = why
            self.cv.notify_all()

    def _dispatch(self, event: str, ident: str | None, data: str) -> None:
        with self.cv:
            if event == "kernel":
                e = json.loads(data)
                if ident != e.get("cursor"):
                    self.problems.append(f"event id {ident!r} is not its cursor {e.get('cursor')!r}")
                if self.kernel and cursor_key(e["cursor"]) <= cursor_key(self.kernel[-1]["cursor"]):
                    self.problems.append(
                        f"cursor {e['cursor']} after {self.kernel[-1]['cursor']}: out of order or repeated"
                    )
                self.kernel.append(e)
            elif event == "status":
                self.statuses.append(json.loads(data))
            else:
                self.ended = f"{event} event: {data}"
            self.cv.notify_all()

    def until_command(self, cid: str, timeout: float = WAIT) -> list[dict]:
        """The kernel events up to and including the one written by command
        `cid`."""
        return self.until(lambda e: e.get("command_id") == cid, f"an event from {cid}", timeout)

    def until(self, match: Callable[[dict], bool], what: str, timeout: float = WAIT) -> list[dict]:
        """The kernel events up to and including the first that `match`es."""
        end = time.monotonic() + timeout
        with self.cv:
            while True:
                if self.problems:
                    raise Failure(self.label, "; ".join(self.problems))
                for i, e in enumerate(self.kernel):
                    if match(e):
                        return [dict(x) for x in self.kernel[: i + 1]]
                if self.ended:
                    raise Failure(self.label, f"ended before {what}: {self.ended}")
                left = end - time.monotonic()
                if left <= 0:
                    seen = [x.get("type") for x in self.kernel]
                    raise Failure(self.label, f"no {what} within {timeout:.0f}s; saw {seen}")
                self.cv.wait(left)

    def close(self) -> None:
        self.closing = True
        try:
            if self.conn.sock is not None:
                self.conn.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass  # already closed by the other side: nothing left to end
        self.resp.close()
        self.conn.close()
        self.thread.join(5)


def cursor_key(cursor: str) -> tuple[int, int]:
    """`c1.SEQ.INDEX`, ordered."""
    version, seq, index = cursor.split(".")
    if version != "c1":
        raise ValueError(f"unknown cursor form {cursor!r}")
    return int(seq), int(index)


def read_until(gw: Gateway, after: str, cid: str, label: str) -> list[dict]:
    stream = Stream(gw, after, label)
    try:
        return stream.until_command(cid)
    finally:
        stream.close()


def about(session: str, kind: str) -> Callable[[dict], bool]:
    """Matches an event of type `kind` about `session`."""
    return lambda e: e.get("session") == session and e.get("type") == kind


def types(events: list[dict]) -> list[str]:
    return [e.get("type", "?") for e in events]


# ---------------------------------------------------------------------------
# The test


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind((HOST, 0))
        return s.getsockname()[1]


def platform_key() -> str:
    if sys.platform == "darwin":
        return "macos"
    if sys.platform.startswith("linux"):
        return "linux"
    raise Failure("expect", f"no expectation for platform {sys.platform}")


def open_session(gw: Gateway, stage: str, cid: str, expect: dict) -> str | None:
    """`session.open` answers as expected; the session when admitted."""
    command = {
        "method": "session.open",
        "config": {
            "harness": "claude-code",
            "account": ACCOUNT,
            "model": MODEL,
            # Of no text: a launch refuses a digest it has no text for.
            "instructions": "sha256:" + hashlib.sha256(b"").hexdigest(),
            "mode": "agent",
            "budget": 100,
        },
    }
    status, body = gw.command_retrying(stage, cid, command)
    if status == 409 and isinstance(body, dict) and "refused" in body:
        got: dict[str, Any] = {"answer": "refused", "code": body["refused"].get("code")}
    elif status == 200 and isinstance(body, dict) and "result" in body:
        result = body["result"]
        answer = result.get("answer")
        if answer == "duplicate":
            # command_retrying resent the open with its ID after the gateway
            # could not say whether it was admitted. It was: a refusal writes
            # nothing, so only an admitted open has a receipt to return, and
            # the duplicate carries that original receipt.
            say(f"{stage}: session.open was admitted before a retry; the retry got its original receipt")
            answer = "admitted"
        got = {"answer": answer}
    else:
        raise Failure(stage, f"session.open: unexpected answer {status}: {body}")
    if got != expect:
        hint = ""
        if platform_key() == "macos" and got.get("code") == "self_test":
            hint = (
                " On macOS the self-test applies a real containment profile, which a sandboxed "
                "process (an agent's own sandbox, say) cannot: run it from an ordinary terminal."
            )
        raise Failure(
            stage,
            f"session.open answered {got} ({status}: {body}), but {EXPECT.relative_to(ROOT)} "
            f"expects {expect} on {platform_key()}. If this change is intended, update the "
            f"expectation in the same pull request.{hint}",
        )
    say(f"{stage}: session.open answered {got}, as expected")
    if got["answer"] == "admitted":
        admitted = body["result"]["receipt"]["admitted"]
        if admitted.get("result") != "opened" or not admitted.get("session"):
            raise Failure(stage, f"session.open admitted without a session: {body}")
        return admitted["session"]
    return None


def launcher_section(bin_dir: Path, work: Path) -> dict:
    """macOS: `kerneld.json`'s `launcher` section, for real contained
    sessions (crates/kerneld/src/session.rs). The harness is
    `mitzo-fake-claude`, so no model is called; the account's credential is a
    placeholder, and no turn is ever submitted."""
    gate, harness = bin_dir / "mitzo-containment-gate", bin_dir / "mitzo-fake-claude"
    for b in (gate, harness):
        if not os.access(b, os.X_OK):
            raise Failure("launcher", f"{b} is not an executable; scripts/smoke.sh builds it on macOS")
    # Not under /tmp: each session's directories are write roots under the
    # launcher's root, and containment refuses a write root in the shared
    # temporary directory. The user's own temporary directory is fine.
    root = Path(tempfile.mkdtemp(prefix="mzr")).resolve()
    root.chmod(0o700)
    (work / "launcher-root").symlink_to(root)
    if any(root.is_relative_to(Path(t).resolve()) for t in ("/tmp", "/var/tmp")):
        raise Failure(
            "launcher",
            f"the launcher root {root} is in a shared temporary directory; set TMPDIR to a private one",
        )
    return {
        "root": str(root / "launcher"),
        "gate": str(gate),
        "harness": {
            "program": str(harness),
            "digest": "sha256:" + hashlib.sha256(harness.read_bytes()).hexdigest(),
            "model": MODEL,
            "exec_roots": ["/bin", "/usr/bin"],
            "tools": ["read"],
        },
        # Never reached: the fake harness answers by itself and no turn runs.
        "relay": {"base_url": "https://api.anthropic.com"},
    }


def harness_processes(program: str) -> list[str]:
    """The processes whose command line names `program`."""
    out = run("processes", ["ps", "-axo", "pid=,command="])
    return [line.strip() for line in out.splitlines() if program in line]


def close_session(gw: Gateway, stage: str, session: str, cid: str, run_id: str) -> None:
    """Closes `session` and waits until it is closed."""
    marker = f"smoke-mark-close-{run_id}"
    mark(gw, stage, marker, 1003)
    log = read_until(gw, "start", marker, f"{stage}: read")
    revisions = [e["session_revision"] for e in log if e.get("session") == session]
    if not revisions:
        raise Failure(stage, f"no event about {session} to take its revision from")
    status, body = gw.command_retrying(
        stage, cid, {"method": "session.close", "session": session, "expect": revisions[-1]}
    )
    if status != 200:
        raise Failure(stage, f"session.close answered {status}: {body}")
    stream = Stream(gw, log[-1]["cursor"], f"{stage}: stream")
    try:
        stream.until(about(session, "session.closed"), f"session.closed for {session}")
    finally:
        stream.close()


def mark(gw: Gateway, stage: str, cid: str, value: int) -> dict:
    """A marker: a daily cap only this run sets. Its receipt."""
    status, body = gw.command_retrying(
        stage, cid, {"method": "budget.set_cap", "value": value}
    )
    if status != 200 or body["result"]["answer"] not in ("admitted", "duplicate"):
        raise Failure(stage, f"the marker {cid} was not admitted: {status}: {body}")
    return body["result"]["receipt"]


def smoke(
    bin_dir: Path, work: Path, procs: list[Proc], pg: Postgres, cleanups: list[Callable[[], None]]
) -> None:
    expect = json.loads(EXPECT.read_text())["session_open"][platform_key()]
    kerneld_bin, gateway_bin = str(bin_dir / "mitzo-kerneld"), str(bin_dir / "mitzo-gateway")
    for b in (kerneld_bin, gateway_bin):
        if not os.access(b, os.X_OK):
            raise Failure("setup", f"{b} is not an executable; build it first")
    run_id = secrets.token_hex(4)

    pg.start()

    # The kernel daemon: its configuration and the gateway's owner credential.
    data = short_tempdir("mzk")
    (work / "kernel-data").symlink_to(data)
    kerneld_config: dict[str, Any] = {"owner": OWNER, "capacity": 16 << 20}
    launcher = None
    if platform_key() == "macos":
        # Real contained sessions, with a placeholder account. Linux has no
        # containment, and its daemon refuses a launcher section.
        launcher = launcher_section(bin_dir, work)
        kerneld_config["launcher"] = launcher
    (data / "kerneld.json").write_text(json.dumps(kerneld_config))
    if launcher:
        run(
            "kerneld",
            [kerneld_bin, "account", "enrol", ACCOUNT, "--kind", "anthropic-api-key", "--data-dir", str(data)],
            stdin=PLACEHOLDER_CREDENTIAL + "\n",
        )
        say("kerneld: a launcher section and a placeholder account (macOS)")
    out = run("kerneld", [kerneld_bin, "credential", "add", "owner", "--data-dir", str(data)])
    lines = out.splitlines()
    if len(lines) < 2 or not lines[0].startswith("credential "):
        raise Failure("kerneld", "credential add printed no credential")
    write_private(work / "kernel-credential", lines[1].strip())
    kerneld = Proc("mitzo-kerneld", [kerneld_bin, "serve", "--data-dir", str(data)], work / "kerneld.log")
    procs.append(kerneld)
    sock = data / "kernel.sock"

    def start_kerneld(stage: str) -> None:
        kerneld.start()
        for _ in deadline_loop(stage, "the daemon listening on its socket"):
            kerneld.alive(stage)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
                try:
                    s.connect(str(sock))
                    return
                except OSError:
                    pass  # not listening yet

    start_kerneld("kerneld")
    say("kerneld: listening")

    # The gateway, on loopback without TLS.
    passphrase = secrets.token_urlsafe(18)
    phash = run("gateway", [gateway_bin, "passphrase"], stdin=passphrase + "\n").strip()
    port = free_port()
    config = {
        "listen": f"{HOST}:{port}",
        "kernel_socket": str(sock),
        "kernel_credential_file": str(work / "kernel-credential"),
        "database": pg.gateway_conninfo(),
        "passphrase_hash": phash,
        "login_hours": 1,
    }
    write_private(work / "gateway.json", json.dumps(config, indent=2))
    gateway = Proc("mitzo-gateway", [gateway_bin, "serve", "--config", str(work / "gateway.json")],
                   work / "gateway.log")
    procs.append(gateway)
    gateway.start()
    gw = Gateway(port)
    for _ in deadline_loop("gateway", "the gateway answering"):
        gateway.alive("gateway")
        try:
            status, body = gw.me()
        except OSError:
            continue
        # 1. No login, no answer.
        if status == 401 and body == {"gateway": {"code": "not_signed_in"}}:
            break
        raise Failure("gateway", f"/api/me without a login answered {status}: {body}")
    say("gateway: listening; a request without a login is refused not_signed_in")

    # 2. Sign-in: a cookie, and a row in PostgreSQL.
    status, headers, body = gw.request("POST", "/api/sign-in", {"passphrase": passphrase, "device": DEVICE})
    if status != 200 or not isinstance(body, dict) or body.get("device") != DEVICE:
        raise Failure("sign-in", f"answered {status}: {body}")
    cookie = headers.get("set-cookie", "")
    if not cookie.startswith("mitzo_login=") or "HttpOnly" not in cookie:
        raise Failure("sign-in", f"no HttpOnly login cookie: {cookie!r}")
    gw.cookie = cookie.split(";", 1)[0].split("=", 1)[1]
    rows = pg.sql(Postgres.DB, "SELECT count(*) FROM gateway.device_logins")
    if rows != "1":
        raise Failure("sign-in", f"gateway.device_logins has {rows} rows, not 1")
    kernel = gw.connected("sign-in")
    if kernel.get("owner") != OWNER:
        raise Failure("sign-in", f"the gateway reports owner {kernel.get('owner')!r}")
    say(f"sign-in: the owner's device is signed in (one login row); kernel generation {kernel['generation']}")

    # 3. A device that stays connected across the restart.
    live = Stream(gw, "start", "live stream")

    # 4. session.open answers as expect.json says for this platform.
    session = open_session(gw, "open", f"smoke-open-1-{run_id}", expect)
    if session:
        program = launcher["harness"]["program"] if launcher else ""

        def close_on_failure() -> None:
            # A session left open leaves its contained harness running once
            # the daemon is stopped: close it, and name anything left.
            close_session(gw, "cleanup", session, f"smoke-close-cleanup-{run_id}", run_id)
            left = harness_processes(program) if program else []
            if left:
                say(f"cleanup: harness processes left running: {left}")

        cleanups.append(close_on_failure)
        live.until(about(session, "session.open"), f"session.open for {session}")
        say(f"open: session {session} is open")

    # 5. A marker, the log up to it, and the saved cursor.
    marker_a = f"smoke-mark-a-{run_id}"
    receipt_a = mark(gw, "read", marker_a, 1001)
    before = read_until(gw, "start", marker_a, "read from start")
    if types(before)[:1] != ["kernel.started"]:
        raise Failure("read", f"the log does not begin with kernel.started: {types(before)}")
    if session and not any(e.get("session") == session for e in before):
        raise Failure("read", f"no event about the opened session {session}: {types(before)}")
    saved = before[-1]["cursor"]
    epoch_before = max(e["epoch"] for e in before)
    say(f"read: {len(before)} events from the start; saved cursor {saved} (epoch {epoch_before})")

    # 6. Restart the daemon, as launchd would.
    code = kerneld.stop(signal.SIGTERM)
    say(f"restart: the daemon stopped ({code}); starting it again")
    start_kerneld("restart")
    gw.connected("restart")

    # 7. The same answers after the restart. An admitted session is not
    # opened twice: the one already open is checked below instead.
    if not session:
        open_session(gw, "after restart", f"smoke-open-2-{run_id}", expect)
    status, body = gw.command_retrying(
        "after restart", marker_a, {"method": "budget.set_cap", "value": 1001}
    )
    if status != 200 or body["result"] != {"answer": "duplicate", "receipt": receipt_a}:
        raise Failure("after restart", f"the first marker again was not its duplicate: {status}: {body}")
    say("after restart: the first marker, sent again, is a duplicate with its original receipt")

    # 8. Reads after the restart: from the saved cursor, from the start, and
    # the stream that stayed open.
    marker_b = f"smoke-mark-b-{run_id}"
    mark(gw, "after restart", marker_b, 1002)
    from_cursor = read_until(gw, saved, marker_b, "read from the saved cursor")
    everything = read_until(gw, "start", marker_b, "read from start after restart")
    if everything[: len(before)] != before:
        raise Failure("cursor", "the log before the restart changed across it")
    if everything[len(before):] != from_cursor:
        raise Failure(
            "cursor",
            "the read from the saved cursor is not exactly what follows it: "
            f"expected {types(everything[len(before):])}, got {types(from_cursor)}",
        )
    if any(cursor_key(e["cursor"]) <= cursor_key(saved) for e in from_cursor):
        raise Failure("cursor", f"the read from {saved} returned an event at or before it")
    restarted = [e for e in from_cursor if e.get("type") == "kernel.started"]
    if not restarted or restarted[0]["epoch"] <= epoch_before:
        raise Failure("cursor", f"no kernel.started of a new epoch after the cursor: {types(from_cursor)}")
    caps = [e for e in everything if e.get("command_id") == marker_a]
    if len(caps) != 1:
        raise Failure("cursor", f"the first marker has {len(caps)} events, not 1")
    say(
        f"cursor: {len(from_cursor)} events after {saved}, no gap and no duplicate; "
        f"epoch {epoch_before} -> {restarted[0]['epoch']}"
    )
    try:
        held = live.until_command(marker_b)
    finally:
        live.close()
    if held != everything:
        raise Failure(
            "live stream",
            f"the stream held across the restart differs from the log: "
            f"{types(held)} vs {types(everything)}",
        )
    say(f"live stream: the stream held across the restart saw the same {len(held)} events")

    if session:
        # Step R1: the launch the stopped daemon left is recovered by
        # containment and shown quiesced, never unavailable.
        recovered = types([e for e in from_cursor if e.get("session") == session])
        if recovered[:1] != ["session.quiesced"] or "session.unavailable" in recovered:
            raise Failure("session", f"the launch the restart left was not recovered quiesced: {recovered}")
        say("session: the launch left by the restart was recovered quiesced")
        close_session(gw, "close", session, f"smoke-close-{run_id}", run_id)
        cleanups.remove(close_on_failure)
        for _ in deadline_loop("close", "the session's harness processes gone"):
            left = harness_processes(launcher["harness"]["program"]) if launcher else []
            if not left:
                break
        say("close: the session closed, and none of its processes is left")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--bin-dir", required=True, type=Path, help="where mitzo-kerneld and mitzo-gateway are")
    args = parser.parse_args()

    work = short_tempdir("mzs")
    procs: list[Proc] = []
    cleanups: list[Callable[[], None]] = []
    pg = Postgres(work)
    ok = False
    # The children run in their own sessions, and pg_ctl daemonizes the
    # cluster, so a signal that ended this process would leave them all
    # running. SIGTERM (a cancelled CI job) and SIGHUP (a closed terminal)
    # interrupt the test like Ctrl-C does, and the cleanup below runs.
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, interrupted)
    try:
        smoke(args.bin_dir.resolve(), work, procs, pg, cleanups)
        ok = True
    except Failure as e:
        say(f"FAIL {e}")
    except (KeyboardInterrupt, Interrupted) as e:
        say(f"FAIL interrupted by {e if isinstance(e, Interrupted) else 'SIGINT'}; cleaning up")
    except Exception:  # noqa: BLE001 - a bug in the test or an unexpected answer
        say("FAIL unexpected error")
        traceback.print_exc()
    finally:
        # A second signal does not cut the cleanup short.
        for sig in (signal.SIGTERM, signal.SIGHUP):
            signal.signal(sig, signal.SIG_IGN)
        # While the daemon and the gateway still run: close what the test
        # left open. A failure here is reported; the primary one stands.
        for cleanup in reversed(cleanups):
            try:
                cleanup()
            except Exception as e:  # noqa: BLE001 - reported, cleanup goes on
                say(f"cleanup: {e}")
        for p in reversed(procs):
            p.stop()
        stopped = pg.stop()
    if not ok:
        for p in procs:
            print(f"----- {p.name} log (last lines) -----\n{p.tail()}", flush=True)
        if pg.log.exists():
            print(f"----- postgres log (last lines) -----\n{pg.log.read_text(errors='replace')[-4000:]}")
    # A cluster that would not stop is left where it is, with its files.
    if not ok or not stopped or os.environ.get("MITZO_SMOKE_KEEP") == "1":
        linked = " (the kernel's directories are linked from it)" if (work / "kernel-data").is_symlink() else ""
        say(f"kept {work}{linked}")
    else:
        remove(work)
    if ok:
        say("PASS")
    return 0 if ok else 1


def remove(work: Path) -> None:
    """Removes the temporary directories; a failure is reported, and does not
    change the result."""

    def report(_fn: Callable[..., Any], path: str, exc: Any) -> None:
        # onexc passes the exception; the older onerror, exc_info.
        say(f"cleanup: could not remove {path}: {exc[1] if isinstance(exc, tuple) else exc}")

    # onerror is deprecated from Python 3.12, which has onexc.
    handler = {"onexc": report} if sys.version_info >= (3, 12) else {"onerror": report}
    for link in (work / "kernel-data", work / "launcher-root"):
        if link.is_symlink():
            shutil.rmtree(os.readlink(link), **handler)
    shutil.rmtree(work, **handler)


if __name__ == "__main__":
    sys.exit(main())
