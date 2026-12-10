#!/usr/bin/env bash
# forge-relay failover rehearsal — a SINGLE-HOST LOGICAL SIMULATION.
#
# Builds the relay image, starts compose.rehearsal.yml with throwaway secrets
# and the `signed` route of relay.rehearsal.toml (HMAC + query_echo handshake),
# sends HMAC-signed synthetic requests through the one public URL and runs:
#
#   1. the GET handshake, baseline delivery and the post-success deletion check
#   2. destination outage: ingress keeps accepting, region A queues
#   3. region A down (its database stopped): the router fails over to B
#   4. destination recovery: B drains; A's backlog waits for A
#   5. region A back: A drains its backlog; the router prefers A again
#   6. restart of one instance under traffic
#   7. final accounting: queues empty, no per-job history, mock counts
#
# Every number printed is read from the running stack. Needs docker (compose
# v2), curl, openssl and jq. Env: KEEP=1 leaves the stack up; SKIP_BUILD=1
# reuses an existing image; RELAY_IMAGE names it.

set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../../.." && pwd)"
export RELAY_IMAGE="${RELAY_IMAGE:-forge-relay:rehearsal}"
export REHEARSAL_PORT="${REHEARSAL_PORT:-18080}"
export REHEARSAL_STATS_PORT="${REHEARSAL_STATS_PORT:-18404}"
export REHEARSAL_DEST_PORT="${REHEARSAL_DEST_PORT:-18090}"

# Throwaway secrets, generated per run and never written to disk.
REHEARSAL_PG_PASSWORD="$(openssl rand -hex 16)"
REHEARSAL_SIGNED_SECRET="$(openssl rand -hex 32)"
REHEARSAL_HANDSHAKE_TOKEN="$(openssl rand -hex 16)"
REHEARSAL_OPS_TOKEN="$(openssl rand -hex 24)"
export REHEARSAL_PG_PASSWORD REHEARSAL_SIGNED_SECRET REHEARSAL_HANDSHAKE_TOKEN REHEARSAL_OPS_TOKEN

URL="http://127.0.0.1:${REHEARSAL_PORT}"
# The route relay.rehearsal.toml declares.
ROUTE="signed"
ROUTE_PATH="/in/signed"
SENT_OK=0
SENT_FAIL=0
SEQ=0

dc() { docker compose -f "$HERE/compose.rehearsal.yml" "$@"; }
say() { printf '\n== %s\n' "$*"; }
note() { printf '   %s\n' "$*"; }

cleanup() {
  if [[ "${KEEP:-0}" != "1" ]]; then
    dc down -v --remove-orphans >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

# send N LABEL [PAUSE] — N signed synthetic requests through the public URL,
# PAUSE seconds apart.
send() {
  local n="$1" label="$2" pause="${3:-0}" ok=0 other="" body sig code i
  for ((i = 1; i <= n; i++)); do
    SEQ=$((SEQ + 1))
    body="{\"event\":\"rehearsal\",\"items\":[{\"id\":\"${label}-${SEQ}\"}]}"
    sig="sha256=$(printf '%s' "$body" | openssl dgst -sha256 -hmac "$REHEARSAL_SIGNED_SECRET" | awk '{print $NF}')"
    code="$(curl -s -o /dev/null -w '%{http_code}' -X POST "$URL$ROUTE_PATH" \
      -H 'Content-Type: application/json' -H "X-Signature: $sig" --data-binary "$body" || true)"
    if [[ "$code" == "200" ]]; then ok=$((ok + 1)); else other="$other $code"; fi
    sleep "$pause"
  done
  SENT_OK=$((SENT_OK + ok))
  SENT_FAIL=$((SENT_FAIL + n - ok))
  note "sent $n ($label): 200 x$ok${other:+, other:$other}"
}

# queue pg-x — status counts of the relay queue in that region's database.
queue() {
  local out
  if ! out="$(dc exec -T "$1" psql -U relay -d relay -At -F= -c \
    "SELECT status, count(*) FROM sync_queue WHERE queue_name = '$ROUTE' GROUP BY 1 ORDER BY 1" 2>/dev/null)"; then
    echo "unreachable"
    return
  fi
  [[ -z "$out" ]] && out="empty"
  echo "$out" | tr '\n' ' ' | sed 's/ $//'
}

undelivered() {
  dc exec -T "$1" psql -U relay -d relay -At -c \
    "SELECT count(*) FROM sync_queue WHERE queue_name = '$ROUTE'" 2>/dev/null || echo "?"
}

events() {
  dc exec -T "$1" psql -U relay -d relay -At -c \
    "SELECT count(*) FROM queue_event WHERE queue_name = '$ROUTE'" 2>/dev/null || echo "?"
}

mock() { curl -s "http://127.0.0.1:${REHEARSAL_DEST_PORT}/stats" || echo '(stopped)'; }
mock_unique() { curl -s "http://127.0.0.1:${REHEARSAL_DEST_PORT}/stats" | jq -r '.unique // 0' 2>/dev/null || echo 0; }

# router — region status as the health-aware proxy sees it.
router() {
  curl -s "http://127.0.0.1:${REHEARSAL_STATS_PORT}/stats;csv" |
    awk -F, '$1=="relays" && $2 ~ /^relay-/ {printf "%s=%s ", $2, $18}' | sed 's/ $//'
}

state() {
  note "region A: $(queue pg-a) | region B: $(queue pg-b) | router: $(router)"
  note "destination: $(mock)"
}

wait_until() {
  local what="$1" limit="$2" start=$SECONDS
  shift 2
  until "$@"; do
    if ((SECONDS - start > limit)); then
      note "TIMEOUT after ${limit}s waiting for: $what"
      return 1
    fi
    sleep 1
  done
  note "$what (after $((SECONDS - start))s)"
}

region_up() { [[ "$(router)" == *"relay-${1}1=UP"* && "$(router)" == *"relay-${1}2=UP"* ]]; }
region_down() { [[ "$(router)" == *"relay-${1}1=DOWN"* && "$(router)" == *"relay-${1}2=DOWN"* ]]; }
unique_is() { [[ "$(mock_unique)" == "$1" ]]; }
queue_empty() { [[ "$(undelivered "$1")" == "0" ]]; }
holds() { [[ "$(undelivered "$1")" == "$2" ]]; }

say "forge-relay rehearsal (route: $ROUTE) — single-host logical simulation (not physical regions)"
if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
  say "build $RELAY_IMAGE"
  docker build -q -f "$ROOT/crates/forge-relay/Dockerfile" -t "$RELAY_IMAGE" "$ROOT" >/dev/null
fi
note "image $RELAY_IMAGE $(docker image inspect "$RELAY_IMAGE" --format '{{.Id}}' | cut -c1-19)"
dc down -v --remove-orphans >/dev/null 2>&1 || true
dc up -d --quiet-pull >/dev/null 2>&1
wait_until "all four relays ready behind the router" 120 bash -c "$(declare -f router region_up); $(declare -p REHEARSAL_STATS_PORT); region_up a && region_up b"
FAILURES=0
check() { if "$@"; then :; else FAILURES=$((FAILURES + 1)); fi; }

say "1. GET handshake, baseline delivery and post-success deletion"
CHALLENGE="$(curl -s "$URL$ROUTE_PATH?mode=subscribe&token=$REHEARSAL_HANDSHAKE_TOKEN&echo=1158201444" || true)"
BAD_CHALLENGE="$(curl -s -o /dev/null -w '%{http_code}' "$URL$ROUTE_PATH?mode=subscribe&token=wrong&echo=1" || true)"
note "handshake with the token: '$CHALLENGE'; with a wrong token: $BAD_CHALLENGE"
[[ "$CHALLENGE" == "1158201444" && "$BAD_CHALLENGE" == "403" ]] || FAILURES=$((FAILURES + 1))
UNSIGNED="$(curl -s -o /dev/null -w '%{http_code}' -X POST "$URL$ROUTE_PATH" -H 'Content-Type: application/json' --data-binary '{}' || true)"
note "unsigned request: $UNSIGNED"
[[ "$UNSIGNED" == "403" ]] || FAILURES=$((FAILURES + 1))
send 5 baseline
check wait_until "5 delivered" 60 unique_is 5
check wait_until "region A queue empty" 30 queue_empty pg-a
sleep 3 # past the timeline flush tick
note "queue_event rows for the relay queue: A=$(events pg-a) B=$(events pg-b)"
state

say "2. destination outage: ingress keeps accepting, A holds the backlog"
dc stop destination >/dev/null 2>&1
send 5 dest-outage
check wait_until "region A holds 5 undelivered" 30 holds pg-a 5
sleep 8
note "readyz through the router while the destination is down: $(curl -s -o /dev/null -w '%{http_code}' "$URL/readyz")"
state

say "3. region A down (pg-a stopped): failover to B"
dc stop pg-a >/dev/null 2>&1
check wait_until "router marks region A down" 30 region_down a
send 5 failover
check wait_until "region B holds 5 undelivered" 30 holds pg-b 5
state

say "4. destination recovery: B drains, A's backlog waits for A"
dc start destination >/dev/null 2>&1
check wait_until "region B drained" 90 queue_empty pg-b
check wait_until "10 delivered (5 baseline + 5 from B)" 30 unique_is 10
state

say "5. region A back: its backlog drains, the router prefers A again"
dc start pg-a >/dev/null 2>&1
reachable() { [[ "$(queue pg-a)" != "unreachable" ]]; }
check wait_until "pg-a accepting connections" 60 reachable
note "region A backlog as soon as pg-a is back: $(queue pg-a)"
check wait_until "router marks region A up" 60 region_up a
check wait_until "region A drained" 150 queue_empty pg-a
check wait_until "15 delivered" 30 unique_is 15
send 3 a-preferred
check wait_until "18 delivered" 30 unique_is 18
note "region B after new traffic (expected empty: A is preferred): $(queue pg-b)"
state

say "6. restart of one instance (relay-a1) under traffic"
RESTART_LOG="$(mktemp)"
send 20 restart-traffic 0.4 >"$RESTART_LOG" &
SENDER=$!
sleep 2
dc restart relay-a1 >/dev/null 2>&1
note "relay-a1 restarted (SIGTERM, graceful) while traffic was flowing"
wait "$SENDER" || true
cat "$RESTART_LOG"
# The background subshell's counters are not shared; re-derive them.
RESTART_OK="$(grep -o '200 x[0-9]*' "$RESTART_LOG" | grep -o '[0-9]*$')"
rm -f "$RESTART_LOG"
SENT_OK=$((SENT_OK + RESTART_OK))
SENT_FAIL=$((SENT_FAIL + 20 - RESTART_OK))
check wait_until "router sees relay-a1 again" 60 region_up a
check wait_until "every accepted request delivered ($SENT_OK)" 120 unique_is "$SENT_OK"
state

say "7. final accounting"
check wait_until "region A empty" 60 queue_empty pg-a
check wait_until "region B empty" 60 queue_empty pg-b
sleep 3
note "accepted (200): $SENT_OK, refused/failed at ingress: $SENT_FAIL"
note "destination: $(mock)"
FORWARD_ERRORS="$(mock | jq -r '.bad_signature + .wrong_host + .wrong_content_type' 2>/dev/null || echo "?")"
note "deliveries with a bad signature, Host or Content-Type: $FORWARD_ERRORS"
[[ "$FORWARD_ERRORS" == "0" ]] || FAILURES=$((FAILURES + 1))
note "queue_event rows for the relay queue: A=$(events pg-a) B=$(events pg-b)"
note "dead rows: A=$(dc exec -T pg-a psql -U relay -d relay -At -c "SELECT count(*) FROM sync_queue WHERE status='dead'") B=$(dc exec -T pg-b psql -U relay -d relay -At -c "SELECT count(*) FROM sync_queue WHERE status='dead'")"
for r in relay-a1 relay-a2 relay-b1 relay-b2; do
  # The relay image has no shell or curl: read its ops listener from the
  # destination's container, which shares the private delivery network.
  m="$(dc exec -T -e OPS_TOKEN="$REHEARSAL_OPS_TOKEN" destination python3 -c '
import os, sys, urllib.request
req = urllib.request.Request(sys.argv[1], headers={"Authorization": "Bearer " + os.environ["OPS_TOKEN"]})
print(urllib.request.urlopen(req, timeout=5).read().decode())' "http://$r:9090/metrics" 2>/dev/null)"
  acc="$(echo "$m" | awk '/^forge_relay_requests_accepted_total\{route="'"$ROUTE"'"\}/ {print $2}')"
  del="$(echo "$m" | awk '/^forge_relay_deliveries_total\{route="'"$ROUTE"'"\}/ {print $2}')"
  ret="$(echo "$m" | sed -n 's/^forge_relay_delivery_retries_total{route="'"$ROUTE"'",class="\([a-z0-9_]*\)"} \([1-9][0-9]*\)$/\1=\2/p' | tr '\n' ' ')"
  note "$r (since its last start): accepted=$acc delivered=$del retries: ${ret:-none}"
done
if ((FAILURES > 0)); then
  say "RESULT: $FAILURES check(s) failed"
  exit 1
fi
say "RESULT: all checks passed"
