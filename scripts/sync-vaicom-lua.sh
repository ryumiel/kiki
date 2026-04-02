#!/usr/bin/env bash
# sync-vaicom-lua.sh — compare local VAICOM Lua files against upstream
#
# Usage:
#   scripts/sync-vaicom-lua.sh           # blobless clone + diff
#   scripts/sync-vaicom-lua.sh /path     # diff against a local clone

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
LOCAL_DIR="$REPO_ROOT/scripts/vaicom-lua"
UPSTREAM_REV="$(cat "$LOCAL_DIR/UPSTREAM_REV" | tr -d '[:space:]')"
UPSTREAM_URL="https://github.com/Penecruz/VAICOM-Community.git"

FILES=(
  Append.Core.Export.lua
  Append.Core.RadioCommandDialogsPanel.lua
  Append.Core.TabSheetBar.lua
  Append.Core.VAICOMPRO.export.lua
  Append.Core.common.lua
  Append.Core.gameMessages.lua
  Append.Core.speech.lua
  Orig.Core.gameMessages.lua
  Orig.Terrain.Siani.radio.lua
  Orig.Terrain.Kola.radio.lua
  EULA.txt
)

if [[ $# -ge 1 ]]; then
  UPSTREAM_DIR="$1/VAICOM/Resources/Files"
  echo "Comparing against local clone: $1"
else
  SYNC_TMP="$(mktemp -d)"
  trap 'rm -rf "$SYNC_TMP"' EXIT
  echo "Sparse-cloning upstream (blobless)..."
  git clone --filter=blob:none --no-checkout --depth=1 "$UPSTREAM_URL" "$SYNC_TMP/repo" 2>/dev/null
  cd "$SYNC_TMP/repo"
  git sparse-checkout set VAICOM/Resources/Files
  git checkout --quiet
  UPSTREAM_DIR="$SYNC_TMP/repo/VAICOM/Resources/Files"
  CURRENT_REV="$(git rev-parse HEAD)"
  echo "Upstream HEAD: $CURRENT_REV"
  echo "Local rev:     $UPSTREAM_REV"
  if [[ "$CURRENT_REV" == "$UPSTREAM_REV" ]]; then
    echo "Up to date."
  else
    echo "Upstream has new commits."
  fi
fi

echo ""
DIFFS=0
for f in "${FILES[@]}"; do
  if [[ ! -f "$UPSTREAM_DIR/$f" ]]; then
    echo "MISSING upstream: $f"
    DIFFS=$((DIFFS + 1))
    continue
  fi
  if ! diff -q "$LOCAL_DIR/$f" "$UPSTREAM_DIR/$f" >/dev/null 2>&1; then
    echo "CHANGED: $f"
    diff --unified=3 "$LOCAL_DIR/$f" "$UPSTREAM_DIR/$f" || true
    DIFFS=$((DIFFS + 1))
  fi
done

if [[ $DIFFS -eq 0 ]]; then
  echo "All files match upstream."
else
  echo ""
  echo "$DIFFS file(s) differ. Copy updated files and update UPSTREAM_REV."
fi
