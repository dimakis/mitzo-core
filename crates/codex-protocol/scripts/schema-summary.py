#!/usr/bin/env python3
"""Summarise the app-server JSON Schema of the pinned Codex CLI.

    python3 -I schema-summary.py SCHEMA_DIR DEFAULT_SCHEMA_DIR > schema-summary.json

SCHEMA_DIR is the output of `codex app-server generate-json-schema
--experimental --out SCHEMA_DIR`; DEFAULT_SCHEMA_DIR the same without
--experimental. scripts/capture-fixtures.sh runs both and this script.

The summary is committed with the fixtures, because the whole schema is
several megabytes. It holds:

- every method name, by direction and kind, with its params type: the
  closed name list the codec treats as known (anything else is a protocol
  violation), and which client requests only the experimental schema has;
- for each type the codec types strictly (TYPED below): its required and
  optional members, and for a tagged union the same per variant. The tests
  check the codec against these.
"""

import json
import os
import sys

# Types the codec decodes strictly. Changing the codec's typed set means
# changing this list and regenerating the summary.
TYPED = [
    # Client requests the adapter sends, and their responses.
    "InitializeParams", "InitializeResponse", "ClientInfo",
    "ThreadStartParams", "ThreadStartResponse",
    "ThreadResumeParams", "ThreadResumeResponse",
    "TurnStartParams", "TurnStartResponse",
    "TurnSteerParams", "TurnSteerResponse",
    "TurnInterruptParams", "TurnInterruptResponse",
    "GetAccountParams", "GetAccountResponse", "Account",
    # Server requests and the answers to them.
    "CommandExecutionRequestApprovalParams", "CommandExecutionRequestApprovalResponse",
    "FileChangeRequestApprovalParams", "FileChangeRequestApprovalResponse",
    "ToolRequestUserInputParams", "ToolRequestUserInputResponse",
    "McpServerElicitationRequestParams", "McpServerElicitationRequestResponse",
    "PermissionsRequestApprovalParams", "PermissionsRequestApprovalResponse",
    "DynamicToolCallParams", "DynamicToolCallResponse",
    "ChatgptAuthTokensRefreshParams", "ChatgptAuthTokensRefreshResponse",
    "AttestationGenerateParams", "AttestationGenerateResponse",
    "ApplyPatchApprovalParams", "ApplyPatchApprovalResponse",
    "ExecCommandApprovalParams", "ExecCommandApprovalResponse",
    # Notifications the adapter acts on.
    "ThreadStartedNotification", "ThreadStatusChangedNotification", "ThreadClosedNotification",
    "TurnStartedNotification", "TurnCompletedNotification",
    "ItemStartedNotification", "ItemCompletedNotification",
    "ServerRequestResolvedNotification", "ErrorNotification",
    "HookStartedNotification", "HookCompletedNotification",
    # Types inside them.
    "Thread", "ThreadStatus", "Turn", "TurnError", "ThreadItem", "UserInput",
    "HookRunSummary", "JSONRPCErrorError",
]

KINDS = {
    "client_requests": "ClientRequest.json",
    "client_notifications": "ClientNotification.json",
    "server_requests": "ServerRequest.json",
    "server_notifications": "ServerNotification.json",
}


def load(path):
    with open(path) as f:
        return json.load(f)


def methods(schema_dir, file):
    out = {}
    for alt in load(os.path.join(schema_dir, file))["oneOf"]:
        props = alt["properties"]
        m = props["method"]
        name = (m.get("enum") or [m.get("const")])[0]
        params = props.get("params")
        if params is None:
            ty = None
        elif "$ref" in params:
            ty = params["$ref"].split("/")[-1]
        else:
            ty = "inline"
        out[name] = ty
    return dict(sorted(out.items()))


def all_definitions(schema_dir):
    """Every definition in the bundle, v1 and v2 flattened by name."""
    bundle = load(os.path.join(schema_dir, "codex_app_server_protocol.schemas.json"))
    defs = {}

    def walk(d):
        for k, v in d.items():
            if k == "v2" and isinstance(v, dict) and "type" not in v and "$ref" not in v:
                walk(v)
            elif isinstance(v, dict):
                defs.setdefault(k, v)

    walk(bundle.get("definitions", {}))
    # The per-message files (server request params and responses) carry
    # their own top-level schema.
    for f in os.listdir(schema_dir):
        if f.endswith(".json") and not f.startswith("codex_app_server_protocol"):
            name = f[: -len(".json")]
            d = load(os.path.join(schema_dir, f))
            defs.setdefault(name, d)
            for k, v in d.get("definitions", {}).items():
                defs.setdefault(k, v)
    for sub in ("v1", "v2"):
        p = os.path.join(schema_dir, sub)
        if os.path.isdir(p):
            for f in os.listdir(p):
                if f.endswith(".json"):
                    defs.setdefault(f[: -len(".json")], load(os.path.join(p, f)))
    return defs


def members(d):
    req = sorted(d.get("required", []))
    opt = sorted(k for k in d.get("properties", {}) if k not in req)
    return {"required": req, "optional": opt}


def summarise(d):
    alts = d.get("oneOf") or d.get("anyOf")
    if alts and all("properties" in a for a in alts):
        tag = None
        for cand in ("type", "method"):
            if all(cand in a.get("properties", {}) for a in alts):
                tag = cand
                break
        if tag:
            variants = {}
            for a in alts:
                t = a["properties"][tag]
                name = (t.get("enum") or [t.get("const")])[0]
                m = members(a)
                m["required"] = [r for r in m["required"] if r != tag]
                m["optional"] = [o for o in m["optional"] if o != tag]
                variants[name] = m
            return {"union": tag, "variants": dict(sorted(variants.items()))}
    if "properties" in d or d.get("type") == "object":
        return members(d)
    if "enum" in d:
        return {"enum": d["enum"]}
    if alts:
        return {"alternatives": [summarise(a) for a in alts]}
    return {"other": d.get("type")}


def main():
    exp_dir, default_dir = sys.argv[1], sys.argv[2]
    out = {"generated_with": "codex app-server generate-json-schema --experimental"}
    for kind, file in KINDS.items():
        out[kind] = methods(exp_dir, file)
    default_client = methods(default_dir, KINDS["client_requests"])
    out["experimental_client_requests"] = sorted(set(out["client_requests"]) - set(default_client))
    for kind in ("server_requests", "server_notifications", "client_notifications"):
        if set(methods(default_dir, KINDS[kind])) != set(out[kind]):
            sys.exit(f"{kind}: the experimental and default schemas differ; record which")
    defs = all_definitions(exp_dir)
    missing = [t for t in TYPED if t not in defs]
    if missing:
        sys.exit(f"not in the schema: {missing}")
    out["typed"] = {t: summarise(defs[t]) for t in TYPED}
    json.dump(out, sys.stdout, indent=1, sort_keys=False)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
