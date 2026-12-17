#!/usr/bin/env python3
"""The owner's few kernel commands for the maintenance shadow run.

Talks to `mitzo-kerneld` over its Unix socket (the client wire v1: one JSON-RPC
2.0 object per line), authenticated with a credential file that only its owner
can read. Standard library only.

    kernel_owner.py --socket S --credential-file F self-test
    kernel_owner.py --socket S --credential-file F open --account LABEL \
        --model MODEL --write-root DIR --serve NAME [--budget N]
    kernel_owner.py --socket S --credential-file F wait-open SESSION
    kernel_owner.py --socket S --credential-file F close SESSION
    kernel_owner.py --socket S --credential-file F status SESSION
    kernel_owner.py --socket S --credential-file F --caller service:NAME whoami

`open` prints the new session's ID on standard output and nothing else. Every
failure exits non-zero with one JSON line on standard error naming the stage
and the kernel's code. No credential is ever printed.
"""

from __future__ import annotations

import argparse
import json
import os
import socket
import stat
import sys
import time
import uuid

# The session instructions' digest: none.
NO_INSTRUCTIONS = "sha256:" + "0" * 64


class Failure(Exception):
    """A stage that failed, with a stable code."""

    def __init__(self, stage: str, code: str, detail: object = None):
        super().__init__(f"{stage}: {code}")
        self.stage, self.code, self.detail = stage, code, detail


def read_secret(path: str) -> str:
    try:
        mode = os.stat(path).st_mode
    except OSError as e:
        raise Failure("credential", "unreadable", str(e)) from e
    if mode & (stat.S_IRWXG | stat.S_IRWXO):
        raise Failure("credential", "readable_by_others", f"chmod 600 {path}")
    with open(path, encoding="utf-8") as f:
        secret = f.read().strip()
    if not secret:
        raise Failure("credential", "empty", path)
    return secret


class Kernel:
    """One authenticated connection."""

    def __init__(self, path: str, caller: str, secret: str, timeout: float = 30.0):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(timeout)
        try:
            self.sock.connect(path)
        except OSError as e:
            raise Failure("connect", "kernel_unreachable", str(e)) from e
        self.buf = b""
        self.next_id = 0
        ok = self.call("caller.authenticate", {"caller": caller, "credential": secret})
        self.owner = ok["owner"]
        self.generation = ok["generation"]

    def call(self, method: str, params: dict) -> dict:
        self.next_id += 1
        rid = self.next_id
        line = {"jsonrpc": "2.0", "id": rid, "method": method, "params": params}
        self.sock.sendall(json.dumps(line).encode() + b"\n")
        while True:
            msg = self._line()
            if msg.get("id") != rid:
                continue  # a notification
            if "error" in msg:
                data = msg["error"].get("data") or {}
                code = data.get("code") if isinstance(data, dict) else None
                raise Failure(method, str(code or msg["error"].get("message")), data)
            return msg["result"]

    def _line(self) -> dict:
        while b"\n" not in self.buf:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise Failure("read", "disconnected")
            self.buf += chunk
        raw, self.buf = self.buf.split(b"\n", 1)
        return json.loads(raw)

    def command(self, command: dict) -> dict:
        params = {
            "id": f"shadow-{uuid.uuid4().hex[:24]}",
            "owner": self.owner,
            "generation": self.generation,
            "command": command,
        }
        return self.call("command", params)

    def events(self) -> list[dict]:
        out: list[dict] = []
        after = "start"
        while True:
            page = self.call("event.read", {"after": after})
            out.extend(page["events"])
            if page["next"] == page["head"]:
                return out
            after = page["next"]


def session_events(events: list[dict], session: str) -> list[dict]:
    return [e for e in events if str(e.get("session")) == session]


def revision(events: list[dict], session: str) -> int:
    revs = [
        e["session_revision"]
        for e in session_events(events, session)
        if e.get("session_revision") is not None
    ]
    return revs[-1] if revs else 0


def self_test(k: Kernel) -> dict:
    tests = [e for e in k.events() if e.get("type") == "kernel.self_test"]
    if not tests:
        raise Failure("self_test", "no_self_test_event")
    last = tests[-1]
    if last.get("data", {}).get("passed") is not True:
        raise Failure("self_test", "not_passed", last.get("data"))
    return {"self_test": "passed"}


def open_session(k: Kernel, a: argparse.Namespace) -> str:
    root = os.path.realpath(a.write_root)
    if not os.path.isdir(root):
        raise Failure("open", "write_root_missing", root)
    command = {
        "method": "session.open",
        "config": {
            "harness": "claude-code",
            "account": a.account,
            "model": a.model,
            "instructions": NO_INSTRUCTIONS,
            "mode": "agent",
            "budget": a.budget,
            "write_roots": [root],
        },
        "serves": [{"name": n, "deliver": True, "restart": False} for n in a.serve],
    }
    r = k.command(command)
    try:
        return str(r["receipt"]["admitted"]["session"])
    except (KeyError, TypeError) as e:
        raise Failure("open", "unexpected_result", r) from e


FAILED = {"session.unavailable", "adapter.protocol_violation"}


def wait_open(k: Kernel, session: str, timeout: float) -> dict:
    deadline = time.monotonic() + timeout
    while True:
        mine = session_events(k.events(), session)
        kinds = [e.get("type") for e in mine]
        bad = [e for e in mine if e.get("type") in FAILED]
        if bad:
            raise Failure("wait_open", bad[-1]["type"], bad[-1].get("data"))
        if "session.open" in kinds:
            return {"session": session, "events": kinds}
        if time.monotonic() > deadline:
            raise Failure("wait_open", "timed_out", kinds)
        time.sleep(0.2)


def close(k: Kernel, session: str, timeout: float) -> dict:
    expect = revision(k.events(), session)
    k.command({"method": "session.close", "session": session, "expect": expect})
    deadline = time.monotonic() + timeout
    while True:
        kinds = [e.get("type") for e in session_events(k.events(), session)]
        if "session.closed" in kinds:
            return {"session": session, "closed": True}
        if time.monotonic() > deadline:
            raise Failure("close", "timed_out", kinds)
        time.sleep(0.2)


def status(k: Kernel, session: str) -> dict:
    mine = session_events(k.events(), session)
    return {
        "session": session,
        "revision": revision(mine, session),
        "last": [e.get("type") for e in mine[-10:]],
    }


def main(argv: list[str]) -> int:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--socket", required=True)
    p.add_argument("--credential-file", required=True)
    p.add_argument("--caller", default="owner")
    p.add_argument("--timeout", type=float, default=60.0)
    sub = p.add_subparsers(dest="cmd", required=True)
    sub.add_parser("self-test")
    sub.add_parser("whoami")
    o = sub.add_parser("open")
    o.add_argument("--account", required=True)
    o.add_argument("--model", required=True)
    o.add_argument("--write-root", required=True)
    o.add_argument("--serve", action="append", default=[])
    o.add_argument("--budget", type=int, default=1000)
    for name in ("wait-open", "close", "status"):
        sub.add_parser(name).add_argument("session")
    a = p.parse_args(argv)
    try:
        k = Kernel(a.socket, a.caller, read_secret(a.credential_file))
        if a.cmd == "self-test":
            out: object = self_test(k)
        elif a.cmd == "whoami":
            out = {"caller": a.caller, "authenticated": True}
        elif a.cmd == "open":
            print(open_session(k, a))
            return 0
        elif a.cmd == "wait-open":
            out = wait_open(k, a.session, a.timeout)
        elif a.cmd == "close":
            out = close(k, a.session, a.timeout)
        else:
            out = status(k, a.session)
    except Failure as f:
        print(
            json.dumps({"stage": f.stage, "code": f.code, "detail": f.detail}),
            file=sys.stderr,
        )
        return 1
    print(json.dumps(out))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
