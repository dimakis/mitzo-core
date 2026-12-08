#!/usr/bin/env python3
"""Check that only trusted default-branch jobs can write the gate statuses.

Usage: check-status-writers.py [ROOT]   (needs PyYAML)

The required statuses `Judge (default branch)` and `Centaur final LGTM` are
written by a dedicated status App whose key lives in the `centaur-status-writer`
environment, which only the default branch may use. The branch ruleset binds
both statuses to that App. This check keeps the workflow side of that design
intact:

1. No workflow gives GITHUB_TOKEN `statuses: write` (or write-all). A status
   posted with an Actions token never satisfies an App-bound requirement, and a
   workflow that tries is a spoofing attempt.
2. Every job that uses the status App key, or the status-writer environment:
   - uses exactly that environment,
   - checks out nothing, so it runs no pull-request code,
   - belongs to a workflow that pull-request events cannot start with
     pull-request code (no pull_request, pull_request_review or
     pull_request_review_comment triggers).
3. Each gate status name appears only in the workflow that owns it.
4. The `main` ruleset requires both statuses, bound to an App ID rather than to
   GitHub Actions (integration 15368). The file keeps 0 as the placeholder that
   is replaced with the App ID when the ruleset is applied.

The Judge runs this from the default branch against every candidate, so a pull
request cannot edit or skip it. CI runs it too, with fixture tests.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import yaml

ENVIRONMENT = "centaur-status-writer"
APP_KEY_SECRET = "CENTAUR_STATUS_APP_PRIVATE_KEY"
GITHUB_ACTIONS_APP = 15368
OWNERS = {
    "Judge (default branch)": "judge.yml",
    "Centaur final LGTM": "centaur-gate.yml",
}
PR_CODE_TRIGGERS = {"pull_request", "pull_request_review", "pull_request_review_comment"}


def triggers(doc: dict) -> set[str]:
    # YAML 1.1 reads a bare `on` key as the boolean True.
    on = doc.get("on", doc.get(True))
    if isinstance(on, str):
        return {on}
    if isinstance(on, list):
        return set(on)
    if isinstance(on, dict):
        return set(on)
    return set()


def grants_status_write(permissions: object) -> bool:
    if permissions == "write-all":
        return True
    return isinstance(permissions, dict) and permissions.get("statuses") == "write"


def environment_name(job: dict) -> str | None:
    env = job.get("environment")
    if isinstance(env, dict):
        return env.get("name")
    return env


def check(root: Path) -> list[str]:
    problems: list[str] = []
    workflows = sorted((root / ".github/workflows").glob("*.y*ml"))
    for path in workflows:
        name = path.name
        text = path.read_text(encoding="utf-8")
        try:
            doc = yaml.safe_load(text) or {}
        except yaml.YAMLError as error:
            problems.append(f"{name}: not valid YAML: {error}")
            continue
        events = triggers(doc)

        if grants_status_write(doc.get("permissions")):
            problems.append(f"{name}: workflow permissions give GITHUB_TOKEN statuses: write")

        for job_id, job in (doc.get("jobs") or {}).items():
            where = f"{name}: job {job_id}"
            if grants_status_write(job.get("permissions")):
                problems.append(f"{where}: gives GITHUB_TOKEN statuses: write")
            uses_key = APP_KEY_SECRET in json.dumps(job)
            environment = environment_name(job)
            if not (uses_key or environment == ENVIRONMENT):
                continue
            if environment != ENVIRONMENT:
                problems.append(f"{where}: uses the status App key outside the {ENVIRONMENT} environment")
            for step in job.get("steps") or []:
                if str(step.get("uses", "")).startswith("actions/checkout"):
                    problems.append(f"{where}: status-writer job must not check out code")
            if events & PR_CODE_TRIGGERS:
                problems.append(
                    f"{where}: status-writer job in a workflow started by "
                    f"{sorted(events & PR_CODE_TRIGGERS)}"
                )

        # Comments may explain the gate; only YAML content can post a status.
        content = "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#"))
        for context, owner in OWNERS.items():
            if context in content and name != owner:
                problems.append(f"{name}: names the gate status {context!r}, which only {owner} may write")

    ruleset = root / ".github/rulesets/main.json"
    if not ruleset.is_file():
        problems.append(".github/rulesets/main.json: missing")
    else:
        checks = {}
        for rule in json.loads(ruleset.read_text(encoding="utf-8")).get("rules", []):
            if rule.get("type") == "required_status_checks":
                for item in rule.get("parameters", {}).get("required_status_checks", []):
                    checks[item.get("context")] = item.get("integration_id")
        for context in OWNERS:
            if context not in checks:
                problems.append(f"rulesets/main.json: {context!r} is not a required check")
            elif checks[context] == GITHUB_ACTIONS_APP:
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
