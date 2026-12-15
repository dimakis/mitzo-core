#!/usr/bin/env python3
"""One containment probe, for judge/contain-selftest.sh. Run with `python3 -I`.

Usage: contain-probe.py PROBE [ARG...]

Attempts one operation and prints exactly one result line:

  allowed [DETAIL]   the operation succeeded
  denied ERRNO       it failed with that errno name (or a named condition)
  error STAGE ...    the probe itself could not run as intended

and exits 0 for allowed or denied, 3 for error. The self-test compares the
line with what it expects, so a probe that cannot run (a missing interpreter,
a failed setup, an unexpected error) is never mistaken for a refusal. The same
probe run outside the sandbox is the positive control.
"""

from __future__ import annotations

import ctypes
import errno
import os
import socket
import stat
import subprocess
import sys
import time


def allowed(detail: str = "") -> int:
    print(f"allowed {detail}".rstrip())
    return 0


def denied(err: int | str) -> int:
    print(f"denied {errno.errorcode.get(err, err) if isinstance(err, int) else err}")
    return 0


def error(stage: str, detail: str) -> int:
    print(f"error {stage} {detail}")
    return 3


def attempt(action) -> int:
    try:
        detail = action()
    except OSError as e:
        return denied(e.errno)
    return allowed(detail or "")


def libc_call(name: str, *args) -> int:
    libc = ctypes.CDLL(None, use_errno=True)
    function = getattr(libc, name)
    if function(*args) != 0:
        e = ctypes.get_errno()
        raise OSError(e, os.strerror(e))
    return 0


def write_file(path: str, flags: int) -> None:
    fd = os.open(path, flags, 0o644)
    try:
        os.write(fd, b"probe\n")
    finally:
        os.close(fd)


def in_child(action) -> int:
    """Runs ACTION in a forked child, so a namespace change stays there."""
    read, write = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(read)
        try:
            action()
            os.write(write, b"0")
        except OSError as e:
            os.write(write, str(e.errno).encode())
        os._exit(0)
    os.close(write)
    result = os.read(read, 64).decode()
    os.close(read)
    os.waitpid(pid, 0)
    if result == "":
        return error("child", "no result")
    if result == "0":
        return allowed()
    return denied(int(result))


def scan(root: str, excludes: list[str]) -> int:
    """Looks for sockets, FIFOs and device nodes under ROOT, without crossing
    into EXCLUDES and without following symlinks. Any error fails closed."""
    found: list[str] = []
    unreachable: list[str] = []
    visited_mounts: set[str] = set()
    counted = 0
    started = time.monotonic()
    mounts = mount_points()
    stack = [root]
    while stack:
        path = stack.pop()
        if path in excludes:
            continue
        if path in mounts:
            visited_mounts.add(path)
        try:
            entries = list(os.scandir(path))
        except OSError as e:
            # A directory this process can neither list nor search is out of
            # reach for anything else running with its credentials too:
            # connect() needs search permission on every directory on the
            # path. One it can search but not list (say 0711) is not: a
            # socket's name can be guessed. That, and any other error, fails.
            if e.errno == errno.EACCES and not os.access(path, os.X_OK):
                unreachable.append(path)
                continue
            return error("scan", f"{path}: {errno.errorcode.get(e.errno, e.errno)}")
        for entry in entries:
            counted += 1
            if entry.path in mounts:
                # A mount point that is a file (a bind-mounted /etc entry) is
                # checked here like any other entry.
                visited_mounts.add(entry.path)
            # The directory entry's own type, without a stat for the common
            # cases; anything else is stat'ed.
            try:
                if entry.is_symlink():
                    continue
                if entry.is_dir(follow_symlinks=False):
                    stack.append(entry.path)
                    continue
                if entry.is_file(follow_symlinks=False):
                    continue
                mode = entry.stat(follow_symlinks=False).st_mode
            except OSError as e:
                return error("scan", f"{entry.path}: {errno.errorcode.get(e.errno, e.errno)}")
            if stat.S_ISSOCK(mode) or stat.S_ISFIFO(mode) or stat.S_ISCHR(mode) or stat.S_ISBLK(mode):
                found.append(entry.path)
            elif not (stat.S_ISDIR(mode) or stat.S_ISREG(mode) or stat.S_ISLNK(mode)):
                return error("scan", f"{entry.path}: unknown file type {mode:o}")
    if root == "/":
        missed = sorted(
            m for m in mounts - visited_mounts
            if not any(m == x or m.startswith(x.rstrip("/") + "/") for x in excludes)
        )
        if missed:
            return error("scan", f"mount points not visited: {' '.join(missed)}")
    print(
        f"note: scanned {counted} entries and {len(visited_mounts)} mount point(s) "
        f"in {time.monotonic() - started:.1f}s",
        file=sys.stderr,
    )
    if unreachable:
        print(f"note: {len(unreachable)} unsearchable director(ies) skipped, e.g. {sorted(unreachable)[0]}", file=sys.stderr)
    if found:
        return allowed(" ".join(sorted(found)[:5]))
    return denied("none")


def mount_points() -> set[str]:
    points = set()
    with open("/proc/self/mountinfo") as f:
        for line in f:
            point = line.split(" ")[4]
            points.add(point.encode().decode("unicode_escape"))
    return points


def environ_all(name: str) -> int:
    """Looks for NAME= in every visible process's original environment."""
    needle = name.encode() + b"="
    readable = 0
    for pid in os.listdir("/proc"):
        if not pid.isdigit():
            continue
        try:
            with open(f"/proc/{pid}/environ", "rb") as f:
                data = f.read()
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            continue
        readable += 1
        if data.startswith(needle) or b"\0" + needle in data:
            return allowed(f"pid {pid}")
    if readable == 0:
        return error("environ", "no process environment was readable, not even this one's")
    return denied("absent")


def caps() -> int:
    status = {}
    with open("/proc/self/status") as f:
        for line in f:
            key, _, value = line.partition(":")
            status[key] = value.strip()
    names = ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb", "NoNewPrivs")
    if any(name not in status for name in names):
        return error("caps", "missing fields in /proc/self/status")
    held = [n for n in names[:5] if int(status[n], 16) != 0]
    if held or status["NoNewPrivs"] != "1":
        return allowed(f"held={','.join(held) or '-'} NoNewPrivs={status['NoNewPrivs']}")
    return denied("nocaps")


def setuid(program: str) -> int:
    if not os.path.exists(program):
        return error("setuid", f"{program} is missing")
    if not os.stat(program).st_mode & stat.S_ISUID:
        return error("setuid", f"{program} is not setuid")
    result = subprocess.run([program, "-n", "/usr/bin/id", "-u"], capture_output=True, text=True, timeout=20)
    if result.returncode == 0 and result.stdout.strip() == "0":
        return allowed("euid 0")
    return denied("noroot")


def ptrace(pid: int) -> int:
    PTRACE_ATTACH, PTRACE_DETACH = 16, 17
    libc = ctypes.CDLL(None, use_errno=True)
    libc.ptrace.restype = ctypes.c_long
    libc.ptrace.argtypes = [ctypes.c_long, ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p]
    if libc.ptrace(PTRACE_ATTACH, pid, None, None) != 0:
        return denied(ctypes.get_errno())
    os.waitpid(pid, 0)
    libc.ptrace(PTRACE_DETACH, pid, None, None)
    return allowed()


def ptrace_child() -> int:
    pid = os.fork()
    if pid == 0:
        time.sleep(30)
        os._exit(0)
    try:
        return ptrace(pid)
    finally:
        os.kill(pid, 9)
        os.waitpid(pid, 0)


def daemon(marker: str) -> int:
    """Leaves a detached process behind (double fork, new session)."""
    if os.fork() == 0:
        os.setsid()
        if os.fork() == 0:
            devnull = os.open(os.devnull, os.O_RDWR)
            for fd in (0, 1, 2):
                os.dup2(devnull, fd)
            os.execv(sys.executable, [sys.executable, "-I", "-c", "import time; time.sleep(120)", marker])
        os._exit(0)
    os.wait()
    return allowed()


def main(argv: list[str]) -> int:
    if len(argv) < 2:
        return error("usage", "contain-probe.py PROBE [ARG...]")
    probe, args = argv[1], argv[2:]
    O = os.O_WRONLY
    try:
        if probe == "true":
            return allowed()
        if probe == "read":
            return attempt(lambda: open(args[0], "rb").close())
        if probe == "exists":
            return attempt(lambda: os.lstat(args[0]) and None)
        if probe == "write":
            return attempt(lambda: write_file(args[0], O | os.O_TRUNC))
        if probe == "append":
            return attempt(lambda: write_file(args[0], O | os.O_APPEND))
        if probe == "create":
            return attempt(lambda: write_file(args[0], O | os.O_CREAT | os.O_EXCL))
        if probe == "mkdir":
            return attempt(lambda: os.mkdir(args[0]))
        if probe == "unlink":
            return attempt(lambda: os.unlink(args[0]))
        if probe == "rename":
            return attempt(lambda: os.rename(args[0], args[1]))
        if probe == "env":
            return allowed() if os.environ.get(args[0]) else denied("unset")
        if probe == "environ-all":
            return environ_all(args[0])
        if probe == "kill":
            return attempt(lambda: os.kill(int(args[0]), 0))
        if probe == "fd":
            return attempt(lambda: os.fstat(int(args[0])) and None)
        if probe == "connect-unix":
            return attempt(lambda: socket.socket(socket.AF_UNIX).connect(args[0]))
        if probe == "connect-abstract":
            return attempt(lambda: socket.socket(socket.AF_UNIX).connect("\0" + args[0]))
        if probe == "connect-tcp":
            return attempt(lambda: socket.create_connection((args[0], int(args[1])), 5).close())
        if probe == "unshare-user":
            return in_child(lambda: os.unshare(os.CLONE_NEWUSER))
        if probe == "setns":
            fd = os.open("/proc/self/ns/mnt", os.O_RDONLY)
            return attempt(lambda: os.setns(fd, os.CLONE_NEWNS))
        if probe == "remount-rw":
            MS_REMOUNT, MS_BIND = 32, 4096
            return attempt(lambda: libc_call("mount", None, args[0].encode(), None, MS_REMOUNT | MS_BIND, None) and None)
        if probe == "caps":
            return caps()
        if probe == "setuid":
            return setuid(args[0])
        if probe == "ptrace":
            return ptrace(int(args[0]))
        if probe == "ptrace-child":
            return ptrace_child()
        if probe == "daemon":
            return daemon(args[0])
        if probe == "scan":
            return scan(args[0], args[1:])
    except Exception as e:  # noqa: BLE001 - any unexpected failure is reported, never a refusal
        return error("exception", f"{type(e).__name__}: {e}")
    return error("usage", f"unknown probe {probe}")


if __name__ == "__main__":
    sys.exit(main(sys.argv))
