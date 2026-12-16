#!/usr/bin/env bash
# O-3: reproducible 3-node live acceptance test (no Docker).
#
#   node1 = archive miner (never prunes), bootnode
#   node2 = pruning miner (--prism-prune, small --prism-k-prune), peered off node1
#   node3 = fresh, non-mining; started only after node2's log shows pruning fired
#
# PASS: every node logs "confirmed via stage-1" AND all three report the same
# finalized hash at a common height, within TIMEOUT_MIN minutes.
# Exit status is non-zero on any failure; logs are always kept.
#
# Usage:  scripts/devnet-acceptance.sh [path/to/argonaut-node]
#   (default target/release/argonaut-node)
# Env:    TIMEOUT_MIN   overall budget per wait phase, minutes (default 40)
#         K_PRUNE       --prism-k-prune for node2 (default 6 == k_deep, the
#                       minimum validate_k_prune accepts)
#         DIFF_SHIFT    prismDifficultyShift (default 20, minutes-scale confirms)
#         WORKDIR       where specs, data and logs go (default: fresh mktemp dir)
#         BASE_PORT     first of 3 p2p ports (default 31333); RPC ports are
#                       BASE_PORT+1000.. (default 32333..)
set -euo pipefail

BIN="${1:-target/release/argonaut-node}"
TIMEOUT_MIN="${TIMEOUT_MIN:-40}"
K_PRUNE="${K_PRUNE:-6}"
DIFF_SHIFT="${DIFF_SHIFT:-20}"
BASE_PORT="${BASE_PORT:-31333}"
WORKDIR="${WORKDIR:-$(mktemp -d -t argonaut-accept.XXXXXX)}"
LOGLEVEL="info,prism=debug" # "confirmed via ..." is a debug line on target prism

[ -x "$BIN" ] || { echo "binary not found or not executable: $BIN" >&2; exit 2; }
command -v python3 >/dev/null || { echo "python3 required" >&2; exit 2; }
command -v curl >/dev/null || { echo "curl required" >&2; exit 2; }
mkdir -p "$WORKDIR"
echo "workdir/logs: $WORKDIR"

KEY1=0000000000000000000000000000000000000000000000000000000000000001
KEY2=0000000000000000000000000000000000000000000000000000000000000002
KEY3=0000000000000000000000000000000000000000000000000000000000000003
P1=$BASE_PORT;       P2=$((BASE_PORT + 1)); P3=$((BASE_PORT + 2))
R1=$((BASE_PORT + 1000)); R2=$((BASE_PORT + 1001)); R3=$((BASE_PORT + 1002))

PIDS=()
cleanup() {
  local rc=$?
  for pid in "${PIDS[@]:-}"; do
    [ -n "$pid" ] && kill "$pid" 2>/dev/null || true
  done
  for pid in "${PIDS[@]:-}"; do
    [ -n "$pid" ] && wait "$pid" 2>/dev/null || true
  done
  echo "nodes stopped; logs kept in $WORKDIR (exit $rc)"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

fail() { echo "FAIL: $*" >&2; exit 1; }

# ---- chain spec: build, set shift, convert to raw -------------------------
"$BIN" build-spec --chain local > "$WORKDIR/plain.json" 2> "$WORKDIR/build-spec.log" \
  || fail "build-spec --chain local (see $WORKDIR/build-spec.log)"
python3 - "$WORKDIR/plain.json" "$DIFF_SHIFT" <<'EOF'
import json, sys
path, shift = sys.argv[1], int(sys.argv[2])
spec = json.load(open(path))
spec.setdefault("properties", {})["prismDifficultyShift"] = shift
json.dump(spec, open(path, "w"), indent=2)
EOF
"$BIN" build-spec --chain "$WORKDIR/plain.json" --raw > "$WORKDIR/spec.json" 2>> "$WORKDIR/build-spec.log" \
  || fail "build-spec --raw (see $WORKDIR/build-spec.log)"
SPEC="$WORKDIR/spec.json"

# ---- node-key peer id for the bootnodes ------------------------------------
peer_id() {
  echo -n "$1" > "$WORKDIR/key.tmp"
  "$BIN" key inspect-node-key --file "$WORKDIR/key.tmp" 2>/dev/null | tail -n1 | tr -d '[:space:]'
}
PID1="$(peer_id "$KEY1")"; PID2="$(peer_id "$KEY2")"
[ -n "$PID1" ] && [ -n "$PID2" ] || fail "could not derive peer ids via 'key inspect-node-key'"
BOOT1="/ip4/127.0.0.1/tcp/$P1/p2p/$PID1"
BOOT2="/ip4/127.0.0.1/tcp/$P2/p2p/$PID2"

start_node() { # name key p2p-port rpc-port extra-args...
  local name=$1 key=$2 port=$3 rpc=$4; shift 4
  mkdir -p "$WORKDIR/$name"
  "$BIN" --chain "$SPEC" --base-path "$WORKDIR/$name/data" --name "$name" \
    --node-key "$key" --port "$port" --rpc-port "$rpc" --prometheus-port $((rpc + 1000)) \
    --network-backend libp2p -l "$LOGLEVEL" "$@" \
    > "$WORKDIR/$name.log" 2>&1 &
  PIDS+=("$!")
  echo "started $name pid=$! p2p=$port rpc=$rpc"
}

alive() { # fail fast if a node died
  local i=0
  for pid in "${PIDS[@]}"; do
    kill -0 "$pid" 2>/dev/null || fail "node process $pid exited early; see logs in $WORKDIR"
    i=$((i + 1))
  done
}

DEADLINE_S=$((TIMEOUT_MIN * 60))
wait_for_log() { # file pattern description
  local start=$SECONDS
  until grep -q -- "$2" "$1" 2>/dev/null; do
    alive
    [ $((SECONDS - start)) -lt "$DEADLINE_S" ] || fail "timeout waiting for: $3 ($1)"
    sleep 5
  done
  echo "ok: $3"
}

rpc() { # port method params-json
  curl -s -m 10 -H 'Content-Type: application/json' \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"$2\",\"params\":$3}" "http://127.0.0.1:$1"
}
jfield() { python3 -c 'import json,sys
try:
    d=json.load(sys.stdin); r=d.get("result")
    print("" if r is None else r)
except Exception:
    print("")' ; }

finalized_height() { # port -> decimal or empty
  local head hex
  head="$(rpc "$1" chain_getFinalizedHead '[]' | jfield)"
  [ -n "$head" ] || return 0
  hex="$(rpc "$1" chain_getHeader "[\"$head\"]" | python3 -c 'import json,sys
try:
    print(json.load(sys.stdin)["result"]["number"])
except Exception:
    print("")')"
  [ -n "$hex" ] && printf '%d' "$hex"
}
hash_at() { rpc "$1" chain_getBlockHash "[$2]" | jfield; } # port height(decimal)

# ---- run -------------------------------------------------------------------
start_node node1 "$KEY1" "$P1" "$R1" --validator
start_node node2 "$KEY2" "$P2" "$R2" --validator --bootnodes "$BOOT1" \
  --prism-prune --prism-k-prune "$K_PRUNE"

wait_for_log "$WORKDIR/node1.log" "confirmed via stage-1" "node1 confirmed a level via stage-1"
wait_for_log "$WORKDIR/node2.log" "pruning active" "node2 pruning has fired"

start_node node3 "$KEY3" "$P3" "$R3" --bootnodes "$BOOT1" --bootnodes "$BOOT2"

wait_for_log "$WORKDIR/node2.log" "confirmed via stage-1" "node2 confirmed a level via stage-1"
wait_for_log "$WORKDIR/node3.log" "confirmed via stage-1" "node3 (fresh) confirmed a level via stage-1"

# Same finalized hash at a common height on all three nodes.
start=$SECONDS
while :; do
  alive
  h1="$(finalized_height "$R1" || true)"; h2="$(finalized_height "$R2" || true)"; h3="$(finalized_height "$R3" || true)"
  if [ -n "$h1" ] && [ -n "$h2" ] && [ -n "$h3" ]; then
    common=$h1; [ "$h2" -lt "$common" ] && common=$h2; [ "$h3" -lt "$common" ] && common=$h3
    if [ "$common" -ge 1 ]; then
      a="$(hash_at "$R1" "$common")"; b="$(hash_at "$R2" "$common")"; c="$(hash_at "$R3" "$common")"
      echo "finalized heights n1=$h1 n2=$h2 n3=$h3; common=$common"
      echo "  hash@$common  n1=$a  n2=$b  n3=$c"
      if [ -n "$a" ] && [ "$a" = "$b" ] && [ "$a" = "$c" ]; then
        echo "PASS: all nodes confirmed via stage-1 and agree on finalized hash $a at height $common"
        exit 0
      fi
    fi
  fi
  [ $((SECONDS - start)) -lt "$DEADLINE_S" ] || fail "finalized hashes did not converge at a common height within ${TIMEOUT_MIN}m"
  sleep 10
done
