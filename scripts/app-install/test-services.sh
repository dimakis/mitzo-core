#!/usr/bin/env bash
# Tests for app-install.sh's `services`: adding the services process to an
# installation that runs without it and to a new one, each group of tools on
# its own, and taking it back. What is stubbed is in testing.sh.
#
#   test-services.sh EMPTY_WORK_DIR
#
# This script deletes nothing outside that directory.
. "$(dirname "${BASH_SOURCE[0]}")/testing.sh"

h="$(installed_home)"
for step in kerneld tls gateway; do expect_ok "an installation: $step" run "$h" "$step"; done
kj="$h/.mitzo-app/kerneld/kerneld.json"
gj="$h/.mitzo-app/gateway/gateway.json"
agents="$h/Library/LaunchAgents"
: >"$h/calls"
mkdir -p "$h/.mitzo-app/postgres/data" && echo 17 >"$h/.mitzo-app/postgres/data/PG_VERSION"
expect_ok "an installation: plists" run "$h" plists
# The copy that docs/install.md has the owner make before an update.
cp -Rp "$h/.mitzo-app" "$h/.mitzo-app.before"

h3="$(installed_home)"
expect_refused "services needs the kernel first" "the kernel is not configured" run "$h3" services
for case in "--knowledge here --tree t|absolute path" "--knowledge /x|needs --tree" "--tree t|goes with --knowledge" \
  "--work-items https://x --work-items-credential /x|http://" "--work-items http://127.0.0.1:1/w|needs --work-items-credential" \
  "--work-items-credential /x|goes with --work-items" "--off --no-web|goes with no other" "--everything|unknown argument"; do
  # shellcheck disable=SC2086
  expect_refused "services refuses ${case%|*}" "${case#*|}" run "$h" services ${case%|*}
done

# $h is an installation from before the services process: three agents, and no
# directory for the chats' texts in the kernel's or the gateway's configuration.
r="$h/.mitzo-app"
# edit FILE CODE: runs CODE on the configuration in FILE, as `d`.
edit() {
  python3 - "$@" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    d = json.load(f)
exec(sys.argv[2])
with open(sys.argv[1], "w") as f:
    json.dump(d, f)
PY
}
edit "$kj" 'del d["launcher"]["harness"]["instructions_dir"]'
edit "$gj" 'del d["instructions_dir"]'
cp "$kj" "$WORK/kj-before"
cp "$gj" "$WORK/gj-before"
sums() { (cd "$r" && find . -type f ! -name setup.log ! -name '*.candidate' -exec cksum {} + | sort -k3); }
tools() { json_field "$kj" '" ".join(t["name"] for t in d["launcher"]["harness"].get("mitzo_tools", []))'; }
providers() { json_field "$kj" '" ".join(d.get("providers", []))'; }
sj="$r/services/services.json"
library="$h/library"

before="$(sums)"
mv "$r/bin/mitzo-services" "$WORK/mitzo-services"
printf '#!/bin/sh\necho "the environment holds a variable that is not allowed" >&2\nexit 1\n' >"$r/bin/mitzo-services"
chmod +x "$r/bin/mitzo-services"
expect_refused "services refuses a program that does not start on this Mac" "It says: the environment holds" run "$h" services
mv "$WORK/mitzo-services" "$r/bin/mitzo-services"
[ "$(sums)" = "$before" ] && [ ! -e "$r/services" ] && pass "and has written nothing" || fail "after that: $(sums)"
expect_refused "services refuses a publication that is not there" "nothing was changed" \
  run "$h" services --knowledge "$library" --tree texts
[ ! -e "$sj" ] && cmp -s "$kj" "$WORK/kj-before" && cmp -s "$gj" "$WORK/gj-before" &&
  pass "a refused configuration changes no file that an agent reads" || fail "after a refusal: $(sums)"

expect_ok "services adds itself to an installation that runs" run "$h" services
said="$LAST"
if [ "$(tools)" = "handover_read web_read" ] && [ "$(providers)" = "mitzo web" ] &&
  [ "$(json_field "$kj" 'd["launcher"]["harness"]["instructions_dir"]')" = "$r/instructions" ] &&
  [ "$(json_field "$gj" 'd["instructions_dir"]')" = "$r/instructions" ] &&
  [ "$(json_field "$gj" 'd["services"]["socket"] + " " + d["services"]["credential_file"]')" = "$r/services/channel.sock $r/secrets/services-channel" ] &&
  [ "$(json_field "$sj" 'd["gateway"]["socket"] + " " + d["gateway"]["credential_file"]')" = "$r/services/channel.sock $r/secrets/services-channel" ] &&
  [ "$(json_field "$sj" 'd["listen"] + " " + d["database"]')" = "127.0.0.1:8644 host=$r/postgres/run port=5433 dbname=mitzo_app user=mitzo_services" ] &&
  [ "$(json_field "$sj" 'd["provider"]["kernel_socket"]')" = "$r/kerneld/kernel.sock" ] &&
  [ "$(cat "$r/services/web.json")" = '{"pages": "any"}' ]; then
  pass "services.json, and its counterpart in kerneld.json and gateway.json"
else
  fail "services: $(cat "$sj" "$kj" "$gj")"
fi
python3 - "$kj" "$WORK/kj-before" "$gj" "$WORK/gj-before" <<'PY' && pass "the rest of both files is as it was" || fail "the rest of kerneld.json or gateway.json"
import json, sys
kernel, kernel_before, gateway, gateway_before = (json.load(open(p)) for p in sys.argv[1:])
for name in ("mitzo_tools", "instructions_dir"):
    del kernel["launcher"]["harness"][name]
del kernel["providers"], gateway["services"], gateway["instructions_dir"]
assert kernel == kernel_before and gateway == gateway_before
PY
cmp -s "$kj.backup-1" "$WORK/kj-before" && cmp -s "$gj.backup-1" "$WORK/gj-before" &&
  pass "the old files are kept beside them" || fail "the backups"
cp "$kj" "$WORK/kj-first"
private=yes
for f in "$sj" "$kj" "$gj" "$r/services/web.json" "$r"/secrets/*; do [ "$(mode_of "$f")" = 600 ] || private="$f"; done
for f in "$r/services" "$r/secrets" "$r/instructions"; do [ "$(mode_of "$f")" = 700 ] || private="$f"; done
[ "$private" = yes ] && pass "configuration and credentials are the owner's only" || fail "mode of $private"
shown=""
for f in provider-mitzo provider-web service-mitzo services-channel; do
  v="$(cat "$r/secrets/$f")"
  if [ -z "$v" ] || [[ "$said" == *"$v"* ]] || grep -q -- "$v" "$sj" "$kj" "$gj" "$h/calls"; then shown="$f"; fi
done
[ -z "$shown" ] && pass "no credential is printed, or in a configuration" || fail "$shown is missing or was shown"
[ "$(json_field "$sj" 'd["provider"]["inbox"]')" = "{'credential_file': '$r/secrets/service-mitzo'}" ] &&
  [[ "$said" == *"added: the session inbox: provider.inbox in services.json, with the credential in $r/secrets/service-mitzo"* ]] &&
  pass "the session inbox has its entry, and it says what it added" || fail "the inbox: $said $(cat "$sj")"
[[ "$said" == *"left out: knowledge"* && "$said" == *"left out: work items"* && "$said" != *"left out: web"* ]] &&
  pass "it says what is left out" || fail "left out: $said"
[[ "$said" == *"to run it:"* ]] && pass "it prints the steps, and runs none" || fail "steps: $said"

before="$(sums)"
LOADED="services" expect_ok "services run again" run "$h" services
[[ "$LAST" == *"nothing changed"* && "$LAST" != *"to run it:"* && "$(sums)" = "$before" ]] &&
  pass "the second run changes nothing" || fail "second run: $LAST"
[[ "$LAST" == *"inbox's entry in services.json is kept"* && "$LAST" != *"added:"* ]] &&
  pass "and says that the inbox's entry is kept" || fail "second run, the inbox: $LAST"

mkdir -p "$library/current"
expect_ok "knowledge is added on its own" run "$h" services --knowledge "$library" --tree texts
[ "$(tools)" = "handover_read knowledge_read web_read" ] && [ "$(json_field "$sj" 'd["knowledge"]["tree"]')" = texts ] &&
  pass "and its tool with it" || fail "knowledge: $(cat "$sj")"
# A key of the section that this script does not write, as a later build's.
edit "$sj" 'd["knowledge"]["more"] = ["a"]'
echo two >"$h/tool-text"
cp "$sj" "$WORK/sj-before"
expect_ok "a new build's tools are taken up with no argument" run "$h" services
[ "$(json_field "$kj" '{t["description"] for t in d["launcher"]["harness"]["mitzo_tools"]}')" = "{'two'}" ] &&
  cmp -s "$sj" "$WORK/sj-before" && [[ "$LAST" == *"changed: kerneld.json"* ]] &&
  pass "only the tool table changes, and every choice holds" || fail "a new build: $LAST"
expect_ok "the web is left out on its own" run "$h" services --no-web
[ "$(tools)" = "handover_read knowledge_read" ] && [ "$(providers)" = mitzo ] && [[ "$LAST" == *"left out: web pages"* ]] &&
  pass "its tool and its provider are gone" || fail "no web: $LAST"
expect_ok "a group left out stays so" run "$h" services
[ "$(tools)" = "handover_read knowledge_read" ] && pass "with no argument" || fail "stays out: $(tools)"
printf 'stub-work-secret\n' >"$h/work-credential"
chmod 644 "$h/work-credential"
work=(--work-items http://127.0.0.1:3103/work-items --work-items-credential "$h/work-credential")
expect_refused "a credential that others can read is refused" "nothing was changed" run "$h" services "${work[@]}"
chmod 600 "$h/work-credential"
expect_ok "work items are added on their own" run "$h" services "${work[@]}"
[ "$(tools)" = "handover_read knowledge_read work_read" ] && [[ "$LAST" != *"left out: work items"* ]] &&
  pass "and their tool with them" || fail "work items: $LAST"
expect_ok "and left out again, with knowledge" run "$h" services --no-work-items --no-knowledge --web
[ "$(tools)" = "handover_read web_read" ] && pass "and the web is back" || fail "left out again: $(tools)"
[ "$(sort "$h/credential-callers" | tr '\n' ' ')" = "owner owner provider:mitzo provider:web service:mitzo " ] &&
  pass "each credential was made once" || fail "credentials: $(cat "$h/credential-adds")"

all="postgres kerneld gateway services"
expect_ok "plists installs the fourth agent" run "$h" plists
python3 - "$agents/dev.mitzo.app.services.plist" "$r" <<'PY' && pass "it runs mitzo-services, kept up, with nothing secret in it" || fail "the services' agent"
import plistlib, sys
with open(sys.argv[1], "rb") as f:
    p = plistlib.load(f)
root = sys.argv[2]
assert p["ProgramArguments"] == [f"{root}/bin/mitzo-services", "serve", "--config", f"{root}/services/services.json"]
assert p["KeepAlive"] and p["RunAtLoad"] and p["EnvironmentVariables"] == {"LANG": "C", "LC_ALL": "C"}
PY
printf 'app %s mitzo_gateway\n' "$(id -un)" >"$r/postgres/data/pg_ident.conf"
: >"$h/calls"
expect_ok "start loads the services last" run "$h" start
order="$(grep -o 'bootstrap gui/[0-9]* [^ ]*' "$h/calls" | sed 's/.*dev\.mitzo\.app\.//; s/\.plist//' | tr '\n' ' ')"
[ "$order" = "$all " ] && pass "start order: $order" || fail "start order: $order"
grep -q "psql -v ON_ERROR_STOP=1 -q -1 -d mitzo_app -f .*/apps/services/migrations/provision.sql" "$h/calls" &&
  grep -q "pg_reload_conf" "$h/calls" && pass "start gives the services their role and schema" || fail "provision: $(cat "$h/calls")"
: >"$h/calls"
expect_ok "start again" run "$h" start
[ "$(grep -cx "app $(id -un) mitzo_services" "$r/postgres/data/pg_ident.conf")" = 1 ] && ! grep -q "provision.sql" "$h/calls" &&
  pass "the role and the right to connect as it are made once" || fail "provisioned twice: $(cat "$h/calls")"
FAIL=services expect_refused "start says that the services do not come up" "mitzo-services did not come up" run "$h" start
LOADED="$all" expect_ok "status: the services work" run "$h" status
[[ "$LAST" == *"mitzo-services works"*"tools: handover_read web_read"*"left out: knowledge"* ]] &&
  pass "status names the tools and what is left out" || fail "status: $LAST"
FAIL=services LOADED="$all" expect_refused "status: services that do not answer" "DOWN mitzo-services: curl" run "$h" status
for case in '"store": true|"ok": false|store does not answer' '"connected": true|"connected": false|gateway is not connected' \
  '"cursor": null, "last_error": null|"last_error": "provider_refused: x"|mitzo: provider_refused' '"running": true|"running": false|mitzo: not running'; do
  python3 - "$case" >"$h/health" <<'PY'
import sys
old, new, _ = sys.argv[1].split("|")
healthy = '{"ok": true, "store": true, "gateway": {"connected": true, "exchanged": true, "last_error": null}, "services": [{"name": "mitzo", "running": true, "cursor": null, "last_error": null}]}'
print(healthy.replace(old, new))
PY
  LOADED="$all" expect_refused "status: ${case##*|}" "${case##*|}" run "$h" status
done
mv "$h/health" "$WORK/last-health"
LOADED="postgres kerneld gateway" expect_refused "status: services that are not loaded" "DOWN dev.mitzo.app.services" run "$h" status
: >"$h/calls"
LOADED="$all" expect_ok "restart restarts all four" run "$h" restart
order="$(grep -o 'kickstart -k gui/[0-9]*/[^ ]*' "$h/calls" | sed 's/.*dev\.mitzo\.app\.//' | tr '\n' ' ')"
[ "$order" = "$all " ] && pass "restart order: $order" || fail "restart order: $order"
LOADED="services" expect_ok "restart services" run "$h" restart services
: >"$h/calls"
LOADED="$all" expect_ok "stop stops the services first" run "$h" stop
order="$(grep -o 'bootout gui/[0-9]*/[^ ]*' "$h/calls" | sed 's/.*dev\.mitzo\.app\.//' | tr '\n' ' ')"
[ "$order" = "services gateway kerneld postgres " ] && pass "stop order: $order" || fail "stop order: $order"

# Going back, and on again.
: >"$h/calls"
LOADED="$all" expect_ok "services --off" run "$h" services --off
if [ "$(json_field "$kj" '"mitzo_tools" in d["launcher"]["harness"] or "providers" in d')" = False ] &&
  [ "$(json_field "$kj" 'd["launcher"]["harness"]["instructions_dir"]')" = "$r/instructions" ] &&
  [ "$(json_field "$gj" 'd.pop("instructions_dir")')" = "$r/instructions" ] &&
  cmp -s <(json_field "$gj" '[d.pop("instructions_dir"), d][1]') <(json_field "$WORK/gj-before" d) &&
  grep -q "bootout gui/[0-9]*/dev.mitzo.app.services" "$h/calls" && [ "$(grep -c bootout "$h/calls")" = 1 ] &&
  [ ! -e "$agents/dev.mitzo.app.services.plist" ] && [ ! -e "$sj" ] && [ -s "$r/secrets/provider-mitzo" ] && [ -s "$r/secrets/service-mitzo" ]; then
  pass "both files are as before but for the chats' texts, its agent is gone, and its credentials stay"
else
  fail "off: $(cat "$kj" "$gj" "$h/calls")"
fi
cmp -s "$kj.backup-1" "$WORK/kj-before" && cmp -s "$kj.backup-2" "$WORK/kj-first" &&
  cmp -s "$gj.backup-1" "$WORK/gj-before" && [ "$(mode_of "$kj.backup-2")" = 600 ] &&
  pass "every earlier file is still there, the one from before the services first" || fail "backups: $(ls "$r/kerneld" "$r/gateway")"
expect_ok "services --off again" run "$h" services --off
[[ "$LAST" == *"nothing changed"* ]] && pass "changes nothing" || fail "off twice: $LAST"
LOADED="postgres kerneld gateway" expect_ok "status without the services" run "$h" status
expect_ok "the services are set up again" run "$h" services --no-web
expect_ok "and taken out" run "$h" services --off
expect_ok "and set up with no argument" run "$h" services
[ "$(tools)" = handover_read ] && [ "$(cat "$h/credential-adds")" = 5 ] &&
  [ "$(json_field "$sj" 'd["provider"]["inbox"]["credential_file"]')" = "$r/secrets/service-mitzo" ] &&
  pass "with what was chosen before, and the same credentials" || fail "on again: $(tools)"

# An installation that has services.json already: from before the inbox, with
# the entry made by hand, and with the credential made but not the entry.
entry='d["provider"].get("inbox", "none")'
edit "$sj" 'del d["provider"]["inbox"]'
cp "$sj" "$WORK/sj-no-inbox"
mv "$r/secrets/service-mitzo" "$WORK/service-mitzo"
cp "$kj" "$WORK/kj-no-inbox"
cp "$gj" "$WORK/gj-no-inbox"
expect_ok "services that run get the inbox with no argument" run "$h" services
[[ "$LAST" == *"credential service-mitzo made for service:mitzo"*"changed: services.json"$'\n'*"added: the session inbox"*"to run it:"* ]] &&
  [ "$(cat "$h/credential-adds")" = 6 ] && [ "$(mode_of "$r/secrets/service-mitzo")" = 600 ] &&
  [[ "$LAST" != *"$(cat "$r/secrets/service-mitzo")"* ]] &&
  cmp -s "$kj" "$WORK/kj-no-inbox" && cmp -s "$gj" "$WORK/gj-no-inbox" &&
  cmp -s <(json_field "$sj" '[d["provider"].pop("inbox"), d][1]') <(json_field "$WORK/sj-no-inbox" d) &&
  pass "only that entry and its credential are new, and both are named" || fail "the inbox added: $LAST"
cp "$WORK/sj-no-inbox" "$sj"
expect_ok "a credential without its entry" run "$h" services
[ "$(cat "$h/credential-adds")" = 6 ] && [[ "$LAST" == *"service-mitzo already kept"* ]] &&
  [ "$(json_field "$sj" "$entry")" = "{'credential_file': '$r/secrets/service-mitzo'}" ] &&
  pass "is used, and no second one is made" || fail "a kept credential: $LAST"
cp "$WORK/sj-no-inbox" "$sj"
touch "$h/before-the-inbox"
expect_refused "a build from before the inbox is refused, and why" \
  'unknown field `inbox`'$'\n''services: mitzo-services does not take this configuration; nothing was changed' run "$h" services
cmp -s "$sj" "$WORK/sj-no-inbox" && cmp -s "$kj" "$WORK/kj-no-inbox" && cmp -s "$gj" "$WORK/gj-no-inbox" &&
  pass "and no file that an agent reads has changed" || fail "after an older build: $(cat "$sj")"
rm "$h/before-the-inbox"
printf 'by-hand\n' >"$h/by-hand"
chmod 600 "$h/by-hand"
mv "$r/secrets/service-mitzo" "$WORK/service-mitzo"
for by_hand in "{'credential_file': '$h/by-hand'}" None; do
  edit "$sj" "d['provider']['inbox'] = $by_hand"
  cp "$sj" "$WORK/sj-by-hand"
  expect_ok "an entry made by hand: $by_hand" run "$h" services
  cmp -s "$sj" "$WORK/sj-by-hand" && [ "$(cat "$h/credential-adds")" = 6 ] && [ ! -e "$r/secrets/service-mitzo" ] &&
    pass "is kept, and no credential is made" || fail "by hand: $LAST"
done
expect_ok "an entry made by hand: services --off" run "$h" services --off
expect_ok "and on again" run "$h" services
[ "$(json_field "$sj" "$entry")" = None ] && [ "$(cat "$h/credential-adds")" = 6 ] &&
  pass "the entry put aside is the one that comes back" || fail "by hand, on again: $LAST"
mv "$WORK/service-mitzo" "$r/secrets/service-mitzo"

# A new installation, with the services before its first start.
hf="$(installed_home)"
mkdir -p "$hf/.mitzo-app/postgres/data" "$hf/library/current"
echo 17 >"$hf/.mitzo-app/postgres/data/PG_VERSION"
: >"$hf/.mitzo-app/postgres/data/pg_ident.conf"
for step in kerneld tls gateway "services --knowledge $hf/library --tree texts" plists start; do
  # shellcheck disable=SC2086
  expect_ok "a new installation: ${step%% *}" run "$hf" $step
done
[ "$(ls "$hf/Library/LaunchAgents" | wc -l | tr -d ' ')" = 4 ] && grep -q "bootstrap .*services" "$hf/calls" &&
  pass "a new installation runs all four agents" || fail "a new installation: $(cat "$hf/calls")"
before="$(r="$hf/.mitzo-app"; sums)"
LOADED="$all" expect_ok "a new installation: services again" run "$hf" services
[ "$(r="$hf/.mitzo-app"; sums)" = "$before" ] && pass "changes nothing" || fail "a second run on a new installation: $LAST"

# The kernel's other form: a list of harnesses, each with its kind and relay.
# Only Claude Code's has Mitzo's tools.
kf="$hf/.mitzo-app/kerneld/kerneld.json"
gf="$hf/.mitzo-app/gateway/gateway.json"
edit "$kf" 'd["launcher"]["harnesses"] = [{"kind": "other"}, {"kind": "claude-code", "relay": d["launcher"].pop("relay"), **d["launcher"].pop("harness")}]'
before="$(r="$hf/.mitzo-app"; sums)"
expect_ok "a list of harnesses: services" run "$hf" services
[ "$(r="$hf/.mitzo-app"; sums)" = "$before" ] && pass "changes nothing either" || fail "a list of harnesses: $LAST"
edit "$kf" 'del d["launcher"]["harnesses"][1]["instructions_dir"]'
edit "$gf" 'd["instructions_dir"] = "/elsewhere"'
expect_ok "a list of harnesses: services --no-web" run "$hf" services --no-web
[ "$(json_field "$kf" '[t["name"] for t in d["launcher"]["harnesses"][1]["mitzo_tools"]]')" = "['handover_read', 'knowledge_read']" ] &&
  [ "$(json_field "$kf" 'd["launcher"]["harnesses"][1]["instructions_dir"]')" = /elsewhere ] &&
  [ "$(json_field "$kf" '(d["launcher"]["harnesses"][0], "harness" in d["launcher"])')" = "({'kind': 'other'}, False)" ] &&
  pass "only Claude Code's entry gets the tools, and the directory that the gateway names" || fail "a list of harnesses: $(cat "$kf")"
edit "$gf" 'd["instructions_dir"] = "/another"'
before="$(r="$hf/.mitzo-app"; sums)"
expect_refused "two directories for the chats' texts are refused" "different directories" run "$hf" services --web
[ "$(r="$hf/.mitzo-app"; sums)" = "$before" ] && pass "and nothing has changed" || fail "two directories: $LAST"
expect_ok "a list of harnesses: services --off" run "$hf" services --off
[ "$(json_field "$kf" '"mitzo_tools" in d["launcher"]["harnesses"][1] or "providers" in d')" = False ] &&
  pass "takes the tools out of that entry" || fail "a list of harnesses, off: $(cat "$kf")"
edit "$kf" 'd["launcher"]["harnesses"].pop()'
expect_refused "a list without Claude Code is refused" "no claude-code harness" run "$hf" services

expect_ok "the fourth agent is installed again" run "$h" plists
LOADED="services" expect_refused "uninstall refuses while the services are loaded" "is loaded" run "$h" uninstall
expect_ok "uninstall with the services" run "$h" uninstall
trash="$(ls -d "$h/.Trash"/mitzo-app-* 2>/dev/null | head -1)"
[ ! -e "$r" ] && [ -s "$trash/mitzo-app/services/services.json" ] && [ -s "$trash/mitzo-app/secrets/service-mitzo" ] && [ -f "$trash/dev.mitzo.app.services.plist" ] &&
  [ -z "$(ls "$agents")" ] && pass "moves their agent and their directory to the Trash" || fail "uninstall: $(ls "$agents" "$trash")"

# Going back to the whole earlier version, as docs/install.md says it.
mv "$h/.mitzo-app.before" "$h/.mitzo-app"
: >"$h/calls"
expect_ok "the copy from before the update: plists" run "$h" plists
expect_ok "the copy from before the update: start" run "$h" start
[ "$(ls "$agents" | wc -l | tr -d ' ')" = 3 ] && ! grep -q "services" "$h/calls" && ! grep -q "mitzo_tools" "$kj" &&
  pass "runs as it did, with three agents" || fail "the copy: $(ls "$agents") $(cat "$h/calls")"

finish
