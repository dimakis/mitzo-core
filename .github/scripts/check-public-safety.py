#!/usr/bin/env python3
"""Fail if tracked files contain private information.

This repository is public. Its design work happens in a private workspace, and
nothing from there may leak in: local paths, conversation or work-item
identifiers, personal email addresses, or references to the private workspace.

Usage: check-public-safety.py [ROOT]

Scans every file tracked by Git under ROOT (default: current directory).

Exemptions live only in .github/public-safety-allowlist.tsv, a protected path,
so adding one needs the owner's review. Each line is

    <file path><TAB><exact matched text><TAB><reason>

The reason is required. An entry exempts that exact text in that one file. An
entry that no longer matches anything is reported, so stale exemptions do not
linger. There is no inline exemption marker.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ALLOWLIST = Path(".github/public-safety-allowlist.tsv")

# (name, pattern, why)
RULES: list[tuple[str, re.Pattern[str], str]] = [
    (
        "local-path",
        re.compile(r"(/Users/[A-Za-z0-9._-]+|/home/(?!runner\b)[a-z][a-z0-9._-]*|[A-Za-z]:\\Users\\)"),
        "absolute path inside a personal home directory",
    ),
    (
        "uuid",
        re.compile(r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b"),
        "UUID (conversation, account or request identifiers look like this)",
    ),
    (
        "work-item-id",
        re.compile(r"(?<![0-9a-fA-F])(?:[0-9a-f]{16}|[0-9a-f]{32})(?![0-9a-fA-F])"),
        "16- or 32-hex identifier (private work-item and artifact IDs look like this)",
    ),
    (
        "short-chat-id",
        re.compile(r"\bchat\s+`?[0-9a-f]{8}\b", re.IGNORECASE),
        "abbreviated conversation identifier",
    ),
    (
        "email",
        re.compile(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b"),
        "email address",
    ),
    (
        "private-workspace",
        re.compile(
            r"(dimakis/mgmt\b|\bTelos\b|repository-tasks|\.claude-mitzo|kernel-v1\.md|kernel-contract\.md)",
            re.IGNORECASE,
        ),
        "reference to the private management workspace or its documents",
    ),
]

SKIP_SUFFIXES = {".png", ".jpg", ".jpeg", ".gif", ".ico", ".pdf", ".zip", ".gz"}


def is_public_email(address: str) -> bool:
    """No-reply and documentation addresses identify nobody."""
    local, _, domain = address.lower().partition("@")
    return (
        "noreply" in local
        or domain.endswith("noreply.github.com")
        or domain in {"example.com", "example.org", "example.net"}
    )


def tracked_files(root: Path) -> list[str]:
    out = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z"],
        check=True,
        capture_output=True,
    ).stdout
    return [p for p in out.decode().split("\0") if p]


def load_allowlist(root: Path) -> tuple[dict[tuple[str, str], int], list[str]]:
    """Return {(path, text): line number} and any problems with the file."""
    entries: dict[tuple[str, str], int] = {}
    problems: list[str] = []
    path = root / ALLOWLIST
    if not path.is_file():
        return entries, problems
    for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        fields = line.split("\t")
        if len(fields) != 3 or not all(f.strip() for f in fields):
            problems.append(
                f"{ALLOWLIST}:{lineno}: an exemption needs exactly three tab-separated "
                "fields, all non-empty: path, exact text, reason"
            )
            continue
        entries[(fields[0], fields[1])] = lineno
    return entries, problems


def scan(root: Path) -> list[str]:
    me = Path(__file__).resolve()
    allowed, problems = load_allowlist(root)
    used: set[tuple[str, str]] = set()
    for rel in tracked_files(root):
        path = root / rel
        if (
            path.resolve() == me
            or Path(rel) == ALLOWLIST
            or path.suffix.lower() in SKIP_SUFFIXES
            or not path.is_file()
        ):
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            problems.append(f"{rel}: not UTF-8 text; cannot be scanned")
            continue
        for lineno, line in enumerate(text.splitlines(), 1):
            for name, pattern, why in RULES:
                for match in pattern.finditer(line):
                    found = match.group(0)
                    if name == "email" and is_public_email(found):
                        continue
                    if (rel, found) in allowed:
                        used.add((rel, found))
                        continue
                    problems.append(f"{rel}:{lineno}: [{name}] {why}: {found!r}")
                    break
    for key, lineno in allowed.items():
        if key not in used:
            problems.append(f"{ALLOWLIST}:{lineno}: stale exemption, matches nothing: {key[0]} {key[1]!r}")
    return problems


def main() -> int:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
    problems = scan(root)
    for p in problems:
        print(p)
    if problems:
        print(f"\npublic-safety: {len(problems)} finding(s). This repository is public; remove them.")
        return 1
    print("public-safety: no findings")
    return 0


if __name__ == "__main__":
    sys.exit(main())
