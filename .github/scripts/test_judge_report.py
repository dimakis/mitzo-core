"""Run the Judge's report step, as written in judge.yml, against a fake `gh`.

The step makes one status write and no reads. These tests pin what it posts,
and that a rate-limited write is waited out and retried while any other
failure fails at once. Run with: pytest .github/scripts/test_judge_report.py
"""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

import pytest
import yaml

WORKFLOW = Path(__file__).resolve().parents[2] / ".github/workflows/judge.yml"
SHA = "a" * 40
NOW = 1_800_000_000


def step_script() -> str:
    doc = yaml.safe_load(WORKFLOW.read_text())
    (step,) = [s for s in doc["jobs"]["report"]["steps"] if str(s.get("name", "")).startswith("Post")]
    return step["run"]


def http(code: int, reason: str, headers: dict[str, str], body: dict) -> str:
    lines = [f"HTTP/2.0 {code} {reason}", *(f"{k}: {v}" for k, v in headers.items()), "", json.dumps(body)]
    return "\r\n".join(lines)


OK = (0, http(201, "Created", {"Content-Type": "application/json"}, {"state": "success"}))
REFUSED = (1, "gh: API rate limit exceeded for installation ID 1. (HTTP 403)")


def limited(headers: dict[str, str], code: int = 403) -> tuple[int, str]:
    body = {"message": "API rate limit exceeded for installation ID 1."}
    return 1, http(code, "Forbidden", headers, body) + "\n" + REFUSED[1]


def run(responses: list[tuple[int, str]], result: str = "success", tmp: Path | None = None):
    assert tmp is not None
    (tmp / "responses.json").write_text(json.dumps(responses))
    gh = tmp / "gh"
    gh.write_text(
        "#!/usr/bin/env python3\n"
        "import json, sys, pathlib\n"
        f"d = pathlib.Path({str(tmp)!r})\n"
        "calls = json.loads((d / 'calls.json').read_text()) if (d / 'calls.json').exists() else []\n"
        "calls.append(sys.argv[1:])\n"
        "(d / 'calls.json').write_text(json.dumps(calls))\n"
        "responses = json.loads((d / 'responses.json').read_text())\n"
        "code, text = responses[min(len(calls), len(responses)) - 1]\n"
        "print(text)\n"
        "sys.exit(code)\n"
    )
    sleep = tmp / "sleep"
    sleep.write_text(f"#!/usr/bin/env bash\necho \"$1\" >> {tmp}/sleeps\n")
    date = tmp / "date"
    date.write_text(f"#!/usr/bin/env bash\necho {NOW}\n")
    for tool in (gh, sleep, date):
        tool.chmod(0o755)
    env = {
        "PATH": f"{tmp}:{os.environ['PATH']}",
        "REPO": "owner/repo",
        "SHA": SHA,
        "RESULT": result,
        "RUN_URL": "https://example.com/run",
        "GH_TOKEN": "not-a-token",
    }
    # The shell GitHub Actions uses for `run` steps.
    done = subprocess.run(
        ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", step_script()],
        env=env,
        capture_output=True,
        text=True,
    )
    calls = json.loads((tmp / "calls.json").read_text()) if (tmp / "calls.json").exists() else []
    sleeps = [int(s) for s in (tmp / "sleeps").read_text().split()] if (tmp / "sleeps").exists() else []
    return done, calls, sleeps


def fields(call: list[str]) -> dict[str, str]:
    out = {}
    for i, arg in enumerate(call):
        if arg == "-f":
            key, _, value = call[i + 1].partition("=")
            out[key] = value
    return out


def test_posts_one_status_and_reads_nothing(tmp_path):
    done, calls, sleeps = run([OK], tmp=tmp_path)
    assert done.returncode == 0, done.stderr
    assert len(calls) == 1 and sleeps == []
    assert calls[0][:4] == ["api", "--include", "--method", "POST"]
    assert calls[0][4] == f"repos/owner/repo/statuses/{SHA}"
    assert fields(calls[0]) == {
        "state": "success",
        "context": "Judge (default branch)",
        "description": "The pinned judge accepted this commit",
        "target_url": "https://example.com/run",
    }


@pytest.mark.parametrize(("result", "state"), [("failure", "failure"), ("skipped", "failure")])
def test_anything_but_success_posts_failure(tmp_path, result, state):
    done, calls, _ = run([OK], result=result, tmp=tmp_path)
    assert done.returncode == 0, done.stderr
    assert fields(calls[0])["state"] == state


def test_rate_limit_waits_for_retry_after_then_posts(tmp_path):
    done, calls, sleeps = run([limited({"Retry-After": "60"}), OK], tmp=tmp_path)
    assert done.returncode == 0, done.stderr
    assert len(calls) == 2 and sleeps == [60]
    assert calls[0] == calls[1]


def test_rate_limit_waits_until_the_reset_time(tmp_path):
    headers = {"X-Ratelimit-Remaining": "0", "X-Ratelimit-Reset": str(NOW + 120)}
    done, _, sleeps = run([limited(headers), OK], tmp=tmp_path)
    assert done.returncode == 0, done.stderr
    assert sleeps == [125]


def test_secondary_rate_limit_without_headers_backs_off_exponentially(tmp_path):
    secondary = (1, http(429, "Too Many Requests", {}, {"message": "You have exceeded a secondary rate limit."}))
    done, calls, sleeps = run([secondary, secondary, OK], tmp=tmp_path)
    assert done.returncode == 0, done.stderr
    assert len(calls) == 3 and sleeps == [30, 60]


def test_each_wait_is_capped_at_fifteen_minutes(tmp_path):
    done, _, sleeps = run([limited({"Retry-After": "5000"}), OK], tmp=tmp_path)
    assert done.returncode == 0, done.stderr
    assert sleeps == [900]


def test_gives_up_visibly_after_fifty_minutes_of_waiting(tmp_path):
    done, calls, sleeps = run([limited({"Retry-After": "900"})], tmp=tmp_path)
    assert done.returncode == 1
    assert sleeps == [900, 900, 900] and len(calls) == 4
    assert "Still rate limited" in done.stdout


@pytest.mark.parametrize(
    "failure",
    [
        (1, http(403, "Forbidden", {}, {"message": "Resource not accessible by integration"})),
        (1, http(422, "Unprocessable Entity", {}, {"message": "Validation failed"})),
        (1, "gh: could not connect"),
    ],
)
def test_any_other_failure_fails_at_once(tmp_path, failure):
    done, calls, sleeps = run([failure, OK], tmp=tmp_path)
    assert done.returncode == 1
    assert len(calls) == 1 and sleeps == []
    assert "not because of a rate limit" in done.stdout
