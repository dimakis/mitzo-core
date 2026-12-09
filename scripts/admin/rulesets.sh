# Ruleset rendering and matching for provision.sh (sourced, and tested offline
# by test-provision.sh). Needs jq.

# The gate statuses whose integration_id placeholder 0 becomes the App's ID.
GATE_CONTEXTS='["Judge (default branch)", "Centaur final LGTM"]'

# render_ruleset FILE APP_ID: the ruleset body to send, with the gate statuses'
# placeholder 0 replaced by APP_ID. Other entries are left as they are.
render_ruleset() {
  jq --argjson app "$2" --argjson gates "$GATE_CONTEXTS" '
    (.rules[]? | select(.type == "required_status_checks") | .parameters.required_status_checks[])
      |= (if (.context as $c | $gates | index($c)) != null and .integration_id == 0
          then .integration_id = $app else . end)
    | {name, target, enforcement, conditions, bypass_actors, rules}' "$1"
}

# ruleset_unbound BODY: succeeds if an integration_id 0 is left anywhere.
ruleset_unbound() {
  jq -e '[.. | objects | select(has("integration_id")) | select(.integration_id == 0)] | length > 0' <<<"$1" >/dev/null
}

# ruleset_binds_gates BODY: succeeds if the ruleset requires a gate status.
ruleset_binds_gates() {
  jq -e --argjson gates "$GATE_CONTEXTS" '
    [.rules[]? | select(.type == "required_status_checks") | .parameters.required_status_checks[]
      | select(.context as $c | $gates | index($c) != null)] | length > 0' <<<"$1" >/dev/null
}

# ruleset_matches WANT LIVE: succeeds if every field of WANT is present with
# the same value in LIVE. GitHub may add defaults to LIVE; arrays must have the
# same length and match element for element in any order.
ruleset_matches() {
  jq -e --argjson live "$2" '
    def within($b):
      if type == "object" then ($b | type) == "object"
        and (to_entries | all(.[]; . as $e | ($b | has($e.key)) and ($e.value | within($b[$e.key]))))
      elif type == "array" then ($b | type) == "array" and length == ($b | length)
        and all(.[]; . as $e | any($b[]; . as $x | $e | within($x)))
      else . == $b end;
    within($live)' <<<"$1" >/dev/null
}
