#!/bin/bash
set -e

# Setup temp directories
DCS_ROOT=$(mktemp -d)
BACKUP_DIR=$(mktemp -d)

echo "Setting up mock DCS at $DCS_ROOT"
mkdir -p "$DCS_ROOT/Scripts/UI/RadioCommandDialogPanel"
echo '{"version": "2.9.0", "branch": "test"}' > "$DCS_ROOT/autoupdate.cfg"
echo "original content" > "$DCS_ROOT/Scripts/test.lua"
echo "-- Original DCS file" > "$DCS_ROOT/Scripts/UI/RadioCommandDialogPanel/RadioCommandDialogsPanel.lua"

# Build the tool
cargo build -p jarvis-utils --bin dcs-backup

DCS_BACKUP="./target/debug/dcs-backup"

echo "1. Testing backup..."
$DCS_BACKUP --dcs-root "$DCS_ROOT" --saved-games "$DCS_ROOT" --backup-dir "$BACKUP_DIR" backup --state original

echo "2. Testing list..."
$DCS_BACKUP --backup-dir "$BACKUP_DIR" list

echo "3. Testing status..."
$DCS_BACKUP --dcs-root "$DCS_ROOT" --saved-games "$DCS_ROOT" status

echo "4. Simulating patch..."
echo "patched content" > "$DCS_ROOT/Scripts/test.lua"

echo "5. Testing restore..."
# We need to use 'yes' for the confirmation prompt unless we find a way to skip it (the tool doesn't have --force yet? wait, it does have --force in dcs_backup.rs but maybe not implemented in handle_restore?)
# Actually, handle_restore checks for 'force' argument.
$DCS_BACKUP --dcs-root "$DCS_ROOT" --saved-games "$DCS_ROOT" --backup-dir "$BACKUP_DIR" restore --version 2.9.0_test --state original --force

echo "6. Verifying restoration..."
CONTENT=$(cat "$DCS_ROOT/Scripts/test.lua")
if [ "$CONTENT" == "original content" ]; then
    echo "SUCCESS: Content restored correctly"
else
    echo "FAILURE: Content not restored. Got: $CONTENT"
    exit 1
fi

echo "7. Verifying safety backup..."
ls -d "$DCS_ROOT/../.dcs-restore-safety" > /dev/null

echo "All manual tests passed!"

# Cleanup
rm -rf "$DCS_ROOT"
rm -rf "$BACKUP_DIR"
# Also clean up the safety backup which was in /tmp/
rm -rf "/tmp/.dcs-restore-safety"
