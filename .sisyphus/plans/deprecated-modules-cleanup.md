# Deprecated Modules Cleanup

## TL;DR

> **Quick Summary**: Remove deprecated desktop-overlay/ (Electron), scripts/dcs/deprecated/ (legacy Lua hooks), and associated docs/installer. Port 4 UI components + CSS to launcher/ first.
> 
> **Deliverables**:
> - 4 UI components ported to launcher/ (Subtitle, CommCard, Checklist, Warning)
> - overlay.css ported to launcher/
> - desktop-overlay/ directory deleted
> - scripts/dcs/deprecated/ directory deleted
> - scripts/install-dcs-scripts.ps1 deleted
> - Documentation updated (AGENTS.md, README.md, MAP.md, docs/getting-started.md)
> - docs/design/DesktopOverlay.md deleted
> 
> **Estimated Effort**: Medium
> **Parallel Execution**: YES - 2 waves
> **Critical Path**: Task 1 (port components) → Task 2 (delete desktop-overlay) → Tasks 3-6 (parallel cleanup)

---

## Context

### Original Request
Remove obsolete, deprecated modules' code and docs:
- `desktop-overlay/` is deprecated and obsolete, replaced by `launcher/`
- `scripts/dcs/deprecated/` contains deprecated Jarvis and JarvisHooks
- Core code depends on deprecated scripts (VAICOM Pro and DCS-BIOS are now used)

### Interview Summary
**Key Discussions**:
- `core/src/dcs_lua/` Rust module: KEEP (actively used by runtime.rs, jester, vaicom)
- Only the Lua CLIENT scripts are deprecated, not the Rust TCP server
- `scripts/install-dcs-scripts.ps1`: DELETE entirely
- UI components: Port to launcher/ BEFORE deleting desktop-overlay/
- Documentation: DELETE deprecated docs (not archive)

**Research Findings**:
- desktop-overlay uses Electron 28 + React 18; launcher uses Tauri 2.0 + React 19
- Components are pure React (portable), but window/IPC code is not
- CSS file at `desktop-overlay/src/styles/overlay.css` (238 lines) must also be ported
- launcher/ already has `src/components/overlay/Overlay.tsx` (different, simpler component)
- No tests to port (no test files found in desktop-overlay/)

### Metis Review
**Identified Gaps** (addressed):
- CSS must be ported alongside components: Added to Task 1
- React 18→19 type differences: Added build verification step
- CSS class name conflicts: Added check step before merging
- `scripts/dcs-sample/export.lua` references JarvisHook: Out of scope per user decision

---

## Work Objectives

### Core Objective
Remove all deprecated/obsolete code and documentation related to desktop-overlay, legacy DCS Lua hooks, and the installer script, after first porting essential UI components to the replacement launcher/ application.

### Concrete Deliverables
- `launcher/src/components/overlay/Subtitle.tsx`
- `launcher/src/components/overlay/CommCard.tsx`
- `launcher/src/components/overlay/Checklist.tsx`
- `launcher/src/components/overlay/Warning.tsx`
- `launcher/src/styles/overlay.css` (merged or new file)
- Deletion of `desktop-overlay/` (entire directory)
- Deletion of `scripts/dcs/deprecated/` (entire directory)
- Deletion of `scripts/install-dcs-scripts.ps1`
- Deletion of `docs/design/DesktopOverlay.md`
- Updated `AGENTS.md`, `README.md`, `MAP.md`, `docs/getting-started.md`

### Definition of Done
- [x] `npm run build` passes in launcher/ with no type errors
- [x] `desktop-overlay/` directory does not exist
- [x] `scripts/dcs/deprecated/` directory does not exist
- [x] `scripts/install-dcs-scripts.ps1` does not exist
- [x] `grep -r "desktop-overlay" README.md AGENTS.md MAP.md docs/getting-started.md` returns no matches
- [x] `grep -r "install-dcs-scripts" README.md AGENTS.md docs/` returns no matches

### Must Have
- All 4 UI components ported with identical functionality
- overlay.css styles ported (CSS class names preserved exactly)
- All deprecated directories/files deleted
- Documentation updated to reference launcher/ instead of desktop-overlay/

### Must NOT Have (Guardrails)
- DO NOT touch `core/src/dcs_lua/` (actively used by runtime)
- DO NOT modify `docs/archive/*` (historical record)
- DO NOT modify `.sisyphus/*` planning files
- DO NOT enhance or refactor components during port (copy verbatim)
- DO NOT restructure launcher/src/components/ (use existing `overlay/` folder)
- DO NOT touch `scripts/dcs-sample/` (out of scope)
- DO NOT create new abstractions or utilities during porting

---

## Verification Strategy

> **UNIVERSAL RULE: ZERO HUMAN INTERVENTION**
>
> ALL tasks in this plan MUST be verifiable WITHOUT any human action.

### Test Decision
- **Infrastructure exists**: YES (launcher has npm scripts)
- **Automated tests**: None (no tests to port, no new tests required)
- **Framework**: N/A for this cleanup task

### Agent-Executed QA Scenarios (MANDATORY — ALL tasks)

Every task includes verification via Bash commands (file existence checks, grep, build commands).

---

## Execution Strategy

### Parallel Execution Waves

```
Wave 1 (Sequential - Critical Path):
└── Task 1: Port UI components + CSS to launcher/

Wave 2 (After Task 1 - PARALLEL):
├── Task 2: Delete desktop-overlay/
├── Task 3: Delete scripts/dcs/deprecated/
├── Task 4: Delete scripts/install-dcs-scripts.ps1
├── Task 5: Update documentation
└── Task 6: Delete docs/design/DesktopOverlay.md

Critical Path: Task 1 → Task 2
Parallel Speedup: ~60% faster than fully sequential
```

### Dependency Matrix

| Task | Depends On | Blocks | Can Parallelize With |
|------|------------|--------|---------------------|
| 1 | None | 2, 5 | None (must complete first) |
| 2 | 1 | None | 3, 4, 5, 6 |
| 3 | None | None | 2, 4, 5, 6 |
| 4 | None | None | 2, 3, 5, 6 |
| 5 | 1 | None | 2, 3, 4, 6 |
| 6 | None | None | 2, 3, 4, 5 |

### Agent Dispatch Summary

| Wave | Tasks | Recommended Agents |
|------|-------|-------------------|
| 1 | 1 | delegate_task(category="visual-engineering", load_skills=["frontend-ui-ux"]) |
| 2 | 2-6 | dispatch 5 parallel quick tasks after Wave 1 completes |

---

## TODOs

- [x] 1. Port UI Components and CSS to launcher/

  **What to do**:
  - Copy `desktop-overlay/src/components/Subtitle.tsx` → `launcher/src/components/overlay/Subtitle.tsx`
  - Copy `desktop-overlay/src/components/CommCard.tsx` → `launcher/src/components/overlay/CommCard.tsx`
  - Copy `desktop-overlay/src/components/Checklist.tsx` → `launcher/src/components/overlay/Checklist.tsx`
  - Copy `desktop-overlay/src/components/Warning.tsx` → `launcher/src/components/overlay/Warning.tsx`
  - Copy `desktop-overlay/src/styles/overlay.css` → `launcher/src/styles/overlay.css`
  - Update import paths in copied components to match launcher/ structure
  - Check for CSS class conflicts with existing `launcher/src/components/overlay/Overlay.css`
  - Export new components from `launcher/src/components/overlay/index.ts`
  - Run `npm run build` to verify TypeScript compiles

  **Must NOT do**:
  - DO NOT refactor or improve component logic
  - DO NOT upgrade React patterns (keep React 18 patterns)
  - DO NOT rename CSS classes (Core depends on exact selectors)
  - DO NOT add new features or functionality

  **Recommended Agent Profile**:
  - **Category**: `visual-engineering`
    - Reason: Frontend component porting requires UI/styling expertise
  - **Skills**: [`frontend-ui-ux`]
    - `frontend-ui-ux`: Component structure understanding, CSS handling
  - **Skills Evaluated but Omitted**:
    - `playwright`: Not needed - no browser testing required for this port

  **Parallelization**:
  - **Can Run In Parallel**: NO
  - **Parallel Group**: Wave 1 (sequential prerequisite)
  - **Blocks**: Task 2 (delete desktop-overlay), Task 5 (doc updates reference new paths)
  - **Blocked By**: None (can start immediately)

  **References**:

  **Pattern References** (existing code to follow):
  - `launcher/src/components/overlay/Overlay.tsx:1-33` - Existing overlay component pattern in launcher
  - `launcher/src/components/overlay/index.ts` - Export pattern for overlay components

  **Source Files to Port**:
  - `desktop-overlay/src/components/Subtitle.tsx` - Subtitle component with fadeIn animation
  - `desktop-overlay/src/components/CommCard.tsx` - Comm card with status badges (executed/blocked)
  - `desktop-overlay/src/components/Checklist.tsx` - Checklist with current/next step markers
  - `desktop-overlay/src/components/Warning.tsx` - Warning banner with pulse animation
  - `desktop-overlay/src/styles/overlay.css:1-238` - All VR-optimized styles (238 lines)

  **CSS References** (potential conflicts to check):
  - `launcher/src/components/overlay/Overlay.css` - Check for `.overlay-*` class conflicts
  - `launcher/src/App.css` - Check for global style conflicts

  **Acceptance Criteria**:

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: All component files exist in launcher
    Tool: Bash
    Preconditions: None
    Steps:
      1. ls launcher/src/components/overlay/Subtitle.tsx
      2. ls launcher/src/components/overlay/CommCard.tsx
      3. ls launcher/src/components/overlay/Checklist.tsx
      4. ls launcher/src/components/overlay/Warning.tsx
      5. ls launcher/src/styles/overlay.css
    Expected Result: All 5 files exist (exit code 0 for each)
    Evidence: Command output captured

  Scenario: TypeScript build passes
    Tool: Bash
    Preconditions: npm dependencies installed
    Steps:
      1. cd launcher && npm install
      2. npm run build
      3. Check exit code
    Expected Result: Exit code 0, no type errors in output
    Evidence: Build output captured

  Scenario: Components are exported from index
    Tool: Bash (grep)
    Preconditions: Components copied
    Steps:
      1. grep -E "export.*Subtitle|export.*CommCard|export.*Checklist|export.*Warning" launcher/src/components/overlay/index.ts
    Expected Result: All 4 components found in exports
    Evidence: Grep output captured
  ```

  **Commit**: YES
  - Message: `feat(launcher): port overlay components from deprecated desktop-overlay`
  - Files: `launcher/src/components/overlay/*.tsx`, `launcher/src/styles/overlay.css`
  - Pre-commit: `cd launcher && npm run build`

---

- [x] 2. Delete desktop-overlay/ Directory

  **What to do**:
  - Remove entire `desktop-overlay/` directory
  - Verify deletion

  **Must NOT do**:
  - DO NOT delete before Task 1 is complete

  **Recommended Agent Profile**:
  - **Category**: `quick`
    - Reason: Simple file deletion operation
  - **Skills**: [`git-master`]
    - `git-master`: Proper git rm for tracked files

  **Parallelization**:
  - **Can Run In Parallel**: YES (after Task 1)
  - **Parallel Group**: Wave 2 (with Tasks 3, 4, 5, 6)
  - **Blocks**: None
  - **Blocked By**: Task 1

  **References**:

  **Files to Delete**:
  - `desktop-overlay/` - Entire directory (12+ files including electron/, src/, configs)

  **Acceptance Criteria**:

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: desktop-overlay directory is deleted
    Tool: Bash
    Preconditions: Task 1 complete
    Steps:
      1. rm -rf desktop-overlay/
      2. test ! -d desktop-overlay && echo "PASS" || echo "FAIL"
    Expected Result: Output is "PASS"
    Evidence: Command output captured
  ```

  **Commit**: YES (group with Task 3, 4, 6)
  - Message: `chore: remove deprecated desktop-overlay, scripts, and docs`
  - Files: `desktop-overlay/`
  - Pre-commit: None

---

- [x] 3. Delete scripts/dcs/deprecated/ Directory

  **What to do**:
  - Remove entire `scripts/dcs/deprecated/` directory
  - Verify deletion

  **Must NOT do**:
  - DO NOT touch `scripts/dcs-sample/` (out of scope)

  **Recommended Agent Profile**:
  - **Category**: `quick`
    - Reason: Simple file deletion operation
  - **Skills**: [`git-master`]

  **Parallelization**:
  - **Can Run In Parallel**: YES
  - **Parallel Group**: Wave 2 (with Tasks 2, 4, 5, 6)
  - **Blocks**: None
  - **Blocked By**: None

  **References**:

  **Files to Delete**:
  - `scripts/dcs/deprecated/JarvisHook.lua` - Legacy GameGUI hook
  - `scripts/dcs/deprecated/Jarvis/Jarvis.lua` - Legacy Export module
  - `scripts/dcs/deprecated/Jarvis/README.md` - Legacy installation instructions

  **Acceptance Criteria**:

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: deprecated scripts directory is deleted
    Tool: Bash
    Preconditions: None
    Steps:
      1. rm -rf scripts/dcs/deprecated/
      2. test ! -d scripts/dcs/deprecated && echo "PASS" || echo "FAIL"
    Expected Result: Output is "PASS"
    Evidence: Command output captured
  ```

  **Commit**: YES (group with Task 2, 4, 6)
  - Message: `chore: remove deprecated desktop-overlay, scripts, and docs`
  - Files: `scripts/dcs/deprecated/`
  - Pre-commit: None

---

- [x] 4. Delete scripts/install-dcs-scripts.ps1

  **What to do**:
  - Remove `scripts/install-dcs-scripts.ps1` file
  - Verify deletion

  **Must NOT do**:
  - DO NOT touch other scripts in `scripts/` directory

  **Recommended Agent Profile**:
  - **Category**: `quick`
    - Reason: Single file deletion
  - **Skills**: [`git-master`]

  **Parallelization**:
  - **Can Run In Parallel**: YES
  - **Parallel Group**: Wave 2 (with Tasks 2, 3, 5, 6)
  - **Blocks**: None
  - **Blocked By**: None

  **References**:

  **Files to Delete**:
  - `scripts/install-dcs-scripts.ps1` - Installer that copies deprecated JarvisHook.lua

  **Acceptance Criteria**:

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: installer script is deleted
    Tool: Bash
    Preconditions: None
    Steps:
      1. rm -f scripts/install-dcs-scripts.ps1
      2. test ! -f scripts/install-dcs-scripts.ps1 && echo "PASS" || echo "FAIL"
    Expected Result: Output is "PASS"
    Evidence: Command output captured
  ```

  **Commit**: YES (group with Task 2, 3, 6)
  - Message: `chore: remove deprecated desktop-overlay, scripts, and docs`
  - Files: `scripts/install-dcs-scripts.ps1`
  - Pre-commit: None

---

- [x] 5. Update Documentation

  **What to do**:
  - Update `AGENTS.md`: Remove desktop-overlay from run instructions, remove legacy hook references
  - Update `README.md`: Change Quick Start to use launcher instead of desktop-overlay
  - Update `MAP.md`: Remove desktop-overlay entry from index
  - Update `docs/getting-started.md`: Update setup steps to reference launcher

  **Must NOT do**:
  - DO NOT modify `docs/archive/*` (historical record)
  - DO NOT modify `.sisyphus/*` planning files
  - DO NOT modify `docs/vaicom/*` (legacy hook mentioned as context only)

  **Recommended Agent Profile**:
  - **Category**: `writing`
    - Reason: Documentation updates require careful prose editing
  - **Skills**: []
    - No special skills needed for markdown editing

  **Parallelization**:
  - **Can Run In Parallel**: YES (after Task 1)
  - **Parallel Group**: Wave 2 (with Tasks 2, 3, 4, 6)
  - **Blocks**: None
  - **Blocked By**: Task 1 (needs to know new component paths)

  **References**:

  **Files to Update**:
  - `AGENTS.md:~line 20-30` - Run instructions mention desktop-overlay and electron:dev
  - `AGENTS.md:~line 60-70` - Legacy DCS Hook section mentions JarvisHook.lua
  - `README.md:~line 15-25` - Quick Start "Terminal 3: Desktop Overlay" section
  - `MAP.md` - Index entry for desktop-overlay directory
  - `docs/getting-started.md` - Setup instructions reference desktop-overlay

  **Pattern References**:
  - `launcher/README.md` - Shows correct run commands for launcher (`npm run tauri dev`)

  **Update Patterns**:
  - Replace `cd desktop-overlay && npm install && npm run electron:dev` with `cd launcher && npm install && npm run tauri dev`
  - Replace `desktop-overlay/` references with `launcher/`
  - Remove "Legacy DCS Hook" section from AGENTS.md (entire section)
  - Remove `scripts/dcs/deprecated/` from repo map

  **Acceptance Criteria**:

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: No orphaned desktop-overlay references in key docs
    Tool: Bash (grep)
    Preconditions: Updates complete
    Steps:
      1. grep -r "desktop-overlay" README.md AGENTS.md MAP.md docs/getting-started.md
    Expected Result: No matches (exit code 1)
    Evidence: Grep output (should be empty)

  Scenario: No orphaned install-dcs-scripts references
    Tool: Bash (grep)
    Preconditions: Updates complete
    Steps:
      1. grep -r "install-dcs-scripts" README.md AGENTS.md docs/
    Expected Result: No matches (exit code 1)
    Evidence: Grep output (should be empty)

  Scenario: Quick Start references launcher
    Tool: Bash (grep)
    Preconditions: README.md updated
    Steps:
      1. grep -E "cd launcher|npm run tauri" README.md
    Expected Result: Matches found (exit code 0)
    Evidence: Grep output showing launcher commands
  ```

  **Commit**: YES
  - Message: `docs: update references from deprecated desktop-overlay to launcher`
  - Files: `AGENTS.md`, `README.md`, `MAP.md`, `docs/getting-started.md`
  - Pre-commit: None

---

- [x] 6. Delete docs/design/DesktopOverlay.md

  **What to do**:
  - Remove `docs/design/DesktopOverlay.md` file
  - Verify deletion

  **Must NOT do**:
  - DO NOT delete other design docs

  **Recommended Agent Profile**:
  - **Category**: `quick`
    - Reason: Single file deletion
  - **Skills**: [`git-master`]

  **Parallelization**:
  - **Can Run In Parallel**: YES
  - **Parallel Group**: Wave 2 (with Tasks 2, 3, 4, 5)
  - **Blocks**: None
  - **Blocked By**: None

  **References**:

  **Files to Delete**:
  - `docs/design/DesktopOverlay.md` - Deprecated Electron overlay design doc

  **Acceptance Criteria**:

  **Agent-Executed QA Scenarios:**

  ```
  Scenario: design doc is deleted
    Tool: Bash
    Preconditions: None
    Steps:
      1. rm -f docs/design/DesktopOverlay.md
      2. test ! -f docs/design/DesktopOverlay.md && echo "PASS" || echo "FAIL"
    Expected Result: Output is "PASS"
    Evidence: Command output captured
  ```

  **Commit**: YES (group with Task 2, 3, 4)
  - Message: `chore: remove deprecated desktop-overlay, scripts, and docs`
  - Files: `docs/design/DesktopOverlay.md`
  - Pre-commit: None

---

## Commit Strategy

| After Task | Message | Files | Verification |
|------------|---------|-------|--------------|
| 1 | `feat(launcher): port overlay components from deprecated desktop-overlay` | launcher/src/components/overlay/*.tsx, launcher/src/styles/overlay.css | npm run build |
| 2, 3, 4, 6 | `chore: remove deprecated desktop-overlay, scripts, and docs` | desktop-overlay/, scripts/dcs/deprecated/, scripts/install-dcs-scripts.ps1, docs/design/DesktopOverlay.md | test ! -d checks |
| 5 | `docs: update references from deprecated desktop-overlay to launcher` | AGENTS.md, README.md, MAP.md, docs/getting-started.md | grep -r verification |

---

## Success Criteria

### Verification Commands
```bash
# Verify launcher build passes
cd launcher && npm run build  # Expected: Exit code 0

# Verify deprecated directories deleted
test ! -d desktop-overlay && echo "PASS"  # Expected: PASS
test ! -d scripts/dcs/deprecated && echo "PASS"  # Expected: PASS
test ! -f scripts/install-dcs-scripts.ps1 && echo "PASS"  # Expected: PASS
test ! -f docs/design/DesktopOverlay.md && echo "PASS"  # Expected: PASS

# Verify no orphaned references
grep -r "desktop-overlay" README.md AGENTS.md MAP.md docs/getting-started.md  # Expected: No matches (exit 1)
grep -r "install-dcs-scripts" README.md AGENTS.md docs/  # Expected: No matches (exit 1)

# Verify new components exist
ls launcher/src/components/overlay/Subtitle.tsx  # Expected: File exists
ls launcher/src/components/overlay/CommCard.tsx  # Expected: File exists
ls launcher/src/components/overlay/Checklist.tsx  # Expected: File exists
ls launcher/src/components/overlay/Warning.tsx  # Expected: File exists
ls launcher/src/styles/overlay.css  # Expected: File exists
```

### Final Checklist
- [x] All 4 UI components ported to launcher/
- [x] overlay.css ported with all 238 lines
- [x] launcher/ builds without errors
- [x] desktop-overlay/ deleted
- [x] scripts/dcs/deprecated/ deleted
- [x] scripts/install-dcs-scripts.ps1 deleted
- [x] docs/design/DesktopOverlay.md deleted
- [x] AGENTS.md updated (no desktop-overlay, no JarvisHook)
- [x] README.md updated (Quick Start uses launcher)
- [x] MAP.md updated (no desktop-overlay entry)
- [x] docs/getting-started.md updated (references launcher)
- [x] All "Must NOT Have" guardrails respected
