#!/usr/bin/env python3
"""Lint the workflows against the gate-status design.

Usage: check-status-writers.py [ROOT]   (needs PyYAML)

The boundary. The required statuses `Judge (default branch)` and
`Centaur final LGTM` are written by a dedicated status App whose key lives in
the `centaur-status-writer` environment, which only the default branch may use,
and the branch ruleset binds both statuses to that App. Those two settings are
what stop a pull request from satisfying the gate; this script cannot.

This script is defence in depth. It keeps the workflows in the shape the design
assumes, using an explicit allowlist rather than looking for known spoof
strings:

1. Every workflow declares top-level `permissions`, and nothing grants
   `statuses: write` or `write-all` to GITHUB_TOKEN.
2. Reusable workflows (job-level `uses`) are refused: they could receive
   `secrets: inherit` or an environment out of sight of this lint.
3. Nothing outside a workflow's jobs (a workflow-level `env`, `defaults`,
   `run-name` or `concurrency`) refers to secrets, since every job would
   inherit it. GITHUB_TOKEN is the only exception.
   Only the allowlisted status-writer jobs (STATUS_WRITERS) may
   - refer to `secrets` in any form (named, indexed, `toJSON(secrets)`),
   - set an `environment`,
   - call the commit-status API (`/statuses/`, `createCommitStatus`).
   Other jobs may use only `secrets.GITHUB_TOKEN`.
4. A status-writer job uses exactly the literal `centaur-status-writer`
   environment, uses only allowlisted actions, runs no git or clone command,
   and belongs to a workflow that no pull-request event starts: neither one
   that runs pull-request code nor `pull_request_target`, which GitHub's
   default policy blocks in public repositories. Pull-request events reach
   the writers only through the credential-free review-event signal
   (`workflow_run`).
5. Each gate status name appears (outside comments) only in its owning
   workflow, and the `main` ruleset requires both statuses, every entry
   bound to an integer App ID: not missing, not null, not GitHub Actions
   (15368). The file keeps 0 as the placeholder that
   is replaced with the App ID when the ruleset is applied.

The Judge runs this from the default branch against every candidate, and CI
runs it with fixture tests (test-check-status-writers.sh).
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

import yaml

ENVIRONMENT = "centaur-status-writer"
GITHUB_ACTIONS_APP = 15368
# (workflow file, job id) pairs allowed to hold the status App key.
STATUS_WRITERS = {("centaur-gate.yml", "centaur"), ("judge.yml", "report")}
STATUS_WRITER_ACTIONS = ("actions/create-github-app-token@", "actions/github-script@")
OWNERS = {
    "Judge (default branch)": "judge.yml",
    "Centaur final LGTM": "centaur-gate.yml",
}
# Events a status-writer workflow may not listen to. The first three run
# pull-request code; pull_request_target is blocked by default in public
# repositories, and a run a pull request starts must never hold the writer's
# environment.
PR_TRIGGERS = {"pull_request", "pull_request_review", "pull_request_review_comment", "pull_request_target"}

SECRETS_REF = re.compile(r"\bsecrets\b")
GITHUB_TOKEN_ONLY = re.compile(r"\bsecrets\.GITHUB_TOKEN\b")
STATUS_API = re.compile(r"/statuses\b|createCommitStatus|\bstatuses\s*:", re.IGNORECASE)
GIT_FETCH = re.compile(r"\bgit\b|\bclone\b|\bcheckout\b", re.IGNORECASE)


def triggers(doc: dict) -> set[str]:
    # YAML 1.1 reads a bare `on` key as the boolean True.
    on = doc.get("on", doc.get(True))
    if isinstance(on, str):
        return {on}
    if isinstance(on, (list, dict)):
        return set(on)
    return set()


def grants_status_write(permissions: object) -> bool:
    if permissions == "write-all":
        return True
    return isinstance(permissions, dict) and permissions.get("statuses") == "write"


def without_comments(text: str) -> str:
    return "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#"))


def check_job(name: str, job_id: str, job: dict, events: set[str]) -> list[str]:
    where = f"{name}: job {job_id}"
    problems: list[str] = []
    body = json.dumps(job)
    writer = (name, job_id) in STATUS_WRITERS

    if "uses" in job:
        problems.append(f"{where}: reusable workflows are not allowed")
    if grants_status_write(job.get("permissions")):
        problems.append(f"{where}: gives GITHUB_TOKEN statuses: write")

    secrets_refs = len(SECRETS_REF.findall(body)) - len(GITHUB_TOKEN_ONLY.findall(body))
    if not writer:
        if secrets_refs > 0:
            problems.append(f"{where}: refers to secrets other than GITHUB_TOKEN; only status-writer jobs may")
        if "environment" in job:
            problems.append(f"{where}: sets an environment; only status-writer jobs may")
        if STATUS_API.search(body.replace('"statuses": "read"', "")):
            problems.append(f"{where}: uses the commit-status API; only status-writer jobs may")
        return problems

    if job.get("environment") != ENVIRONMENT:
        problems.append(f"{where}: status-writer job must use exactly the {ENVIRONMENT} environment")
    for step in job.get("steps") or []:
        uses = step.get("uses")
        if uses is not None and not str(uses).startswith(STATUS_WRITER_ACTIONS):
            problems.append(f"{where}: status-writer job uses a non-allowlisted action {uses!r}")
        if "run" in step and GIT_FETCH.search(str(step["run"])):
            problems.append(f"{where}: status-writer job must not fetch or check out code")
    if events & PR_TRIGGERS:
        problems.append(
            f"{where}: status-writer job in a workflow started by {sorted(events & PR_TRIGGERS)}"
        )
    return problems


def check(root: Path) -> list[str]:
    problems: list[str] = []
    seen_writers: set[tuple[str, str]] = set()
    for path in sorted((root / ".github/workflows").glob("*.y*ml")):
        name = path.name
        text = path.read_text(encoding="utf-8")
        try:
            doc = yaml.safe_load(text) or {}
        except yaml.YAMLError as error:
            problems.append(f"{name}: not valid YAML: {error}")
            continue
        events = triggers(doc)

        # Workflow-level keys (env, defaults, run-name, concurrency) reach every
        # job, so a secret there would bypass the per-job allowlist.
        outside_jobs = json.dumps({str(k): v for k, v in doc.items() if k != "jobs"})
        if len(SECRETS_REF.findall(outside_jobs)) > len(GITHUB_TOKEN_ONLY.findall(outside_jobs)):
            problems.append(f"{name}: refers to secrets outside its jobs (for example a workflow-level env); every job would receive them")

        if "permissions" not in doc:
            problems.append(f"{name}: must declare top-level permissions (the repository default applies otherwise)")
        elif grants_status_write(doc["permissions"]):
            problems.append(f"{name}: workflow permissions give GITHUB_TOKEN statuses: write")

        for job_id, job in (doc.get("jobs") or {}).items():
            if (name, job_id) in STATUS_WRITERS:
                seen_writers.add((name, job_id))
            problems.extend(check_job(name, job_id, job or {}, events))

        content = without_comments(text)
        for context, owner in OWNERS.items():
            if context in content and name != owner:
                problems.append(f"{name}: names the gate status {context!r}, which only {owner} may write")

    for missing in sorted(STATUS_WRITERS - seen_writers):
        problems.append(f"{missing[0]}: expected status-writer job {missing[1]!r} is missing")

    ruleset = root / ".github/rulesets/main.json"
    if not ruleset.is_file():
        problems.append(".github/rulesets/main.json: missing")
    else:
        checks: dict[str, list[object]] = {}
        for rule in json.loads(ruleset.read_text(encoding="utf-8")).get("rules", []):
            if rule.get("type") == "required_status_checks":
                for item in rule.get("parameters", {}).get("required_status_checks", []):
                    checks.setdefault(item.get("context"), []).append(item.get("integration_id"))
        for context in OWNERS:
            if context not in checks:
                problems.append(f"rulesets/main.json: {context!r} is not a required check")
                continue
            # Every entry for the status must be bound: a missing or null
            # integration_id lets any source satisfy it, so only an integer
            # that is not GitHub Actions passes. 0 is the documented
            # placeholder for the status App's ID.
            for app in checks[context]:
                if isinstance(app, bool) or not isinstance(app, int) or app < 0:
                    problems.append(
                        f"rulesets/main.json: {context!r} has integration_id {app!r}; it must be the status App's ID "
                        "(0 as the placeholder in this file)"
                    )
                elif app == GITHUB_ACTIONS_APP:
                    problems.append(
                        f"rulesets/main.json: {context!r} is bound to GitHub Actions; it must be bound to the status App"
                    )
    return problems


def main() -> int:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else ".")
    problems = check(root)
    for p in problems:
        print(p)
    if problems:
        print(f"\nstatus writers: {len(problems)} problem(s)")
        return 1
    print("status writers: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
