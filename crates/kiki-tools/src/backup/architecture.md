# DCS Backup Module Architecture

## Data Flow

```
┌─────────────────────────────────────────────────────────┐
│                    CLI Binary                           │
│              (dcs-backup subcommands)                   │
└────────────┬────────────────────────────────────────────┘
             │
    ┌────────┴────────┐
    │                 │
    ▼                 ▼
┌─────────┐      ┌──────────────┐
│ WSL Path│      │ DCS Version  │
│ Trans.  │      │ Detection    │
└────┬────┘      └──────┬───────┘
     │                  │
     └─────────┬────────┘
               ▼
    ┌──────────────────────┐
    │ Backup Operations    │
    │ - detect_state()     │
    │ - backup_scripts()   │
    │ - restore_scripts()  │
    └──────────┬───────────┘
               │
               ▼
    ┌──────────────────────┐
    │ Metadata Management  │
    │ - save_metadata()    │
    │ - load_metadata()    │
    │ - list_backups()     │
    └──────────────────────┘
               │
               ▼
    ┌──────────────────────┐
    │ Filesystem           │
    │ .dcs-backups/        │
    │   {version}/         │
    │     {state}/         │
    │       Scripts/       │
    │       backup_meta.json│
    └──────────────────────┘
```

## Key Design Decisions

### 1. Backup Directory Structure

**Decision:** Use nested version/state directories  
**Rationale:** Allows multiple backups per DCS version (original + patched states)

```
.dcs-backups/
├── 2.9.10.63439_openbeta/
│   ├── original/
│   │   ├── Scripts/
│   │   └── backup_meta.json
│   └── patched/
│       ├── Scripts/
│       └── backup_meta.json
└── .lock
```

### 2. State Detection via File Signature

**Decision:** Detect VAICOM patching by searching for `base.vaicom` string  
**Rationale:**
- VAICOM Pro injects `base.vaicom` global into patched Lua files
- Reliable signature (not present in original DCS scripts)
- Fast detection (only need to check 1-2 files)

**Implementation:** `operations.rs:detect_backup_state()`

### 3. WSL Path Translation

**Decision:** Pure Rust translation without external commands  
**Rationale:**
- No dependency on `wslpath` binary
- Works in all WSL environments
- Handles custom mount points via `/etc/wsl.conf`

**Algorithm:**
```rust
// Windows → WSL: C:\foo → /mnt/c/foo
// 1. Extract drive letter
// 2. Convert to lowercase
// 3. Replace backslashes with forward slashes
// 4. Prepend mount root (default: /mnt/)
```

### 4. Metadata Format

**Decision:** JSON with serde serialization  
**Rationale:**
- Consistent with DCS `autoupdate.cfg` format
- Human-readable for debugging
- Easy to extend with additional fields
- No external dependencies beyond serde

**Schema:**
```json
{
  "version": "2.9.10.63439",
  "branch": "openbeta",
  "state": "original",
  "timestamp": "2026-02-07T12:34:56Z",
  "file_count": 487,
  "total_size_bytes": 2453678,
  "source_path": "C:\\Program Files\\Eagle Dynamics\\DCS World OpenBeta\\Scripts"
}
```

### 5. Safety Mechanisms

**Decision:** Multi-layered safety checks before restore  
**Implementation:**
1. **DCS Running Check:** Import `is_dcs_running()` from patcher module
2. **Metadata Validation:** Verify `backup_meta.json` exists and is valid
3. **Safety Backup:** Create timestamped backup of current state to `.dcs-restore-safety/`
4. **User Confirmation:** Interactive prompt (can be skipped with `--force`)

**Rationale:** Prevent data loss from accidental restores

### 6. Lockfile Mechanism

**Decision:** Use `.dcs-backups/.lock` file with RAII guard  
**Rationale:**
- Prevent concurrent backup operations (file corruption risk)
- Automatic cleanup via `Drop` trait
- Simple, no external dependencies

**Implementation:** `operations.rs:LockGuard`

## Non-Obvious Constraints

### 1. No Backup Pollution

**Constraint:** Skip `.lua.bak` files during backup  
**Reason:** VAICOM patcher creates `.lua.bak` backups; including them in backups creates nested backup pollution

### 2. No Nested Backups

**Constraint:** Detect if source is inside `.dcs-backups/` and reject  
**Reason:** Prevent accidental "backup of backup" scenarios

### 3. Path Storage as String

**Constraint:** Store `source_path` in metadata as `String`, not `PathBuf`  
**Reason:** Avoid platform-specific serialization issues (Windows `C:\` vs WSL `/mnt/c/`)

### 4. Timestamp Without Chrono

**Decision:** Use `SystemTime::now()` instead of chrono crate  
**Reason:** Keep dependency footprint minimal (chrono not needed elsewhere in jarvis-utils)

## Failure Modes & Observability

### Expected Failures

| Failure Mode | Detection | User-Facing Error |
|--------------|-----------|-------------------|
| DCS not found | `detect_dcs_installation()` returns None | "Could not auto-detect DCS installation" |
| DCS running during restore | `is_dcs_running()` returns true | "DCS is running. Close DCS before restoring" |
| Backup not found | `backup_path.exists()` is false | "Backup not found: {path}" |
| Corrupted metadata | `serde_json::from_str()` fails | "Invalid backup (missing or corrupted metadata)" |
| Insufficient disk space | `fs::copy()` returns IoError | "Failed to create backup: {error}" |
| Permission denied | `fs::create_dir_all()` fails | "Failed to create directory: {error}" |

### Observability

**Logging:** None (CLI tool prints directly to stdout/stderr)

**Exit Codes:**
- `0` - Success
- `1` - User error (invalid args, DCS running, backup not found)
- (panic) - Programmer error (should not occur in production)

**Verification Commands:**
```bash
# Check backup exists and is valid
dcs-backup list

# Check current DCS state
dcs-backup status

# Dry run to preview operations
dcs-backup backup --dry-run
```

## Future Considerations

### Potential Enhancements

1. **Compression:** Add `--compress` flag to create `.tar.gz` or `.zip` archives
2. **Incremental Backups:** Only backup changed files (requires tracking checksums)
3. **Backup Rotation:** Auto-delete old backups (configurable retention policy)
4. **Production Mode:** Different backup path for production vs development
5. **Diff/Compare:** Show differences between two backups
6. **Auto-Backup Integration:** Trigger backup before VAICOM patching

### Performance Notes

- **Backup Speed:** ~100 MB/s on SSD (I/O bound, not CPU bound)
- **Typical Backup Size:** 2-5 MB (DCS Scripts/ directory)
- **Typical File Count:** 400-600 files
- **Memory Usage:** ~10 MB (walkdir iterator, no buffering of file contents)

## Testing Strategy

### Unit Tests (30 tests)

- `wsl.rs`: Path translation logic (4 tests)
- `version.rs`: JSON parsing (4 tests)
- `operations.rs`: State detection, backup logic (4 tests)
- `metadata.rs`: Serialization roundtrip (3 tests)

### Integration Tests (3 tests)

- Full backup → list → restore workflow
- Error handling for missing DCS installation
- Error handling for invalid backup directory

### Manual Testing

See `scripts/test-dcs-backup.sh` for end-to-end manual verification script.

## Module Dependencies

```
backup/
├── mod.rs           - Public API exports
├── wsl.rs           - WSL path translation (no deps)
├── version.rs       - DCS version detection (uses serde_json)
├── operations.rs    - Core backup/restore (uses walkdir, imports patcher::is_dcs_running)
└── metadata.rs      - JSON metadata handling (uses serde, serde_json)
```

**Key Import:** `use jarvis_utils::patcher::operations::is_dcs_running`  
**Reason:** Reuse existing DCS process detection logic (no duplication)
