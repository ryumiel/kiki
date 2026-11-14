#!/bin/bash
set -euo pipefail
r=$(mktemp -d "${TMPDIR:-/tmp}/kiki-shell.XXXXXX")
printf 'Qualification logs: %s\n' "$r"
mkdir -p "$r/data/config"
printf '%s\n' '{"deployment_mode":"rio_client"}' >"$r/data/config/desktop-client.json"
app_binary=${1:?Pass the path to the debug desktop executable}
test -x "$app_binary"
export KIKI_SHELL_CONTROL="$r/control.json"
(cd rio; exec node -r ts-node/register ../scripts/apple-shell-probe/host.cjs "$r/control.json") >"$r/host.log" 2>&1 &
host=$!
web=
app=
cleanup() {
  for p in "$app" "$web" "$host"; do
    if [ -n "$p" ]; then kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true; fi
  done
}
trap cleanup EXIT
for ((i=0;i<60;i++)); do
  endpoint=$(jq -Rr 'fromjson? | select(.event=="ready") | .endpoint' "$r/host.log")
  [ -z "$endpoint" ] || break
  kill -0 "$host"
  sleep .25
done
test -n "$endpoint"
if lsof -nP -iTCP:1420 -sTCP:LISTEN >/dev/null; then exit 1; fi
node desktop/node_modules/vite/bin/vite.js desktop --config scripts/apple-shell-probe/probe-config.mts --host localhost --strictPort --port 1420 >"$r/web.log" 2>&1 &
web=$!
listening=false
for ((i=0;i<30;i++)); do
  if curl -fsS http://localhost:1420 >/dev/null 2>&1; then listening=true; break; fi
  kill -0 "$web"
  sleep .25
done
test "$listening" = true
KIKI_DATA_DIR="$r/data" KIKI_RIO_CLIENT_ENDPOINT="$endpoint" RUST_LOG=kiki_desktop=debug "$app_binary" >"$r/app.log" 2>&1 &
app=$!
printf '%s\n' "$app" >"$r/app-pid"
sleep 1
osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $app) to true" >"$r/focus.log" 2>&1 || true
for ((i=0;i<160;i++)); do
  if rg -q '"event":"pass"' "$r/web.log"; then
    jq -Ren --rawfile web "$r/web.log" --rawfile host "$r/host.log" '
      ($web | split("\n") | map(fromjson?)) as $events |
      ($events | map(select(.event == "hold_started")) | first.at) as $start |
      ($events | map(select(.event == "held")) | first.at) as $end |
      ($host | split("\n") | map(fromjson? | select(.event == "transcript_sent" and .kind == "burst"))) as $burst |
      ($burst | length) == 2 and all($burst[]; .at >= $start and .at <= $end)
    ' >/dev/null
    exit 0
  fi
  if rg -q '"event":"fail"' "$r/web.log"; then tail -12 "$r/web.log"; exit 1; fi
  kill -0 "$app"
  sleep .25
done
exit 1
