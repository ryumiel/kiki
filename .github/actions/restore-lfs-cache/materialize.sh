#!/usr/bin/env bash
set +x
set -euo pipefail

lfs_read_token=${KIKI_LFS_TOKEN:-}
unset KIKI_LFS_TOKEN
export -n lfs_read_token

lfs() {
  git -c lfs.fetchinclude= -c lfs.fetchexclude= lfs "$@"
}

pull() {
  if [[ ! $lfs_read_token && ${GITHUB_ACTIONS:-} != true ]]; then
    lfs pull origin
    return
  fi

  local repo=https://github.com/ryumiel/kiki
  local endpoint="$repo.git/info/lfs"
  local origin
  origin=$(git remote get-url origin)
  if [[ ! $lfs_read_token || ( $origin != "$repo" && $origin != "$repo.git" ) ]]; then
    echo 'Git LFS authentication requires the Kiki HTTPS origin and a read token' >&2
    return 1
  fi

  # Git supplies the credential request on stdin. Only get for this repository
  # can read the token. Store and erase do nothing.
  local helper='!f() {
    [ "$1" = get ] || return 0
    protocol= host= path=
    while IFS= read -r line && [ -n "$line" ]; do
      case "$line" in
        protocol=*) protocol=${line#protocol=} ;;
        host=*) host=${line#host=} ;;
        path=*) path=${line#path=} ;;
      esac
    done
    case "$protocol|$host|$path" in
      "https|github.com|ryumiel/kiki"|"https|github.com|ryumiel/kiki.git"|\
      "https|github.com|ryumiel/kiki.git/info/lfs"|"https|github.com|ryumiel/kiki.git/info/lfs/"|\
      "https|github.com|ryumiel/kiki.git/info/lfs/objects/batch")
        printf "username=x-access-token\npassword=%s\n" "$KIKI_LFS_TOKEN"
        ;;
    esac
    }; f'
  KIKI_LFS_TOKEN="$lfs_read_token" \
    GIT_TERMINAL_PROMPT=0 GIT_ASKPASS= \
    GIT_TRACE=0 GIT_TRACE_CURL=0 GIT_CURL_VERBOSE=0 GIT_TRANSFER_TRACE=0 \
    GIT_TRACE2=0 GIT_TRACE2_EVENT=0 GIT_TRACE2_PERF=0 LFS_DEBUG_HTTP=0 \
    git -c lfs.fetchinclude= -c lfs.fetchexclude= \
      -c lfs.url="$endpoint" -c "lfs.$endpoint.access=basic" \
      -c credential.useHttpPath=true \
      -c credential.helper= -c "credential.helper=$helper" \
      lfs pull origin
}

git lfs install --local
if [[ "$LFS_CACHE_HIT" == true ]]; then
  lfs checkout
else
  pull
fi
# Native checkout can succeed with missing local objects. Inspect the batch
# before retrying and fail if the final checkout remains incomplete.
inventory=$(lfs ls-files --json HEAD)
if [[ "$LFS_CACHE_HIT" == true ]] && grep -Eq '^ *"(downloaded|checkout)" *: *false' <<< "$inventory"; then
  pull
  inventory=$(lfs ls-files --json HEAD)
fi
if grep -Eq '^ *"(downloaded|checkout)" *: *false' <<< "$inventory"; then
  echo 'Git LFS preparation left unavailable assets' >&2
  exit 1
fi
