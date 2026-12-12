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

TRACK_JSON="$(echo "${SEARCH_JSON}" | jq -c '[.groups[] | .tracks[]][0] // empty')"
REF="$(echo "${TRACK_JSON}" | jq -r '.reference // empty')"
if [[ -z "${REF}" ]]; then
  echo "no playable track found; stop after search" >&2
  exit 0
fi
METADATA="$(echo "${TRACK_JSON}" | jq -c '{title, artist, album, album_id, duration_ms, cover_url, extra}')"

echo "== resolve =="
RESOLVE_BODY="$(jq -n --arg ref "${REF}" --argjson metadata "${METADATA}" \
  '{track_ref: $ref, delivery: "auto", metadata: $metadata}')"
PLAN_JSON="$(curl -fsS "${auth[@]}" -X POST \
  -H 'content-type: application/json' \
  -d "${RESOLVE_BODY}" \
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
