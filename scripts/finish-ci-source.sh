#!/usr/bin/env bash
# End authenticated source preparation before checks execute in a private job.
set -euo pipefail
fail() { printf 'CI source cleanup: %s\n' "$*" >&2; exit 1; }
[[ ${GITHUB_ACTIONS:-} == true && -n ${GITHUB_WORKSPACE:-} && -n ${RUNNER_TEMP:-} ]] || fail 'missing Actions workspace'
cd "$GITHUB_WORKSPACE"
[[ -d .git && ! -L .git ]] || fail 'requires a private root checkout'
[[ $(cd "$(git rev-parse --show-toplevel)" && pwd -P) == "$(pwd -P)" ]] || fail 'workspace differs'
[[ -f .git/config && ! -L .git/config ]] || fail 'unsafe checkout config'
temp=$(cd "$RUNNER_TEMP" && pwd -P)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
configs=(.git/config)
git submodule foreach --quiet --recursive 'git rev-parse --absolute-git-dir' > "$scratch/submodules"
while IFS= read -r dir; do
  [[ -n $dir ]] || continue
  dir=${dir//\\//}
  dir=$(cd "$dir" && pwd -P)
  [[ $dir == "$(pwd -P)/.git/modules/"* && -f $dir/config && ! -L $dir/config ]] || fail 'unsafe submodule config'
  configs+=("$dir/config")
done < "$scratch/submodules"
files=() config_keys=() config_files=()
for config in "${configs[@]}"; do
  git config --no-includes --file "$config" --null --get-regexp '^(includeif\..*\.path|http\..*\.extraheader|credential\..*|core\.sshcommand)$' > "$scratch/entries" || [[ $? == 1 ]]
  while IFS= read -r -d '' entry; do
    key=${entry%%$'\n'*}
    value=${entry#*$'\n'}
    case $key in
      includeif.*.path)
        value=${value//\\//}
        [[ $value =~ /git-credentials-[0-9a-fA-F-]+\.config$ ]] || continue
        case $value in
          /github/runner_temp/*) file=$temp/${value##*/} ;;
          *) file=${value//\\//} ;;
        esac
        [[ $(cd "${file%/*}" && pwd -P) == "$temp" && ! -L $file && ( ! -e $file || -f $file ) ]] || fail 'credential file outside owned runner temp or nonregular'
        files+=("$file")
        ;;
    esac
    config_keys+=("$key") config_files+=("$config")
  done < "$scratch/entries"
done
for ((i=0; i<${#config_keys[@]}; i++)); do
  git config --file "${config_files[$i]}" --unset-all "${config_keys[$i]}" || [[ $? == 5 ]]
done
for ((i=0; i<${#files[@]}; i++)); do rm -f -- "${files[$i]}"; done
for config in "${configs[@]}"; do
  if git config --includes --file "$config" --get-regexp '^(http\..*\.extraheader|credential\..*|core\.sshcommand)$' >/dev/null; then
    fail 'source authentication remains configured'
  else
    status=$?
    [[ $status == 1 ]] || fail 'cannot verify credential removal'
  fi
done
printf 'CI source cleanup: checkout credentials removed\n'
