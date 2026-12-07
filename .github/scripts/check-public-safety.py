#!/usr/bin/env python3
"""Fail if tracked files contain private information.

This repository is public. Its design work happens in a private workspace, and
nothing from there may leak in: local paths, conversation or work-item
identifiers, personal email addresses, or references to the private workspace.

Usage: check-public-safety.py [ROOT]

Scans every file tracked by Git under ROOT (default: current directory). A line
can be exempted only by an inline marker `public-safety: allow` together with a
reason; this script and the files under .github/ are protected paths, so a new
exemption needs the owner's review.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ALLOW_MARKER = "public-safety: allow"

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


def is_public_email(address: str) -> bool:
    """No-reply and documentation addresses identify nobody."""
    local, _, domain = address.lower().partition("@")
    return (
        "noreply" in local
        or domain.endswith("noreply.github.com")
        or domain in {"example.com", "example.org", "example.net"}
    )


SKIP_SUFFIXES ={".png", ".jpg", ".jpeg", ".gif", ".ico", ".pdf", ".zip", ".gz"}


def tracked_files(root: Path) -> list[Path]:
    out = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z"],
        check=True,
        capture_output=True,
    ).stdout
    return [root / p for p in out.decode().split("\0") if p]


def scan(root: Path) -> list[str]:
    me = Path(__file__).resolve()
    problems: list[str] = []
    for path in tracked_files(root):
        if path.resolve() == me or path.suffix.lower() in SKIP_SUFFIXES or not path.is_file():
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            problems.append(f"{path.relative_to(root)}: not UTF-8 text; cannot be scanned")
            continue
        for lineno, line in enumerate(text.splitlines(), 1):
            if ALLOW_MARKER in line:
                continue
            for name, pattern, why in RULES:
                for match in pattern.finditer(line):
                    if name == "email" and is_public_email(match.group(0)):
                        continue
                    problems.append(
                        f"{path.relative_to(root)}:{lineno}: [{name}] {why}: {match.group(0)!r}"
                    )
                    break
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
