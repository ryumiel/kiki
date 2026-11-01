#!/usr/bin/env bash
# Cache publication is optional and only follows verified trusted-main inputs.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${GITHUB_EVENT_NAME:-} == push && ${GITHUB_REF:-} == refs/heads/main ]] || exit 1
[[ ${GITHUB_SHA:-} =~ ^[0-9a-f]{40}$ && -n ${GITHUB_OUTPUT:-} ]] || exit 1
cd "$GITHUB_WORKSPACE"
[[ -d .git && ! -L .git && $(git rev-parse HEAD) == "$GITHUB_SHA" ]] || exit 1
git diff-index --cached --quiet HEAD --
for path in .git/lfs .git/lfs/objects; do [[ -d $path && ! -L $path ]] || exit 1; done
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
find .git/lfs/objects -print0 > "$scratch/entries"
count=0
while IFS= read -r -d '' path; do
  [[ ! -L $path ]] || exit 1
  if [[ -d $path ]]; then continue; fi
  [[ -f $path && $path =~ ^\.git/lfs/objects/([0-9a-f]{2})/([0-9a-f]{2})/([0-9a-f]{64})$ ]] || exit 1
  oid=${BASH_REMATCH[3]}
  [[ ${BASH_REMATCH[1]} == "${oid:0:2}" && ${BASH_REMATCH[2]} == "${oid:2:2}" ]] || exit 1
  git -c lfs.storage="$scratch/verification-lfs" lfs pointer --file="$path" > "$scratch/pointer"
  grep -qx "oid sha256:$oid" "$scratch/pointer"
  count=$((count + 1))
done < "$scratch/entries"
[[ $count -gt 0 ]] || exit 1
printf 'allowed=true\n' >> "$GITHUB_OUTPUT"
printf 'LFS cache save: verified %s objects on trusted main push\n' "$count"
