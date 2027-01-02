#!/usr/bin/env python3
"""Fail if tracked files contain private information.

This repository is public. Its design work happens in a private workspace, and
nothing from there may leak in: local paths, conversation or work-item
identifiers, personal email addresses, or references to the private workspace.

Usage: check-public-safety.py [ROOT] [--pull-request HEAD_SHA]

Scans every file tracked by Git under ROOT (default: current directory).

With --pull-request it also scans what each commit of the pull request adds. A
rebase merge puts those commits on main one by one, so text that one commit adds
and a later one removes would stay in main's history. ROOT must then be GitHub's
merge commit for that head; anything else is refused, never skipped.

Exemptions live only in .github/public-safety-allowlist.tsv, a protected path,
so adding one needs the owner's review. Each line is

    <file path><TAB><exact matched text><TAB><reason>

The reason is required. An entry exempts that exact text in that one file. An
entry that no longer matches anything is reported, so stale exemptions do not
linger. There is no inline exemption marker.
"""

from __future__ import annotations

import argparse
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


def not_text(rel: str) -> bool:
    return Path(rel).suffix.lower() in SKIP_SUFFIXES


def owner_reviewed(root: Path, rel: str) -> bool:
    """This script and the allowlist must name what they look for, so their final
    text is left to the owner's review."""
    return (root / rel).resolve() == Path(__file__).resolve() or Path(rel) == ALLOWLIST


def findings(line: str) -> list[tuple[str, str, str]]:
    """Every (rule, why, exact text) in a line."""
    return [
        (name, why, match.group(0))
        for name, pattern, why in RULES
        for match in pattern.finditer(line)
        if not (name == "email" and is_public_email(match.group(0)))
    ]


def scan(root: Path) -> list[str]:
    allowed, problems = load_allowlist(root)
    used: set[tuple[str, str]] = set()
    for rel in tracked_files(root):
        path = root / rel
        if not_text(rel) or owner_reviewed(root, rel) or not path.is_file():
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            problems.append(f"{rel}: not UTF-8 text; cannot be scanned")
            continue
        for lineno, line in enumerate(text.splitlines(), 1):
            reported: set[str] = set()
            for name, why, found in findings(line):
                if (rel, found) in allowed:
                    used.add((rel, found))
                elif name not in reported:
                    reported.add(name)
                    problems.append(f"{rel}:{lineno}: [{name}] {why}: {found!r}")
    for key, lineno in allowed.items():
        if key not in used:
            problems.append(f"{ALLOWLIST}:{lineno}: stale exemption, matches nothing: {key[0]} {key[1]!r}")
    return problems


def git(root: Path, *args: str) -> str:
    out = subprocess.run(["git", "-C", str(root), *args], check=True, capture_output=True).stdout
    return out.decode("utf-8", errors="replace")


def head_texts(root: Path, head: str, rel: str) -> set[str]:
    """The exact texts the rules match in the head's version of a file, if it has one."""
    if not git(root, "--literal-pathspecs", "ls-tree", "-z", head, "--", rel):
        return set()
    return {found for line in git(root, "show", f"{head}:{rel}").split("\n") for _, _, found in findings(line)}


def scan_commits(root: Path, head: str) -> list[str]:
    """What each of the pull request's own commits adds. Merge commits are left
    out, as a rebase merge leaves them out. The exemptions are the head's. The
    owner reviews the final text of the owner-reviewed files, never what a later
    commit took out again, so there only text that the head still has passes."""
    parents = git(root, "rev-list", "--parents", "-n", "1", "HEAD").split()[1:]
    if len(parents) != 2 or parents[1] != head:
        return [f"HEAD is not GitHub's merge commit for {head!r}; its commits cannot be scanned"]
    allowed, _ = load_allowlist(root)
    problems: list[str] = []
    for commit in git(root, "rev-list", "--reverse", "--no-merges", f"{parents[0]}..{head}").split():
        # -z keeps unusual names unquoted; no renames, so a moved file is read whole.
        names = git(root, "diff-tree", "--root", "--no-commit-id", "--name-only", "--no-renames", "-r", "-z", commit)
        for rel in filter(None, names.split("\0")):
            if not_text(rel):
                continue
            reviewed = head_texts(root, head, rel) if owner_reviewed(root, rel) else set()
            # After the first hunk header, a line that starts with + is an added one.
            patch = git(
                root, "--literal-pathspecs", "diff-tree", "--root", "--no-commit-id", "-p", "-U0", "--text",
                "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames", commit, "--", rel,
            )  # fmt: skip
            hunks = re.split(r"(?m)^@@ .*$", patch, maxsplit=1)
            for line in hunks[1].split("\n") if len(hunks) == 2 else []:
                if not line.startswith("+"):
                    continue
                for name, why, found in findings(line[1:]):
                    if (rel, found) not in allowed and found not in reviewed:
                        problems.append(f"commit {commit[:12]}, {rel}: [{name}] {why}: {found!r}")
    if problems:
        problems.append(
            "These commits would stay in main's history. Push the work again as a new branch without them."
        )
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description="Fail if tracked files contain private information.")
    parser.add_argument("root", nargs="?", default=".")
    parser.add_argument("--pull-request", metavar="HEAD_SHA")
    args = parser.parse_args()
    root = Path(args.root).resolve()
    problems = scan(root)
    if args.pull_request is not None:
        problems += scan_commits(root, args.pull_request)
    for p in problems:
        print(p)
    if problems:
        print(f"\npublic-safety: {len(problems)} finding(s). This repository is public; remove them.")
        return 1
    print("public-safety: no findings")
    return 0


if __name__ == "__main__":
    sys.exit(main())
