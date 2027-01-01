#!/bin/bash
# Ship plain lesson files. The operator owns the registered Secondary.
set -euo pipefail
rio=$(cd "$(dirname "$0")/.." && pwd)
dest=${1:?expected distribution directory}
stage=$(mktemp -d "$dest/.fallon-XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/fallon/lessons/intro" "$stage/fallon/assessment"
guides=(activity.yaml curriculum.md common.md instructor.md lessons/intro/guidance.md assessment/rubric.md)
for file in "${guides[@]}"; do
  cp "$rio/training/fallon/$file" "$stage/fallon/$file"
done
cp "$rio/../docs/specs/radio-training-fallon-departure.md" "$stage/fallon/lessons/intro/material.md"
if [[ -e "$dest/fallon-materials" || -L "$dest/fallon-materials" ]]; then
  for file in "${guides[@]}" lessons/intro/material.md; do
    if ! cmp -s "$stage/fallon/$file" "$dest/fallon-materials/$file"; then
      echo "Existing Fallon materials differ. Build into a fresh directory." >&2
      exit 1
    fi
  done
else
  mv "$stage/fallon" "$dest/fallon-materials"
fi
