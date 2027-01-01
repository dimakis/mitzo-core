#!/usr/bin/env python3
"""Tests for the runner-economy rules (check-runner-economy.py).

Usage: test-runner-economy.py   (needs PyYAML and bash)

1. The lint passes on the repository and fails on each mutation that would
   spend macOS on a dead head or let a skipped check through.
2. The Judge's report step, run as written in judge.yml with a fake `gh`,
   posts exactly one `Judge (default branch)` status, and success only when
   the judge job succeeded.
3. The CI job's check step, run as written in ci.yml, fails on drafts and on
   any failed, cancelled or skipped job.
"""

from __future__ import annotations

import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import yaml

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
spec = importlib.util.spec_from_file_location("economy", HERE / "check-runner-economy.py")
assert spec and spec.loader
economy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(economy)

failures = 0


def report(ok: bool, label: str, detail: str = "") -> None:
    global failures
    print(("ok   " if ok else "FAIL ") + label)
    if not ok:
        failures += 1
        if detail:
            print("     " + detail.replace("\n", "\n     "))


# 1. The lint and its mutations.


def mutated(edit) -> list[str]:
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        shutil.copytree(REPO / ".github", root / ".github")
        for manifest in ["Cargo.toml", *REPO.glob("apps/*/Cargo.toml"), *REPO.glob("crates/*/Cargo.toml")]:
            copy = root / (REPO / manifest).relative_to(REPO)
            copy.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(REPO / manifest, copy)
        edit(root / ".github")
        return economy.check(root)


def edit_yaml(name: str, change):
    def edit(github: Path) -> None:
        path = github / "workflows" / name
        doc = yaml.safe_load(path.read_text())
        change(doc)
        path.write_text(yaml.safe_dump(doc, sort_keys=False))

    return edit


def macos_job(doc: dict) -> dict:
    return next(j for j in doc["jobs"].values() if j.get("name") == "Rust (macos-latest)")


def ci_job(doc: dict) -> dict:
    return next(j for j in doc["jobs"].values() if j.get("name") == "CI")


problems = economy.check(REPO)
report(not problems, "the repository passes", "\n".join(problems))

MUTATIONS = {
    "drafts no longer re-run when marked ready": edit_yaml(
        "ci.yml", lambda d: d[True]["pull_request"].__setitem__("types", ["opened", "synchronize", "reopened"])
    ),
    "macOS no longer waits for Linux": edit_yaml("ci.yml", lambda d: macos_job(d).pop("needs")),
    "macOS runs on drafts": edit_yaml("ci.yml", lambda d: macos_job(d).__setitem__("if", "github.event_name == 'push' || true")),
    "macOS runs even when Linux failed": edit_yaml(
        "ci.yml",
        lambda d: macos_job(d).__setitem__(
            "if", "always() && (github.event_name == 'push' || github.event.pull_request.draft == false)"
        ),
    ),
    "a second, unguarded macOS job": edit_yaml(
        "ci.yml", lambda d: d["jobs"].__setitem__("extra", {"runs-on": "macos-latest", "steps": [{"run": "true"}]})
    ),
    "the required macOS check is renamed": edit_yaml(
        "ci.yml", lambda d: macos_job(d).__setitem__("name", "Rust (macOS)")
    ),
    "CI stops needing the macOS job": edit_yaml("ci.yml", lambda d: ci_job(d)["needs"].remove("rust-macos")),
    "CI stops failing on drafts": edit_yaml(
        "ci.yml", lambda d: ci_job(d)["steps"][0]["env"].pop("DRAFT")
    ),
    "the Judge judges red CI": edit_yaml(
        "judge.yml",
        lambda d: d["jobs"]["judge"].__setitem__(
            "if", "github.event_name != 'workflow_run' || github.event.workflow_run.event == 'pull_request'"
        ),
    ),
    "the Judge is grouped per commit": edit_yaml(
        "judge.yml",
        lambda d: d["jobs"]["judge"]["concurrency"].__setitem__(
            "group", "judge-${{ github.event_name }}-${{ github.event.workflow_run.head_sha || github.sha }}"
        ),
    ),
    "the Judge no longer cancels in progress": edit_yaml(
        "judge.yml", lambda d: d["jobs"]["judge"]["concurrency"].__setitem__("cancel-in-progress", False)
    ),
    "supersede is removed": edit_yaml("judge.yml", lambda d: d["jobs"].pop("supersede")),
    "supersede uses another group": edit_yaml(
        "judge.yml", lambda d: d["jobs"]["supersede"]["concurrency"].__setitem__("group", "elsewhere")
    ),
    "reports for one commit are no longer ordered": edit_yaml(
        "judge.yml", lambda d: d["jobs"]["report"].pop("concurrency")
    ),
    "a waiting report is no longer cancelled by a newer one": edit_yaml(
        "judge.yml", lambda d: d["jobs"]["report"]["concurrency"].__setitem__("cancel-in-progress", False)
    ),
    "reports are grouped per branch, not per commit": edit_yaml(
        "judge.yml",
        lambda d: d["jobs"]["report"]["concurrency"].__setitem__(
            "group", "judge-report-${{ github.event.workflow_run.head_branch }}"
        ),
    ),
    "the report job shares the judge job's group": edit_yaml(
        "judge.yml",
        lambda d: d["jobs"]["report"].__setitem__("concurrency", dict(d["jobs"]["judge"]["concurrency"])),
    ),
    "the report job no longer runs always()": edit_yaml(
        "judge.yml",
        lambda d: d["jobs"]["report"].__setitem__("if", "github.event_name == 'workflow_run'"),
    ),
    "the judge job runs on macOS again": edit_yaml(
        "judge.yml", lambda d: d["jobs"]["judge"].__setitem__("runs-on", "macos-latest")
    ),
    "admission runs on every push to main": edit_yaml(
        "admission.yml", lambda d: d[True]["push"].pop("paths")
    ),
    "admission runs on pull requests that touch nothing it tests": edit_yaml(
        "admission.yml", lambda d: d[True]["pull_request"].pop("paths")
    ),
    "admission's macOS job runs on drafts": edit_yaml(
        "admission.yml",
        lambda d: d["jobs"]["suites"].__setitem__("if", "github.event_name != 'pull_request'"),
    ),
    "the services' macOS tests run on every pull request": edit_yaml(
        "services-macos.yml", lambda d: d[True]["pull_request"].pop("paths")
    ),
    "the services' macOS tests run on every push to main": edit_yaml(
        "services-macos.yml", lambda d: d[True]["push"].pop("paths")
    ),
    "the services' macOS tests run on drafts": edit_yaml(
        "services-macos.yml", lambda d: d["jobs"]["services"].pop("if")
    ),
}
for crate in ("apps/services", "crates/client-events", "crates/client-transport", "crates/crypto-provider"):

    def without(doc: dict, path: str = f"{crate}/**") -> None:
        for event in ("pull_request", "push"):
            doc[True][event]["paths"].remove(path)

    MUTATIONS[f"a change to {crate} skips the services' macOS tests"] = edit_yaml("services-macos.yml", without)
for label, edit in MUTATIONS.items():
    report(bool(mutated(edit)), f"refused: {label}")


# A crate that the services process comes to be built from, in each way a
# manifest can say so, is missed in the filter. Nothing it is built from today
# depends on this one.
NEW = "crates/journal"


def depends(*edits: tuple[str, str, str]):
    """Adds `line` under `table` in the manifest in `directory`, for each edit."""

    def edit(github: Path) -> None:
        for directory, table, line in edits:
            path = github.parent / directory / "Cargo.toml"
            before, header, after = path.read_text().partition(f"[{table}]\n")
            path.write_text(f"{before}[{table}]\n{line}\n{after}")

    return edit


DEPENDENCIES = {
    "a new dependency": depends(("apps/services", "dependencies", f'new = {{ path = "../../{NEW}" }}')),
    "a new build dependency": depends(
        ("apps/services", "build-dependencies", f'new = {{ path = "../../{NEW}" }}')
    ),
    "a new dependency on macOS only": depends(
        ("apps/services", "target.'cfg(target_os = \"macos\")'.dependencies", f'new = {{ path = "../../{NEW}" }}')
    ),
    "a new dependency of a dependency": depends(
        ("crates/client-transport", "dependencies", f'new = {{ path = "../../{NEW}" }}')
    ),
    "a new dependency inherited from the workspace": depends(
        (".", "workspace.dependencies", f'new = {{ path = "{NEW}" }}'),
        ("apps/services", "dependencies", "new = { workspace = true }"),
    ),
}
for label, edit in DEPENDENCIES.items():
    found = mutated(edit)
    missed = f"services-macos.yml: the paths filter must name {NEW}/**"
    report(missed in found, f"refused: {label} that the services' macOS tests miss", "\n".join(found))


def orphan_requirement(github: Path) -> None:
    path = github / "rulesets/main.json"
    ruleset = json.loads(path.read_text())
    for rule in ruleset["rules"]:
        if rule.get("type") == "required_status_checks":
            rule["parameters"]["required_status_checks"].append({"context": "Gone", "integration_id": 15368})
    path.write_text(json.dumps(ruleset))


report(bool(mutated(orphan_requirement)), "refused: a required Actions check that no job provides")


# 2. The Judge report step, as written.


def step_script(workflow: str, job: str, step_name_prefix: str) -> str:
    doc = yaml.safe_load((REPO / ".github/workflows" / workflow).read_text())
    for step in doc["jobs"][job]["steps"]:
        if str(step.get("name", "")).startswith(step_name_prefix):
            return step["run"]
    raise SystemExit(f"{workflow}: no step starting {step_name_prefix!r} in job {job}")


def run_report(result: str, conclusion: str) -> list[list[str]]:
    script = step_script("judge.yml", "report", "Post")
    with tempfile.TemporaryDirectory() as tmp:
        log = Path(tmp) / "gh.log"
        fake = Path(tmp) / "gh"
        fake.write_text('#!/usr/bin/env bash\nprintf "%s\\0" "$@" >>"$GH_LOG"\nprintf "\\n" >>"$GH_LOG"\n')
        fake.chmod(0o755)
        env = {
            "PATH": f"{tmp}:{os.environ['PATH']}",
            "GH_LOG": str(log),
            "REPO": "owner/repo",
            "SHA": "a" * 40,
            "RESULT": result,
            "CI_CONCLUSION": conclusion,
            "RUN_URL": "https://example.com/run",
        }
        done = subprocess.run(["bash", "-euo", "pipefail", "-c", script], env=env, capture_output=True, text=True)
        if done.returncode != 0:
            raise AssertionError(f"report step exited {done.returncode}: {done.stderr}")
        calls = log.read_text().splitlines() if log.exists() else []
        return [call.split("\0")[:-1] for call in calls if call]


def posted(call: list[str]) -> dict[str, str]:
    fields = {}
    for i, arg in enumerate(call):
        if arg == "-f" and i + 1 < len(call):
            key, _, value = call[i + 1].partition("=")
            fields[key] = value
    return fields


CASES = [
    ("success", "success", "success", "accepted"),
    ("failure", "success", "failure", "refused"),
    ("cancelled", "success", "failure", "Superseded"),
    ("skipped", "failure", "failure", "CI not green (failure)"),
    ("skipped", "cancelled", "failure", "Superseded: CI was cancelled"),
    ("skipped", "timed_out", "failure", "CI not green (timed_out)"),
    ("skipped", "", "failure", "CI not green (unknown)"),
    ("", "", "failure", "Judge result: unknown"),
]
for result, conclusion, want_state, want_text in CASES:
    label = f"report: judge {result or '<empty>'}, CI {conclusion or '<empty>'} posts {want_state}"
    try:
        calls = run_report(result, conclusion)
        fields = posted(calls[0]) if len(calls) == 1 else {}
        ok = (
            len(calls) == 1
            # --include returns the response headers, which the rate-limit
            # retry reads (test_judge_report.py covers the retry itself).
            and calls[0][:5] == ["api", "--include", "--method", "POST", "repos/owner/repo/statuses/" + "a" * 40]
            and fields.get("state") == want_state
            and fields.get("context") == "Judge (default branch)"
            and want_text in fields.get("description", "")
            and len(fields.get("description", "")) <= 140
        )
        report(ok, label, f"calls: {calls}")
    except AssertionError as error:
        report(False, label, str(error))


# 3. The CI job's check step, as written.


def run_aggregator(results: dict[str, str], draft: str) -> int:
    script = step_script("ci.yml", "ci", "Check all jobs")
    needs = {job: {"result": result, "outputs": {}} for job, result in results.items()}
    env = {"PATH": os.environ["PATH"], "RESULTS": json.dumps(needs, indent=2), "DRAFT": draft}
    return subprocess.run(["bash", "-eo", "pipefail", "-c", script], env=env, capture_output=True).returncode


ALL = ["rust-linux", "rust-macos", "workflow-policy", "public-safety", "secret-scan"]
green = {job: "success" for job in ALL}
report(run_aggregator(green, "false") == 0, "CI: all green and not a draft passes")
report(run_aggregator(green, "true") != 0, "CI: a draft fails even when every job ran green")
for bad in ("skipped", "failure", "cancelled"):
    report(run_aggregator({**green, "rust-macos": bad}, "false") != 0, f"CI: macOS {bad} fails")
report(
    run_aggregator({**green, "rust-linux": "failure", "rust-macos": "skipped"}, "false") != 0,
    "CI: Linux failure with macOS skipped fails",
)

if failures:
    print(f"\n{failures} runner-economy test(s) failed")
    sys.exit(1)
print("\nrunner economy tests: ok")
