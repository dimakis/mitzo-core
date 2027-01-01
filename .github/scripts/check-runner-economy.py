#!/usr/bin/env python3
"""Lint CI and the Judge for runner economy without loosening any gate.

Usage: check-runner-economy.py [ROOT]   (needs PyYAML)

macOS runners are scarce and every macOS build is cold, so macOS never runs on
drafts and never outlasts a cancelled run. A head that fails on Linux still
spends one (docs/merge-gate.md). This keeps the workflows in that shape:

CI (ci.yml)
1. Pull requests trigger on opened, synchronize, reopened and
   ready_for_review, so marking a draft ready runs macOS without a push.
2. Exactly one job runs on macOS, named `Rust (macos-latest)` (a required
   check). It needs no other job, so it starts with the Linux jobs and CI takes
   as long as its slowest job, not their sum. Its `if` admits only pushes and
   pull requests that are not drafts, and never outlives a cancelled run. A
   Linux job checks the formatting, which the macOS job does not.
3. The `CI` job (a required check) runs always(), needs every other CI job,
   and fails on drafts and on any failed, cancelled or skipped job, so a
   skipped macOS job can never count as a pass.
4. Every required check bound to GitHub Actions in the main ruleset is the
   name of a job in some workflow, so a rename cannot orphan a requirement.
   `Judge log` needs, and names, the one job that runs test-judge-run.sh.

Judge (judge.yml)
5. The judge job judges a pull request only when its CI concluded success.
6. Pull-request runs are grouped per pull request (head repository and
   branch), not per commit, with cancel-in-progress.
7. A `supersede` job joins the same group when CI did not succeed, so a newer
   head whose CI failed or was cancelled still cancels an older Judge run.
8. The report job runs always() after the judge job, so every pull-request
   head gets a verdict. test-runner-economy.py checks what it posts. It has
   its own concurrency group per commit with cancel-in-progress: a report can
   wait out a rate limit, and an older run's delayed verdict must never land
   after a newer run's verdict for the same commit.
9. No Judge job runs on macOS. The judging is host-neutral and the judge
   contains the candidate with a Linux sandbox (judge/contain.sh).

Admission and the services' macOS tests (admission.yml and
services-macos.yml, when present). Neither is a required check.
10. They run only where they test something: pull_request and push share one
    paths filter, and pull_request has the same types as CI.
11. Their macOS jobs never run on drafts.
12. The services' filter names apps/services and every crate the program is
    built from, so a new dependency cannot go untested on macOS.
"""

from __future__ import annotations

import json
import os
import shlex
import sys
import tomllib
from pathlib import Path

import yaml

GITHUB_ACTIONS_APP = 15368
MACOS_CHECK = "Rust (macos-latest)"
SERVICES = "services-macos.yml"
PR_TYPES = {"opened", "synchronize", "reopened", "ready_for_review"}


def load(path: Path) -> dict:
    return yaml.safe_load(path.read_text(encoding="utf-8")) or {}


def triggers(doc: dict) -> object:
    # YAML 1.1 reads a bare `on` key as the boolean True.
    return doc.get("on", doc.get(True))


def needs(job: dict) -> list[str]:
    value = job.get("needs") or []
    return [value] if isinstance(value, str) else list(value)


def text(value: object) -> str:
    return " ".join(str(value).split()) if value is not None else ""


def group_of(job: dict) -> tuple[str, object]:
    concurrency = job.get("concurrency") or {}
    if isinstance(concurrency, str):
        return text(concurrency), None
    return text(concurrency.get("group")), concurrency.get("cancel-in-progress")


def is_macos(job: dict) -> bool:
    return "macos" in text(job.get("runs-on"))


def runs(job: dict, script: str) -> list[str]:
    """The job's `run` steps that mention `script`."""
    return [str(s["run"]) for s in (job or {}).get("steps") or [] if script in str(s.get("run"))]


def check_judge_log(jobs: dict) -> list[str]:
    tested = [job_id for job_id, job in jobs.items() if runs(job, "test-judge-run.sh")]
    readers = [(job, run) for job in jobs.values() for run in runs(job, "check-judge-log.sh")]
    if len(tested) != 1 or len(readers) != 1:
        return [
            "ci.yml: exactly one job must run test-judge-run.sh and one step check-judge-log.sh; "
            f"found {len(tested)} and {len(readers)}"
        ]
    (job, run), name = readers[0], jobs[tested[0]].get("name")
    problems = []
    if tested[0] not in needs(job):
        problems.append(f"ci.yml: the job that runs check-judge-log.sh must need {tested[0]!r}")
    if shlex.split(run)[-1] != name:
        problems.append(f"ci.yml: check-judge-log.sh must be given the job name {name!r}; found {run.strip()!r}")
    return problems


def check_ci(doc: dict) -> list[str]:
    problems: list[str] = []
    jobs: dict = doc.get("jobs") or {}
    on = triggers(doc) or {}
    pr = on.get("pull_request") if isinstance(on, dict) else None
    types = set((pr or {}).get("types") or []) if isinstance(pr, dict) else set()
    if not PR_TYPES <= types:
        problems.append(f"ci.yml: pull_request types must include {sorted(PR_TYPES)}; found {sorted(types)}")

    macos = {job_id: job for job_id, job in jobs.items() if is_macos(job or {})}
    named = [job_id for job_id, job in jobs.items() if (job or {}).get("name") == MACOS_CHECK]
    if len(named) != 1:
        problems.append(f"ci.yml: exactly one job must be named {MACOS_CHECK!r}; found {len(named)}")
    elif set(macos) != set(named):
        problems.append(f"ci.yml: only the {MACOS_CHECK!r} job may run on macOS; macOS jobs: {sorted(macos)}")
    else:
        job = jobs[named[0]]
        condition = text(job.get("if"))
        if needs(job):
            problems.append(f"ci.yml: {MACOS_CHECK!r} must start with the Linux jobs; it needs {needs(job)}")
        for required in ("github.event_name == 'push'", "github.event.pull_request.draft == false"):
            if required not in condition:
                problems.append(f"ci.yml: {MACOS_CHECK!r} `if` must contain {required!r}; found {condition!r}")
        if "always()" in condition or "!cancelled()" in condition:
            problems.append(f"ci.yml: {MACOS_CHECK!r} must not run once its CI run is cancelled")

    # The repository's own workspace: the Judge's runner has a directory of its own.
    formatted = [
        job_id for job_id, job in jobs.items()
        if "ubuntu" in text((job or {}).get("runs-on"))
        and any(
            "cargo fmt --all --check" in text(step.get("run")) and not step.get("working-directory")
            for step in job.get("steps") or []
        )
    ]
    if not formatted:
        problems.append("ci.yml: a Linux job must run `cargo fmt --all --check` at the root")
    problems += check_judge_log(jobs)

    aggregators = [job_id for job_id, job in jobs.items() if (job or {}).get("name") == "CI"]
    if len(aggregators) != 1:
        problems.append(f"ci.yml: exactly one job must be named 'CI'; found {len(aggregators)}")
    else:
        job = jobs[aggregators[0]]
        others = set(jobs) - {aggregators[0]}
        if text(job.get("if")) != "always()":
            problems.append("ci.yml: the CI job must run if: always()")
        missing = sorted(others - set(needs(job)))
        if missing:
            problems.append(f"ci.yml: the CI job must need every other job; missing {missing}")
        steps = job.get("steps") or []
        if not any("skipped" in text(step.get("run")) for step in steps):
            problems.append("ci.yml: the CI job must fail on skipped jobs")
        drafts = [
            step for step in steps
            if text((step.get("env") or {}).get("DRAFT")) == "${{ github.event.pull_request.draft == true }}"
            and '"$DRAFT" == "true"' in text(step.get("run"))
        ]
        if not drafts:
            problems.append("ci.yml: the CI job must fail on drafts (DRAFT from github.event.pull_request.draft)")
    return problems


def check_judge(doc: dict) -> list[str]:
    problems: list[str] = []
    jobs: dict = doc.get("jobs") or {}
    judge, supersede, report = (jobs.get(k) for k in ("judge", "supersede", "report"))
    if not judge or not supersede or not report:
        return ["judge.yml: needs the jobs judge, supersede and report"]

    if "github.event.workflow_run.conclusion == 'success'" not in text(judge.get("if")):
        problems.append("judge.yml: the judge job must require workflow_run.conclusion == 'success'")

    group, cancel = group_of(judge)
    for required in ("workflow_run.head_repository.full_name", "workflow_run.head_branch"):
        if required not in group:
            problems.append(f"judge.yml: the judge job's group must be keyed on {required}")
    if "head_sha" in group:
        problems.append("judge.yml: the judge job's group must be per pull request, not per commit")
    if cancel is not True:
        problems.append("judge.yml: the judge job must cancel in progress")

    s_group, s_cancel = group_of(supersede)
    if s_group != group or s_cancel is not True:
        problems.append("judge.yml: supersede must use the judge job's group, with cancel-in-progress")
    if "github.event.workflow_run.conclusion != 'success'" not in text(supersede.get("if")):
        problems.append("judge.yml: supersede must run only when CI did not succeed")
    if is_macos(supersede):
        problems.append("judge.yml: supersede must not use a macOS runner")

    if "always()" not in text(report.get("if")) or "judge" not in needs(report):
        problems.append("judge.yml: the report job must run always() after the judge job")

    # A report can wait out a rate limit, so reports for one commit must be
    # ordered: the newest cancels an older one still waiting.
    r_group, r_cancel = group_of(report)
    if (
        "github.event.workflow_run.head_sha" not in r_group
        or r_group == group
        or r_cancel is not True
    ):
        problems.append(
            "judge.yml: the report job needs its own concurrency group keyed on "
            "workflow_run.head_sha, with cancel-in-progress"
        )

    macos = sorted(job_id for job_id, job in jobs.items() if is_macos(job or {}))
    if macos:
        problems.append(f"judge.yml: no Judge job may run on macOS; macOS jobs: {macos}")
    return problems


def check_required_names(root: Path) -> list[str]:
    names = set()
    for path in sorted((root / ".github/workflows").glob("*.y*ml")):
        for job in (load(path).get("jobs") or {}).values():
            if isinstance(job, dict) and job.get("name"):
                names.add(str(job["name"]))
    ruleset = json.loads((root / ".github/rulesets/main.json").read_text(encoding="utf-8"))
    problems = []
    for rule in ruleset.get("rules", []):
        if rule.get("type") != "required_status_checks":
            continue
        for item in rule.get("parameters", {}).get("required_status_checks", []):
            if item.get("integration_id") == GITHUB_ACTIONS_APP and item.get("context") not in names:
                problems.append(
                    f"rulesets/main.json: required check {item.get('context')!r} is not the name of any workflow job"
                )
    return problems


def check_filtered(name: str, doc: dict) -> list[str]:
    problems: list[str] = []
    on = triggers(doc) or {}
    pr, push = on.get("pull_request") or {}, on.get("push") or {}
    pr_paths, push_paths = pr.get("paths"), push.get("paths")
    if not pr_paths:
        problems.append(f"{name}: pull_request must have a paths filter")
    if "push" in on and push_paths != pr_paths:
        problems.append(f"{name}: push must use the same paths filter as pull_request")
    if set(pr.get("types") or []) != PR_TYPES:
        problems.append(f"{name}: pull_request types must be {sorted(PR_TYPES)}")
    for job_id, job in (doc.get("jobs") or {}).items():
        if is_macos(job or {}) and "github.event.pull_request.draft == false" not in text(
            (job or {}).get("if")
        ):
            problems.append(f"{name}: macOS job {job_id!r} must not run on drafts")
    return problems


def manifest_of(directory: Path) -> dict:
    return tomllib.loads((directory / "Cargo.toml").read_text(encoding="utf-8"))


def built_from(root: Path, crate: str) -> set[str]:
    """`crate` and the workspace's crates it is built from, as directories."""
    shared = manifest_of(root).get("workspace", {}).get("dependencies", {})
    found: set[str] = set()
    left = [crate]
    while left:
        at = left.pop()
        if at in found:
            continue
        found.add(at)
        manifest = manifest_of(root / at)
        for part in [manifest, *manifest.get("target", {}).values()]:
            for kind in ("dependencies", "build-dependencies"):
                for name, dependency in part.get(kind, {}).items():
                    base = at
                    if isinstance(dependency, dict) and dependency.get("workspace"):
                        # Its path is in the root manifest, and relative to that.
                        base, dependency = ".", shared[name]
                    if isinstance(dependency, dict) and "path" in dependency:
                        left.append(os.path.normpath(f"{base}/{dependency['path']}"))
    return found


def check_services_paths(root: Path, doc: dict) -> list[str]:
    paths = ((triggers(doc) or {}).get("pull_request") or {}).get("paths") or []
    missing = sorted(c for c in built_from(root, "apps/services") if f"{c}/**" not in paths)
    return [f"{SERVICES}: the paths filter must name {crate}/**" for crate in missing]


def check(root: Path) -> list[str]:
    workflows = root / ".github/workflows"
    services = workflows / SERVICES
    return (
        check_ci(load(workflows / "ci.yml"))
        + check_judge(load(workflows / "judge.yml"))
        + [
            problem
            for name in ("admission.yml", SERVICES)
            if (workflows / name).exists()
            for problem in check_filtered(name, load(workflows / name))
        ]
        + (check_services_paths(root, load(services)) if services.exists() else [])
        + check_required_names(root)
    )


def main() -> int:
    problems = check(Path(sys.argv[1] if len(sys.argv) > 1 else "."))
    for problem in problems:
        print(problem)
    if problems:
        print(f"\nrunner economy: {len(problems)} problem(s)")
        return 1
    print("runner economy: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
