#!/usr/bin/env python3
"""Print a compact trace of captured scenarios: what the host wrote and what
Claude Code answered, one line for each message.

    python3 crates/claude-protocol/scripts/trace-fixture.py DIR [DIR...]

Each DIR holds stdin.jsonl, stdout.jsonl and scenario.json, as the capture
writes them. Identifiers are shown as the capture's placeholders, message
text is cut short, and nothing but the fixture's own content is printed.
"""
import json
import os
import sys


def short(v):
    v = str(v)
    return v if len(v) <= 14 else v[:6] + ".." + v[-6:]


def host_line(m):
    t = m.get("type")
    if t == "user":
        return "user {} {!r}".format(short(m.get("uuid")), str(m["message"]["content"])[:50])
    if t == "control_request":
        return "control_request {} {}".format(m.get("request_id"), m["request"].get("subtype"))
    return str(t)


def claude_line(m):
    t = m.get("type")
    if t == "command_lifecycle":
        return "command_lifecycle {} {}".format(short(m.get("command_uuid")), m.get("state"))
    if t == "system":
        return "system {}".format(m.get("subtype"))
    if t == "user":
        c = m["message"]["content"]
        kind = "text" if isinstance(c, str) else ",".join(b.get("type", "?") for b in c)
        return "user {} {}{}".format(short(m.get("uuid")), kind, " replay" if m.get("isReplay") else "")
    if t == "assistant":
        blocks = [b.get("type", "?") for b in m["message"]["content"]]
        return "assistant {} for {}".format(",".join(blocks), short(m.get("user_message_uuid")))
    if t == "result":
        return "RESULT {} is_error={} num_turns={} terminal={} for {} queued_turn_count={}".format(
            m.get("subtype"),
            m.get("is_error"),
            m.get("num_turns"),
            m.get("terminal_reason"),
            short(m.get("user_message_uuid")),
            m.get("queued_turn_count"),
        )
    if t == "control_response":
        r = m["response"]
        body = r.get("response")
        queued = body.get("still_queued") if isinstance(body, dict) else None
        extra = "" if queued is None else " still_queued={}".format([short(q) for q in queued])
        return "control_response {} {}{}".format(r.get("request_id"), r.get("subtype"), extra)
    return str(t)


def trace(d):
    print("=== " + os.path.basename(d.rstrip("/")))
    print("--- the host wrote")
    with open(os.path.join(d, "stdin.jsonl")) as f:
        for line in f:
            print("  " + host_line(json.loads(line)))
    print("--- Claude Code wrote")
    with open(os.path.join(d, "stdout.jsonl")) as f:
        for line in f:
            print("  " + claude_line(json.loads(line)))
    with open(os.path.join(d, "scenario.json")) as f:
        meta = json.load(f)
    print("--- exit code {}".format(meta.get("exit_code")))
    for i, r in enumerate(meta.get("model_requests") or []):
        if r.get("main_loop"):
            last = r["messages"][-3:]
            print("  model request {}: ... {}".format(i, [(m["role"], m["content"]) for m in last]))


for directory in sys.argv[1:]:
    trace(directory)
