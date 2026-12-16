#!/bin/bash
# Seed a new local Secondary. Never replace an operator's existing repository.
set -euo pipefail
rio=$(cd "$(dirname "$0")/.." && pwd)
dest=${1:?expected distribution directory}
stage=$(mktemp -d "$dest/.fallon-XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/fallon/lessons/intro" "$stage/fallon/assessment"
for file in curriculum.md common.md instructor.md lessons/intro/guidance.md assessment/rubric.md; do
  cp "$rio/training/fallon/$file" "$stage/fallon/$file"
done
cp "$rio/../docs/specs/radio-training-fallon-departure.md" "$stage/fallon/lessons/intro/material.md"
git -C "$stage/fallon" init -q -b main
git -C "$stage/fallon" add --force -- '*.md'
git -C "$stage/fallon" -c user.name=Kiki -c user.email=build@example.invalid \
  -c commit.gpgsign=false commit -qm 'Package the Fallon lesson'
if [[ -e "$dest/fallon" || -L "$dest/fallon" ]]; then
  echo "Keeping existing $dest/fallon" >&2
else
  mv "$stage/fallon" "$dest/"
fi
