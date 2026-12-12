#!/usr/bin/env bash
set -euo pipefail

BASE="${LAETIBEAT_SERVER_URL:-http://127.0.0.1:8080}"
TOKEN="${LAETIBEAT_SERVER_TOKEN:-dev}"
QUERY="${1:-周杰伦}"

auth=(-H "Authorization: Bearer ${TOKEN}")

echo "== health =="
curl -fsS "${BASE}/v1/health" | jq .

echo "== sources =="
curl -fsS "${auth[@]}" "${BASE}/v1/sources" | jq .

echo "== search =="
SEARCH_JSON="$(curl -fsS "${auth[@]}" --get \
  --data-urlencode "q=${QUERY}" \
  "${BASE}/v1/search")"
echo "${SEARCH_JSON}" | jq .

REF="$(echo "${SEARCH_JSON}" | jq -r '.groups[] | .tracks[0].reference // empty' | head -n 1)"
if [[ -z "${REF}" ]]; then
  echo "no playable track found; stop after search" >&2
  exit 0
fi

echo "== resolve =="
PLAN_JSON="$(curl -fsS "${auth[@]}" -X POST \
  -H 'content-type: application/json' \
  -d "{\"track_ref\":\"${REF}\",\"delivery\":\"auto\"}" \
  "${BASE}/v1/playback/resolve")"
echo "${PLAN_JSON}" | jq .

PROXY_URL="$(echo "${PLAN_JSON}" | jq -r '.proxy.url // empty')"
if [[ -z "${PROXY_URL}" ]]; then
  echo "no proxy URL returned" >&2
  exit 1
fi

echo "== stream (first bytes) =="
OUT="/tmp/laetibeat-smoke.bin"
curl -fsS "${BASE}${PROXY_URL}" -o "${OUT}"
ls -lh "${OUT}"
if command -v ffprobe >/dev/null 2>&1; then
  ffprobe -v error -show_entries format=format_name,duration,bit_rate -of default=nw=1 "${OUT}" || true
fi
