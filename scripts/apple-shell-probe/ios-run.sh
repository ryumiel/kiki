#!/bin/bash
set -euo pipefail
sid=${1:?Pass the ID of the booted owned Simulator}
r=$(mktemp -d "${TMPDIR:-/tmp}/kiki-ios-shell.XXXXXX")
printf 'Qualification logs: %s\n' "$r"
(cd rio; exec node -r ts-node/register ../scripts/apple-shell-probe/host.cjs) >"$r/host.log" 2>&1 &
host=$!
app_started=false
settings_started=false
cleanup() {
  if "$app_started"; then xcrun simctl terminate "$sid" com.kiki.desktop >/dev/null 2>&1 || true; fi
  if "$settings_started"; then xcrun simctl terminate "$sid" com.apple.Preferences >/dev/null 2>&1 || true; fi
  kill -TERM "$host" 2>/dev/null || true
  wait "$host" 2>/dev/null || true
}
trap cleanup EXIT
for ((i=0;i<60;i++)); do
  endpoint=$(jq -Rr 'fromjson?|select(.event=="ready")|.endpoint' "$r/host.log")
  [ -z "$endpoint" ] || break
  kill -0 "$host"
  sleep .25
done
[[ "$endpoint" =~ ^tcp://127\.0\.0\.1:[0-9]+$ ]]
xcrun simctl launch "$sid" com.kiki.desktop >"$r/launch.log"
app_started=true
sleep 3
pid=$(awk '{print $2}' "$r/launch.log")
xcrun simctl launch "$sid" com.apple.Preferences >"$r/initial-background.log"
settings_started=true
sleep 3
xcrun simctl launch "$sid" com.kiki.desktop >"$r/initial-resume.log"
test "$(awk '{print $2}' "$r/initial-resume.log")" = "$pid"
sleep 3
eval_webview() {
  python3 scripts/apple-shell-probe/ios-eval.py "$r" "$pid" "$1" "$2"
}
eval_webview connect "(()=>{const input=document.querySelector('#rio-endpoint');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(input,'$endpoint');input.dispatchEvent(new Event('input',{bubbles:true}));setTimeout(()=>input.form.requestSubmit(),0);})();true"
rg -q '"type":"hello"' "$r/host.log"
eval_webview start "(()=>{const button=[...document.querySelectorAll('ion-button')].find(e=>e.textContent.trim()==='Start');if(button&&!button.disabled)button.click();})();true"
probe="(()=>{const owner=Object.getOwnPropertyDescriptor(window,'__KIKI_NATIVE_STATE_DOCUMENT_ID__').get.owner;const s=owner.projection.getState().envelope?.snapshot;document.title=JSON.stringify({visible:document.visibilityState,status:document.querySelector('.client-status')?.textContent,ready:s?.service_ready,active:s?.operation_active,ptt:s?.ptt_pressed});})();true"
eval_webview before "$probe"
jq -e '.visible == "visible" and .ready == true and .active == true and .ptt == false' "$r/before-title.txt"
cp "$r/host.log" "$r/before-host.log"
xcrun simctl launch "$sid" com.apple.Preferences >"$r/background.log"
sleep 3
xcrun simctl launch "$sid" com.kiki.desktop >"$r/resume.log"
test "$(awk '{print $2}' "$r/resume.log")" = "$pid"
sleep 3
eval_webview after "$probe"
jq -e '.visible == "visible" and .ready == false and .active == false and .ptt == false' "$r/after-title.txt"
cp "$r/host.log" "$r/after-host.log"
counts() {
  jq -Rsc '[
    split("\n")[] | fromjson? |
    if .event == "connection" then "connection"
    elif .event == "command" then .type
    else empty end
  ] as $events | ["connection", "hello", "start", "ptt_press", "ptt_release"] |
    map(. as $type | [$events[] | select(. == $type)] | length)' "$1"
}
test "$(counts "$r/before-host.log")" = '[1,1,1,0,0]'
test "$(counts "$r/after-host.log")" = '[1,1,1,0,0]'
printf 'Same PID %s; command counts unchanged (TCP connection, hello, Start, PTT press, PTT release).\n' "$pid"
