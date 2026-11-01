#!/usr/bin/env bash
# Bash 3.2 + Git/Git LFS only. Callers supply a fresh private CI checkout and
# authorized source access. Cache metadata never establishes asset validity.
set -euo pipefail

fail() { printf 'LFS preparation: %s\n' "$*" >&2; exit 1; }
root=$(git rev-parse --show-toplevel)
cd "$root"
[[ ${GITHUB_ACTIONS:-} == true && -n ${GITHUB_WORKSPACE:-} ]] ||
  fail 'requires a fresh GitHub Actions workspace'
[[ $(cd "$GITHUB_WORKSPACE" && pwd -P) == "$(pwd -P)" ]] ||
  fail 'workspace does not match checkout'
[[ -d .git && ! -L .git ]] || fail 'requires a private checkout, not a shared Git worktree'
common=$(git rev-parse --git-common-dir)
[[ $(cd "$common" && pwd -P) == "$(cd .git && pwd -P)" ]] ||
  fail 'shared Git storage is not supported'
storage=$(git config --get lfs.storage || true)
[[ -z $storage ]] || fail 'custom LFS storage is not supported'
git diff-index --cached --quiet HEAD -- || fail 'index differs from committed HEAD'
head=$(git rev-parse HEAD)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT

# Even pointer comparison creates Git LFS temporary files. Keep every Git LFS
# invocation away from restored auxiliary paths such as tmp/incomplete/logs.
git_lfs() { git -c lfs.storage="$scratch/verification-lfs" "$@"; }

# Reject symlink parents as well as symlink leaves, including object-cache
# paths. Never follow a restored cache link or materialize outside the checkout.
regular_path() {
  local rest=$1 part prefix=.
  while [[ $rest == */* ]]; do
    part=${rest%%/*}
    rest=${rest#*/}
    prefix=$prefix/$part
    [[ ! -L $prefix && ( ! -e $prefix || -d $prefix ) ]] || return 1
  done
  [[ ! -L $prefix/$rest && ( ! -e $prefix/$rest || -f $prefix/$rest ) ]]
}

matches() {
  local file=$1 pointer=$2
  [[ -f $file && ! -L $file ]] || return 1
  # Pointer bytes are never accepted as hydrated payloads.
  if git_lfs lfs pointer --check --file="$file" >/dev/null 2>&1; then return 1; fi
  git_lfs lfs pointer --file="$file" --pointer="$pointer" >/dev/null 2>&1
}

paths=() pointers=() objects=() states=() staged=()
git ls-tree -rlz "$head" > "$scratch/tree"
: > "$scratch/expected-oids"
while IFS= read -r -d '' record; do
  header=${record%%$'\t'*}
  path=./${record#*$'\t'}
  read -r mode type blob size <<< "$header"
  # Git LFS recognizes pointer blobs of at most 1024 bytes. Compare the full
  # OID multiset below with Git LFS's committed-tree inventory as a backstop.
  [[ $type == blob && $size -le 1024 ]] || continue
  pointer=$scratch/pointer-${#paths[@]}
  git cat-file blob "$blob" > "$pointer"
  IFS= read -r first < "$pointer" || true
  [[ $first == 'version https://git-lfs.github.com/spec/v1' ]] || continue
  git_lfs lfs pointer --check --strict --file="$pointer" >/dev/null 2>&1 ||
    fail "noncanonical committed pointer: $path"
  [[ $mode == 100644 || $mode == 100755 ]] || fail "nonregular committed asset: $path"
  oid=
  while read -r key value _; do
    if [[ $key == oid ]]; then oid=${value#sha256:}; fi
  done < "$pointer"
  [[ $oid =~ ^[0-9a-f]{64}$ ]] || fail "unsupported committed pointer: $path"
  regular_path "$path" || fail "nonregular asset path: $path"
  object=.git/lfs/objects/${oid:0:2}/${oid:2:2}/$oid
  state=missing
  if [[ -e $path ]]; then
    if cmp -s "$path" "$pointer"; then state=pointer
    elif matches "$path" "$pointer"; then state=valid
    else fail "refusing to overwrite modified asset: $path"
    fi
  fi
  paths+=("$path") pointers+=("$pointer")
  objects+=("$object") states+=("$state")
  printf '%s\n' "$oid" >> "$scratch/expected-oids"
done < "$scratch/tree"
git_lfs -c lfs.fetchinclude= -c lfs.fetchexclude= lfs ls-files -l "$head" > "$scratch/lfs-list"
awk '{print $1}' "$scratch/lfs-list" | LC_ALL=C sort > "$scratch/list-oids"
LC_ALL=C sort "$scratch/expected-oids" > "$scratch/tree-oids"
cmp -s "$scratch/list-oids" "$scratch/tree-oids" || fail 'committed LFS inventory mismatch'

# Copy into our temporary directory, then hash those exact bytes. No worktree
# repair is published until all assets have verified staged or existing bytes.
stage_assets() {
  local i object
  local complete=true
  for ((i=0; i<${#paths[@]}; i++)); do
    staged[i]=false
    [[ ${states[$i]} != valid ]] || continue
    object=$object_root/${objects[$i]#.git/lfs/}
    if [[ $object_root != .git/lfs ]] || regular_path "$object"; then
      if [[ -f $object && ! -L $object ]] &&
       cp "$object" "$scratch/asset-$i" && matches "$scratch/asset-$i" "${pointers[$i]}"; then
        staged[i]=true
        continue
      fi
    fi
    complete=false
  done
  [[ $complete == true ]]
}

object_root=.git/lfs
if ! stage_assets; then
  # Seed an owned store with verified warm bytes. Normal source fetch then
  # downloads only missing objects, while same-size corrupt cached objects are
  # never seeded. No Git LFS operation touches restored auxiliary cache paths.
  object_root=$scratch/source-lfs
  for ((i=0; i<${#paths[@]}; i++)); do
    object=$object_root/${objects[$i]#.git/lfs/}
    if [[ ${states[$i]} == valid || ${staged[$i]} == true ]]; then
      if [[ ! -f $object ]]; then
        mkdir -p -- "$(dirname -- "$object")"
        if [[ ${states[$i]} == valid ]]; then cp "${paths[$i]}" "$object"
        else cp "$scratch/asset-$i" "$object"
        fi
        matches "$object" "${pointers[$i]}" || fail 'asset changed while seeding source store'
      fi
    fi
  done
  # One source hydration phase, no retry loop or cache deletion/fsck. Final
  # verification rather than fetch status decides whether bytes are usable.
  git -c lfs.storage="$object_root" -c lfs.fetchrecentalways=false lfs fetch --include= --exclude= origin "$head" ||
    printf 'LFS preparation: source hydration reported an error\n' >&2
  stage_assets || fail 'source could not supply verified asset bytes'
  # Keep ordinary cache reuse useful, but repairing its object bytes is best
  # effort. Only copy verified bytes to paths already established as regular.
  for ((i=0; i<${#paths[@]}; i++)); do
    [[ ${states[$i]} != valid ]] || continue
    object=${objects[$i]}
    if regular_path "$object"; then
      if ! (
        mkdir -p -- "$(dirname -- "$object")"
        cache_temp=$(mktemp "$object.XXXXXX")
        trap 'rm -f -- "$cache_temp"' EXIT
        cp "$scratch/asset-$i" "$cache_temp" && mv -f -- "$cache_temp" "$object"
      ); then
        printf 'LFS preparation: cache repair unavailable; verified source bytes retained\n' >&2
      fi
    fi
  done
fi

[[ $(git rev-parse HEAD) == "$head" ]] || fail 'checkout revision changed during preparation'
git diff-index --cached --quiet "$head" -- || fail 'index changed during preparation'
for ((i=0; i<${#paths[@]}; i++)); do
  path=${paths[$i]}
  regular_path "$path" || fail "asset path changed during preparation: $path"
  case ${states[$i]} in
    valid) matches "$path" "${pointers[$i]}" || fail "asset changed during preparation: $path" ;;
    pointer) cmp -s "$path" "${pointers[$i]}" || fail "asset changed during preparation: $path" ;;
    missing) [[ ! -e $path ]] || fail "asset appeared during preparation: $path" ;;
  esac
done
for ((i=0; i<${#paths[@]}; i++)); do
  [[ ${states[$i]} != valid ]] || continue
  path=${paths[$i]}
  mkdir -p -- "$(dirname -- "$path")"
  cp "$scratch/asset-$i" "$path"
done
for ((i=0; i<${#paths[@]}; i++)); do
  if ! regular_path "${paths[$i]}" || ! matches "${paths[$i]}" "${pointers[$i]}"; then
    fail "final materialization verification failed: ${paths[$i]}"
  fi
done
printf 'LFS preparation: verified %s committed assets at %s\n' "${#paths[@]}" "$head"
