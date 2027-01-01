#!/usr/bin/env python3
"""CI builds and tests the application's crates on Linux, never on macOS.

The workspace holds the kernel's crates (crates/) and the application's
(apps/). The macOS job builds the kernel only, so that application code can
never fail a kernel pull request's macOS job and an apps-only pull request
can skip macOS safely (see ci-scope.sh). The Linux job covers everything. The
services process's tests also run on macOS in a workflow of their own, which is
not a required check (services-macos.yml).

Checks, for every workspace member under apps/:
- each `cargo clippy` and `cargo test` step of `Rust (macos-latest)` has
  `--exclude <package>`;
- the `Rust (ubuntu-latest)` job runs `cargo test --workspace` and
  `cargo clippy --workspace` with no `--exclude`.

Usage: check-app-excludes.py [repository-root]
"""

from __future__ import annotations

import sys
import tomllib
from pathlib import Path

import yaml

MACOS = "Rust (macos-latest)"
LINUX = "Rust (ubuntu-latest)"


def app_packages(root: Path) -> list[str]:
    workspace = tomllib.loads((root / "Cargo.toml").read_text())
    members = workspace.get("workspace", {}).get("members", [])
    names = []
    for member in members:
        if not member.startswith("apps/"):
            continue
        for manifest in sorted(root.glob(f"{member}/Cargo.toml")):
            package = tomllib.loads(manifest.read_text()).get("package", {})
            if "name" in package:
                names.append(package["name"])
    return names


def job(doc: dict, name: str) -> dict | None:
    for j in (doc.get("jobs") or {}).values():
        if (j or {}).get("name") == name:
            return j
    return None


def cargo_runs(j: dict, tool: str) -> list[str]:
    runs = []
    for step in j.get("steps") or []:
        run = " ".join(str(step.get("run") or "").split())
        if f"cargo {tool}" in run:
            runs.append(run)
    return runs


def check(root: Path) -> list[str]:
    problems = []
    doc = yaml.safe_load((root / ".github/workflows/ci.yml").read_text())
    apps = app_packages(root)
    macos, linux = job(doc, MACOS), job(doc, LINUX)
    if macos is None or linux is None:
        return [f"ci.yml: jobs {MACOS!r} and {LINUX!r} must exist"]
    for tool in ("clippy", "test"):
        mac_runs = cargo_runs(macos, tool)
        if not mac_runs:
            problems.append(f"ci.yml: {MACOS!r} has no `cargo {tool}` step")
        for run in mac_runs:
            for name in apps:
                if f"--exclude {name}" not in run:
                    problems.append(
                        f"ci.yml: {MACOS!r} `cargo {tool}` must have `--exclude {name}`: {run}"
                    )
        linux_runs = [r for r in cargo_runs(linux, tool) if "--workspace" in r]
        if not linux_runs:
            problems.append(f"ci.yml: {LINUX!r} has no `cargo {tool} --workspace` step")
        for run in linux_runs:
            if "--exclude" in run:
                problems.append(f"ci.yml: {LINUX!r} must cover every crate: {run}")
    return problems


def main() -> int:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else ".")
    problems = check(root)
    for p in problems:
        print(f"::error::{p}", file=sys.stderr)
    if problems:
        return 1
    print(f"app excludes: ok ({', '.join(app_packages(root)) or 'no app crates yet'})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
