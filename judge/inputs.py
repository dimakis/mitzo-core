#!/usr/bin/env python3
"""The judge's trusted reader of candidate input. Run with `python3 -I`.

Everything here runs outside the sandbox, so it treats the candidate as
hostile data: it never runs candidate code, never follows a candidate symlink
out of the candidate, never prints candidate file contents, and reaches the
network only to download crates from the crates.io CDN.

Subcommands (exit 0 on success, 2 when the candidate is refused, 6 when a
download fails, 64 on misuse):

  snapshot SRC DEST
      Copies the candidate checkout SRC (without .git) to DEST, which must not
      exist, and makes the copy read-only. Every symlink must be relative and
      resolve inside SRC (refused otherwise, as are other special files), and
      Cargo.toml, Cargo.lock and rust-toolchain.toml at the root must be
      regular files. Files are opened with O_NOFOLLOW, so no host file outside
      SRC is read.

  toolchain SNAPSHOT OUT
      Writes to OUT the Rust toolchain to build the candidate with, checked against
      the judge's policy before anything is installed: `stable` without a
      rust-toolchain.toml, else its [toolchain] channel, which must be
      `stable` or a release 1.MINOR[.PATCH] no older than MIN_RUST_MINOR. A
      `path` toolchain or a legacy rust-toolchain file is refused.

  lockfile SNAPSHOT LIST
      Checks SNAPSHOT/Cargo.lock: every package with a source comes from the
      crates.io registry and has a checksum. Git, path-like and other registry
      sources are refused (no request is made to them), unused patches
      included. Writes
      `NAME VERSION CHECKSUM` lines to LIST for the crates to download.

  fetch LIST DEST
      Downloads each crate in LIST from https://static.crates.io into DEST
      (a new directory) and checks it against its lockfile checksum. The host
      name is fixed; every address it resolves to must be public (loopback,
      private, link-local and other special ranges are refused) and the
      connection is pinned to the address that was checked. Redirects are
      refused. Sizes are bounded.

  guard-probe HOST PORT
      Test hook for the address guard: resolves HOST as fetch does and
      connects to PORT only if every address is public. Exit 2 when refused.

  paths METADATA SNAPSHOT
      Reads `cargo metadata` output (produced inside the sandbox) and refuses
      a package without a registry source (a workspace member or path
      dependency) whose manifest is outside SNAPSHOT.

  render LABEL FILE
      Prints FILE, output captured from an untrusted producer, so that the
      Actions runner treats none of it as a workflow command: inside a
      ::stop-commands:: block whose token is fresh, unpredictable and printed
      only after the producer has exited, with every line indented, control
      characters replaced and the output bounded.
"""

from __future__ import annotations

import errno
import hashlib
import http.client
import ipaddress
import json
import os
import re
import secrets
import socket
import ssl
import stat
import sys
import tomllib
import urllib.parse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

REFUSED = 2
FETCH_FAILED = 6
MISUSE = 64

# Edition 2024 needs Rust 1.85; older toolchains are refused.
MIN_RUST_MINOR = 85
CHANNEL = re.compile(r"^(stable|1\.(0|[1-9][0-9]{0,3})(\.(0|[1-9][0-9]{0,3}))?)$")

# crates.io as Cargo.lock names it (with either index protocol). The build
# replaces exactly this source with the downloaded crates.
CRATES_IO_SOURCES = {"registry+https://github.com/rust-lang/crates.io-index"}
CRATE_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$")
CRATE_VERSION = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(-[0-9A-Za-z.-]{1,64})?(\+[0-9A-Za-z.-]{1,64})?$"
)
CHECKSUM = re.compile(r"^[0-9a-f]{64}$")

CDN_HOST = "static.crates.io"
MAX_CRATE_BYTES = 64 << 20
MAX_TOTAL_BYTES = 2 << 30
MAX_CRATES = 2000
MAX_LOCKFILE_BYTES = 8 << 20
MAX_METADATA_BYTES = 64 << 20
MAX_RENDER_BYTES = 2 << 20
MAX_SNAPSHOT_FILES = 200_000
MAX_SNAPSHOT_BYTES = 1 << 30


class Refused(Exception):
    """The candidate is refused. The message never holds candidate file content."""


class FetchFailed(Exception):
    """A download failed for a reason outside the candidate's control."""


def safe(text: str, limit: int = 120) -> str:
    """A candidate-supplied string, made printable and bounded, for messages."""
    shown = "".join(ch if ch.isascii() and ch.isprintable() else "?" for ch in text[:limit])
    return shown + ("..." if len(text) > limit else "")


# --- snapshot ---------------------------------------------------------------

ROOT_FILES = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml")


def snapshot(src: Path, dest: Path) -> None:
    src = Path(os.path.realpath(src))
    if not src.is_dir():
        raise Refused("the candidate checkout is not a directory")
    if dest.exists() or dest.is_symlink():
        raise SystemExit(f"inputs: {dest} already exists")
    for name in ROOT_FILES:
        mode = mode_of(src / name)
        if mode is not None and not stat.S_ISREG(mode):
            raise Refused(f"{name} at the candidate's root is not a regular file")
    if mode_of(src / "Cargo.toml") is None:
        raise Refused("the candidate has no Cargo.toml")
    dest.mkdir(mode=0o755)
    files = 0
    size = 0
    dirs: list[Path] = [dest]
    for parent, dirnames, filenames in os.walk(src, onerror=raise_error):
        rel_parent = Path(parent).relative_to(src)
        if rel_parent == Path("."):
            dirnames[:] = [d for d in dirnames if d != ".git"]
            filenames = [f for f in filenames if f != ".git"]
        for name in sorted(dirnames + filenames):
            rel = rel_parent / name
            path = src / rel
            out = dest / rel
            st = os.lstat(path)
            files += 1
            if files > MAX_SNAPSHOT_FILES:
                raise Refused(f"the candidate has more than {MAX_SNAPSHOT_FILES} files")
            if stat.S_ISDIR(st.st_mode):
                out.mkdir(mode=0o755)
                dirs.append(out)
            elif stat.S_ISREG(st.st_mode):
                size += st.st_size
                if size > MAX_SNAPSHOT_BYTES:
                    raise Refused("the candidate is larger than the judge accepts")
                copy_file(path, out, st)
            elif stat.S_ISLNK(st.st_mode):
                check_link(src, path, rel)
                os.symlink(os.readlink(path), out)
            else:
                raise Refused(f"{safe(str(rel))} is a special file (not a file, directory or symlink)")
        # os.walk does not descend into symlinked directories (followlinks=False).
    for path in sorted(dirs, key=lambda p: len(p.parts), reverse=True):
        for entry in os.scandir(path):
            if entry.is_file(follow_symlinks=False):
                executable = entry.stat(follow_symlinks=False).st_mode & 0o100
                os.chmod(entry.path, 0o555 if executable else 0o444)
        os.chmod(path, 0o555)


def raise_error(error: OSError) -> None:
    raise error


def mode_of(path: Path) -> int | None:
    try:
        return os.lstat(path).st_mode
    except FileNotFoundError:
        return None


def check_link(src: Path, path: Path, rel: Path) -> None:
    target = os.readlink(path)
    if os.path.isabs(target):
        raise Refused(f"{safe(str(rel))} is an absolute symlink")
    # Resolve physically on the candidate's own tree: a lexical check misses
    # a link through another link (`a -> b/..` with `b -> .`). Strict, so a
    # dangling or looping link is refused too.
    try:
        resolved = os.path.realpath(path, strict=True)
    except OSError:
        raise Refused(f"{safe(str(rel))} is a dangling or looping symlink") from None
    if os.path.commonpath([str(src), resolved]) != str(src):
        raise Refused(f"{safe(str(rel))} is a symlink that leaves the candidate")


def copy_file(path: Path, out: Path, st: os.stat_result) -> None:
    flags = os.O_RDONLY | os.O_NOFOLLOW | getattr(os, "O_CLOEXEC", 0)
    fd = os.open(path, flags)
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise Refused("a candidate file changed type while it was copied")
        with os.fdopen(os.open(out, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o644), "wb") as w:
            while chunk := os.read(fd, 1 << 20):
                w.write(chunk)
        if st.st_mode & 0o100:
            os.chmod(out, 0o755)
    finally:
        os.close(fd)


# --- toolchain --------------------------------------------------------------


def read_regular(path: Path, limit: int) -> bytes | None:
    """A regular file's bytes, never following a symlink; None when absent."""
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | getattr(os, "O_CLOEXEC", 0))
    except FileNotFoundError:
        return None
    except OSError as error:
        if error.errno == errno.ELOOP:
            raise Refused(f"{path.name} is a symlink") from None
        raise
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise Refused(f"{path.name} is not a regular file")
        data = os.read(fd, limit + 1)
    finally:
        os.close(fd)
    if len(data) > limit:
        raise Refused(f"{path.name} is larger than {limit} bytes")
    return data


def parse_toml(data: bytes, name: str) -> dict:
    try:
        return tomllib.loads(data.decode("utf-8"))
    except (UnicodeDecodeError, tomllib.TOMLDecodeError):
        # The parser's message can quote the file; the name is enough.
        raise Refused(f"{name} is not valid UTF-8 TOML") from None


def toolchain(snapshot_dir: Path) -> str:
    if mode_of(snapshot_dir / "rust-toolchain") is not None:
        raise Refused("a legacy rust-toolchain file is not accepted; use rust-toolchain.toml")
    data = read_regular(snapshot_dir / "rust-toolchain.toml", 64 << 10)
    if data is None:
        return "stable"
    doc = parse_toml(data, "rust-toolchain.toml")
    table = doc.get("toolchain")
    if not isinstance(table, dict):
        raise Refused("rust-toolchain.toml has no [toolchain] table")
    if "path" in table:
        raise Refused("rust-toolchain.toml names a toolchain path, which the judge does not accept")
    channel = table.get("channel")
    if not isinstance(channel, str):
        raise Refused("rust-toolchain.toml names no channel")
    match = CHANNEL.match(channel)
    if not match:
        raise Refused(
            f"rust-toolchain.toml channel '{safe(channel)}' is not accepted "
            f"(stable or a release 1.MINOR[.PATCH], at least 1.{MIN_RUST_MINOR})"
        )
    if match.group(2) is not None and int(match.group(2)) < MIN_RUST_MINOR:
        raise Refused(f"rust-toolchain.toml channel '{channel}' is older than 1.{MIN_RUST_MINOR}")
    return channel


# --- lockfile ---------------------------------------------------------------


def lockfile(snapshot_dir: Path) -> list[tuple[str, str, str]]:
    data = read_regular(snapshot_dir / "Cargo.lock", MAX_LOCKFILE_BYTES)
    if data is None:
        raise Refused("the candidate has no Cargo.lock; the judge builds only locked dependencies")
    doc = parse_toml(data, "Cargo.lock")
    version = doc.get("version")
    if not isinstance(version, int) or version < 3:
        raise Refused("Cargo.lock must be lockfile version 3 or later (checksums inline)")
    packages = doc.get("package", [])
    unused = (doc.get("patch") or {}).get("unused", []) if isinstance(doc.get("patch"), dict) else []
    if not isinstance(packages, list) or not isinstance(unused, list):
        raise Refused("Cargo.lock is malformed")
    crates: dict[tuple[str, str], str] = {}
    for package in packages + unused:
        if not isinstance(package, dict):
            raise Refused("Cargo.lock is malformed")
        name, ver, source = package.get("name"), package.get("version"), package.get("source")
        if not isinstance(name, str) or not isinstance(ver, str):
            raise Refused("Cargo.lock has a package without a name or version")
        if source is None:
            # A workspace member or a path dependency; `paths` checks where
            # its manifest is once cargo has resolved it inside the sandbox.
            continue
        if not isinstance(source, str):
            raise Refused("Cargo.lock is malformed")
        if source not in CRATES_IO_SOURCES:
            kind = source.split("+", 1)[0] if "+" in source else "unknown"
            raise Refused(
                f"Cargo.lock package '{safe(name)}' comes from a {safe(kind, 20)} source; "
                "the judge accepts only crates.io registry dependencies (no git, path-like or other registries)"
            )
        checksum = package.get("checksum")
        if not CRATE_NAME.match(name) or not CRATE_VERSION.match(ver):
            raise Refused(f"Cargo.lock has a crates.io package with an invalid name or version ('{safe(name)}')")
        if not isinstance(checksum, str) or not CHECKSUM.match(checksum):
            raise Refused(f"Cargo.lock package '{name}' {ver} has no valid checksum")
        if crates.setdefault((name, ver), checksum) != checksum:
            raise Refused(f"Cargo.lock lists '{name}' {ver} with two checksums")
    if len(crates) > MAX_CRATES:
        raise Refused(f"Cargo.lock lists more than {MAX_CRATES} crates")
    return sorted((n, v, c) for (n, v), c in crates.items())


# --- fetch ------------------------------------------------------------------


def public_addresses(host: str, port: int) -> list[tuple[int, str]]:
    """Every address HOST resolves to, refusing the lot if any is not public."""
    try:
        infos = socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)
    except socket.gaierror as error:
        raise FetchFailed(f"cannot resolve {host}: {error}") from None
    found: list[tuple[int, str]] = []
    for family, _, _, _, sockaddr in infos:
        address = ipaddress.ip_address(sockaddr[0])
        mapped = getattr(address, "ipv4_mapped", None)
        checked = mapped or address
        if (
            not checked.is_global
            or checked.is_multicast
            or checked.is_loopback
            or checked.is_link_local
            or checked.is_private
            or checked.is_reserved
            or checked.is_unspecified
        ):
            raise Refused(f"{host} resolves to a non-public address ({address}); not connecting")
        if (family, sockaddr[0]) not in found:
            found.append((family, sockaddr[0]))
    if not found:
        raise FetchFailed(f"{host} resolves to no address")
    return found


class PinnedHTTPS(http.client.HTTPSConnection):
    """HTTPS to a checked address, verifying the certificate for the host name."""

    def __init__(self, host: str, address: str, context: ssl.SSLContext) -> None:
        super().__init__(host, 443, timeout=60, context=context)
        self._address = address

    def connect(self) -> None:
        raw = socket.create_connection((self._address, 443), self.timeout)
        self.sock = self._context.wrap_socket(raw, server_hostname=self.host)


def download(context: ssl.SSLContext, name: str, version: str, checksum: str, dest: Path) -> int:
    path = "/crates/{0}/{0}-{1}.crate".format(urllib.parse.quote(name, safe=""), urllib.parse.quote(version, safe=""))
    last: Exception | None = None
    for attempt in range(3):
        for _, address in public_addresses(CDN_HOST, 443):
            connection = PinnedHTTPS(CDN_HOST, address, context)
            try:
                connection.request("GET", path, headers={"User-Agent": "mitzo-core-judge", "Accept-Encoding": "identity"})
                response = connection.getresponse()
                if response.status >= 500:
                    raise http.client.HTTPException(f"HTTP {response.status}")
                if response.status != 200:
                    # Redirects included: the CDN serves crates directly, and
                    # a redirect is never followed to another destination.
                    raise FetchFailed(f"{name} {version}: HTTP {response.status} from {CDN_HOST}")
                digest = hashlib.sha256()
                size = 0
                out = dest / f"{name}-{version}.crate"
                fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o644)
                with os.fdopen(fd, "wb") as w:
                    while chunk := response.read(1 << 16):
                        size += len(chunk)
                        if size > MAX_CRATE_BYTES:
                            raise Refused(f"crate {name} {version} is larger than {MAX_CRATE_BYTES} bytes")
                        digest.update(chunk)
                        w.write(chunk)
                if digest.hexdigest() != checksum:
                    raise Refused(f"crate {name} {version} does not match its Cargo.lock checksum")
                return size
            except (OSError, http.client.HTTPException) as error:
                last = error
            finally:
                connection.close()
    raise FetchFailed(f"{name} {version}: {last}")


def fetch(listing: Path, dest: Path) -> None:
    crates = []
    for line in listing.read_text(encoding="ascii").splitlines():
        name, version, checksum = line.split(" ")
        if not CRATE_NAME.match(name) or not CRATE_VERSION.match(version) or not CHECKSUM.match(checksum):
            raise SystemExit("inputs: the crate list is malformed")
        crates.append((name, version, checksum))
    dest.mkdir(mode=0o755)
    context = ssl.create_default_context()
    total = 0
    with ThreadPoolExecutor(max_workers=8) as pool:
        for size in pool.map(lambda c: download(context, *c, dest), crates):
            total += size
            if total > MAX_TOTAL_BYTES:
                raise Refused("the candidate's dependencies are larger than the judge accepts")
    print(f"inputs: fetched {len(crates)} crate(s), {total} bytes, from {CDN_HOST}")


def guard_probe(host: str, port: int) -> None:
    addresses = public_addresses(host, port)
    family, address = addresses[0]
    with socket.socket(family, socket.SOCK_STREAM) as s:
        s.settimeout(5)
        s.connect((address, port))
    print(f"inputs: {host} is public; connected")


# --- paths ------------------------------------------------------------------


def paths(metadata: Path, snapshot_dir: Path) -> None:
    root = os.path.realpath(snapshot_dir)
    # Written in the sandbox's scratch, so read without following a symlink.
    data = read_regular(metadata, MAX_METADATA_BYTES)
    if data is None:
        raise Refused("cargo metadata wrote no output")
    try:
        doc = json.loads(data)
        packages = doc["packages"]
    except (ValueError, KeyError, TypeError):
        raise Refused("cargo metadata output is not valid") from None
    for package in packages:
        if package.get("source") is not None:
            continue
        manifest = package.get("manifest_path")
        try:
            inside = isinstance(manifest, str) and os.path.commonpath([root, os.path.normpath(manifest)]) == root
        except ValueError:
            inside = False
        if not inside:
            raise Refused(
                f"package '{safe(str(package.get('name')))}' is a path dependency outside the candidate"
            )


# --- render -----------------------------------------------------------------


def render(label: str, path: Path) -> None:
    token = secrets.token_hex(32)
    out = sys.stdout
    with open(path, "rb") as f:
        data = f.read(MAX_RENDER_BYTES + 1)
    truncated = len(data) > MAX_RENDER_BYTES
    data = data[:MAX_RENDER_BYTES]
    print(f"judge: output of {label} (untrusted; shown inert, workflow commands off):", flush=True)
    out.write(f"::stop-commands::{token}\n")
    text = data.decode("utf-8", errors="replace")
    for line in (text[:-1] if text.endswith("\n") else text).split("\n") if text else []:
        line = line.replace("\r", "")
        shown = "".join(ch if ch == "\t" or ch.isprintable() else "�" for ch in line)
        # Inert even if the stop were somehow ignored: indented, so `::` does
        # not start the line, and the legacy `##[` form is broken up.
        out.write("  | " + shown.replace("##[", "## [") + "\n")
    if truncated:
        out.write(f"  | ... output truncated at {MAX_RENDER_BYTES} bytes\n")
    out.write(f"::{token}::\n")
    out.flush()


def main(argv: list[str]) -> int:
    if len(argv) < 2:
        print(__doc__, file=sys.stderr)
        return MISUSE
    command, args = argv[1], argv[2:]
    try:
        if command == "snapshot" and len(args) == 2:
            snapshot(Path(args[0]), Path(args[1]))
        elif command == "toolchain" and len(args) == 2:
            channel = toolchain(Path(args[0]))
            Path(args[1]).write_text(channel + "\n", encoding="ascii")
            print(f"inputs: toolchain {channel} is within the judge's policy")
        elif command == "lockfile" and len(args) == 2:
            crates = lockfile(Path(args[0]))
            Path(args[1]).write_text("".join(f"{n} {v} {c}\n" for n, v, c in crates), encoding="ascii")
            print(f"inputs: Cargo.lock lists {len(crates)} crates.io crate(s) and no other source")
        elif command == "fetch" and len(args) == 2:
            fetch(Path(args[0]), Path(args[1]))
        elif command == "guard-probe" and len(args) == 2:
            guard_probe(args[0], int(args[1]))
        elif command == "paths" and len(args) == 2:
            paths(Path(args[0]), Path(args[1]))
        elif command == "render" and len(args) == 2:
            render(args[0], Path(args[1]))
        else:
            print(__doc__, file=sys.stderr)
            return MISUSE
    except Refused as error:
        print(f"judge: refused: {error}", file=sys.stderr)
        return REFUSED
    except FetchFailed as error:
        print(f"judge: fetching failed: {error}", file=sys.stderr)
        return FETCH_FAILED
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
