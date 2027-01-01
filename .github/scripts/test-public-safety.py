#!/usr/bin/env python3
"""Tests for check-public-safety.py, on real Git repositories. No network.

The private-looking text is put together at run time, so this file passes the
scan it tests.
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

CHECK = Path(__file__).resolve().parent / "check-public-safety.py"
PRIVATE = "/" + "Users/somebody"
OTHER = "/" + "Users/other"
SCRIPT = ".github/scripts/check-public-safety.py"
failed = False


def report(ok: bool, label: str) -> None:
    global failed
    print(("ok   " if ok else "FAIL ") + label)
    failed |= not ok


class Repo:
    def __init__(self, root: Path):
        self.root = root
        self.git("init", "-q", "-b", "main", "--template=")
        self.main = self.commit({"README.md": "hello\n"})
        self.git("switch", "-q", "-c", "work")

    def git(self, *args: str) -> str:
        identity = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]
        command = ["git", "-C", str(self.root), *identity, *args]
        return subprocess.run(command, check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, files: dict[str, str | None]) -> str:
        for name, text in files.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.unlink() if text is None else path.write_text(text, encoding="utf-8")
        self.git("add", "-A")
        self.git("commit", "-q", "--allow-empty", "-m", "work")
        return self.git("rev-parse", "HEAD")

    def check(self, *args: str) -> tuple[int, str]:
        own = self.root / SCRIPT
        command = [sys.executable, str(own if own.is_file() else CHECK), str(self.root), *args]
        done = subprocess.run(command, capture_output=True, text=True)
        return done.returncode, done.stdout + done.stderr

    def pull_request(self) -> tuple[int, str]:
        """Check out GitHub's merge commit for `work`, and scan it as CI does."""
        head = self.git("rev-parse", "work")
        self.git("switch", "-q", "--detach", "main")
        self.git("merge", "-q", "--no-ff", "--no-edit", head)
        return self.check("--pull-request", head)


def scenario(label: str, commits: list[dict[str, str | None]], want: int, *texts: str) -> None:
    with tempfile.TemporaryDirectory() as tmp:
        repo = Repo(Path(tmp))
        for files in commits:
            repo.commit(files)
        code, out = repo.pull_request()
        report(code == want and all(t in out for t in texts), label)
        if code != want:
            print(out)


scenario("ordinary commits pass", [{"a.md": "one\n"}, {"a.md": "two\n"}], 0, "no findings")
scenario("text in the final files is refused", [{"a.md": PRIVATE}], 1, "a.md:1: [local-path]")
scenario(
    "text that a later commit removes is refused, naming its commit",
    [{"a.md": f"one\n{PRIVATE}\n"}, {"a.md": "one\n"}], 1, "commit ", "a.md: [local-path]", "main's history",
)  # fmt: skip
scenario("a file that a later commit deletes is read", [{"a.md": PRIVATE}, {"a.md": None}], 1, "a.md: [local-path]")
scenario("an unusual file name is read", [{"ä \t[b].md": PRIVATE}, {"ä \t[b].md": None}], 1, "[local-path]")
scenario("an added line that looks like a file header is read", [{"a.md": f"++ b{PRIVATE}"}, {"a.md": None}], 1, "a.md")
scenario("the second finding of one line is read", [{"a.md": f"{PRIVATE} {OTHER}"}, {"a.md": None}], 1, OTHER)

exempt = f"a.md\t{PRIVATE}\ta reason\n"
allow = ".github/public-safety-allowlist.tsv"
scenario("the head's exemption covers the commits", [{"a.md": PRIVATE}, {"a.md": PRIVATE, allow: exempt}], 0)
scenario("an exemption is for one exact text", [{"a.md": OTHER}, {"a.md": PRIVATE, allow: exempt}], 1, OTHER)
scenario(
    "an exemption that a later commit removes is read",
    [{"a.md": PRIVATE, allow: exempt}, {"a.md": "one\n", allow: "# none\n"}], 1, f"{allow}: [local-path]",
)  # fmt: skip
scenario("so is one whose file is deleted", [{allow: exempt}, {allow: None}], 1, f"{allow}: [local-path]")
scenario(
    "text removed from the allowlist is read when other text stays",
    [{"a.md": PRIVATE, allow: f"# {OTHER}\n{exempt}"}, {allow: exempt}], 1, f"{allow}: [local-path]", OTHER,
)  # fmt: skip

script = CHECK.read_text(encoding="utf-8")
scenario("the scan's own rules pass", [{SCRIPT: script + "# one\n"}, {SCRIPT: script}], 0)
scenario(
    "text that a later commit removes from the scan is read",
    [{SCRIPT: f"{script}# {PRIVATE}\n"}, {SCRIPT: script}], 1, f"{SCRIPT}: [local-path]",
)  # fmt: skip

with tempfile.TemporaryDirectory() as tmp:
    repo = Repo(Path(tmp))
    repo.commit({"a.md": "one\n"})
    # Main gains the text itself: that commit is not this pull request's.
    repo.git("switch", "-q", "main")
    repo.commit({"b.md": PRIVATE})
    repo.commit({"b.md": None})
    repo.git("switch", "-q", "work")
    repo.git("merge", "-q", "--no-edit", "main")
    report(repo.pull_request()[0] == 0, "commits merged in from main are main's")

with tempfile.TemporaryDirectory() as tmp:
    repo = Repo(Path(tmp))
    head = repo.commit({"a.md": "one\n"})
    for label, sha in (("the head itself, not its merge commit", head), ("an empty head", "")):
        code, out = repo.check("--pull-request", sha)
        report(code == 1 and "cannot be scanned" in out, f"{label} is refused, not skipped")
    report(repo.check()[0] == 0, "without --pull-request only the files are scanned")

print("public safety tests: " + ("FAILED" if failed else "ok"))
sys.exit(failed)
