#!/bin/bash
set -e

# Restore writes .dcs-restore-safety beside the DCS root.
RUN_DIR=$(mktemp -d)
trap 'rm -rf -- "$RUN_DIR"' EXIT
DCS_ROOT="$RUN_DIR/DCS"
BACKUP_DIR="$RUN_DIR/backups"

echo "Setting up mock DCS at $DCS_ROOT"
mkdir -p "$DCS_ROOT/Scripts/UI/RadioCommandDialogPanel" "$BACKUP_DIR"
echo '{"version": "2.9.0", "branch": "test"}' > "$DCS_ROOT/autoupdate.cfg"
echo "original content" > "$DCS_ROOT/Scripts/test.lua"
echo "-- Original DCS file" > "$DCS_ROOT/Scripts/UI/RadioCommandDialogPanel/RadioCommandDialogsPanel.lua"

# Build the tool
cargo build -p kiki-tools --bin dcs-backup

DCS_BACKUP=("${CARGO_TARGET_DIR:-./target}/debug/dcs-backup"
    --dcs-root "$DCS_ROOT" --saved-games "$DCS_ROOT" --backup-dir "$BACKUP_DIR")

echo "1. Testing backup..."
"${DCS_BACKUP[@]}" backup --state original

echo "2. Testing list..."
"${DCS_BACKUP[@]}" list

echo "3. Testing status..."
"${DCS_BACKUP[@]}" status

echo "4. Simulating patch..."
echo "patched content" > "$DCS_ROOT/Scripts/test.lua"

echo "5. Testing restore..."
"${DCS_BACKUP[@]}" restore --version 2.9.0_test --state original --force

echo "6. Verifying restoration..."
CONTENT=$(cat "$DCS_ROOT/Scripts/test.lua")
if [ "$CONTENT" == "original content" ]; then
    echo "SUCCESS: Content restored correctly"
else
    echo "FAILURE: Content not restored. Got: $CONTENT"
    exit 1
fi

echo "7. Verifying safety backup..."
grep -Fx "patched content" "$RUN_DIR"/.dcs-restore-safety/pre-restore-*/test.lua

echo "All manual tests passed!"
