# Agent-Friendly Documentation Standard (AFDS v1)

**Status:** Adopted (recommended baseline)  
**Applies to:** Any code repository where AI agents (and humans) must reliably find context, interfaces, and “how to run” instructions.  
**Goal:** Make documentation *agent-navigable*, *contract-first*, and *low-rot*.

---

## 1) Core principles (non‑negotiable)

1. **One canonical entry point for agents:** `AGENTS.md` at repo root.  
   - It must contain the “golden path” (end-to-end flow) and a minimal repo map.
2. **One source of truth for “where is X?”:** `MAP.md` at repo root.  
   - Optional `INDEX.json` is allowed **only** if generated from `MAP.md` (no drift).
3. **Contract‑first cross‑module interfaces:** authoritative schemas live in `shared/contracts/`.  
   - Human-readable IPC documentation in `/docs/ipc/` must **reference** contracts (no duplicated field lists).
4. **Breadcrumb docs per module:** every major module owns a predictable mini-doc set:
   - `<module>/README.md` (What/Why)
   - `<module>/architecture.md` (How/Design)
   - `<module>/tests/README.md` (How to run + scenarios) or equivalent
5. **Deep “tricky logic” is pull-on-demand:** keep focused topic pages under `/.context/` (one topic per file).

---

## 2) Required repository layout (baseline)

Your repo **must** have:

- `AGENTS.md` (root) — canonical agent entry point
- `MAP.md` (root) — canonical index (“question → best file”)
- `/docs/arch/` — architecture and design notes (system-level)
- `/docs/ipc/` — protocols, message sequences, and examples (references contracts)
- `/shared/contracts/` — schemas/contracts (authoritative)

Your repo **should** have (recommended):

- `/docs/specs/` — domain knowledge + feature specs (keeps arch docs clean)
- `/tests/e2e/` — end-to-end scenarios and/or scripts
- `/.context/` — focused deep dives for tricky logic, algorithms, and edge cases

**Compatibility note:**  
If a project already uses `PROJECT_CONTEXT.md`, keep it as a **thin alias** (e.g., “See `AGENTS.md`”) to avoid forking “context”.

---

## 3) Document responsibilities

### 3.1 `AGENTS.md` (root, canonical)

**Purpose:** Ensure agents (and new devs) can orient within minutes.

**Must include:**
- **Repo overview:** one paragraph describing what the repo does.
- **Golden Path:** the end-to-end flow (high-level steps + links).
- **How to run / test / debug:** the minimal commands and prerequisites.
- **Repo map:** top directories + what questions they answer.
- **Pointers:** link to `MAP.md` and the top 5–10 most-used docs.

**Must NOT become:**
- A dump of every detail. Keep it short and highly navigational.

**Suggested size:** 1–2 screens.

---

### 3.2 `MAP.md` (root, canonical index)

**Purpose:** “Where do I find *X*?” answered reliably.

**Format requirement:** a list mapping **common questions → single best file** (docs, code, tests).

**Rules:**
- If something moves, `MAP.md` must be updated in the **same PR**.
- `MAP.md` is the **canonical** index; other indices must point to it or be generated from it.

**Optional:** `INDEX.json` for tooling/agents, but it must be generated from `MAP.md`.

---

### 3.3 `/docs/ipc/` (protocols & integration)

**Purpose:** Make cross-module communication unambiguous.

**Must include:**
- Human-readable overview of the protocol(s)
- Links to the authoritative schemas in `shared/contracts/`
- **Examples:** real message payloads and **sequence** examples (request/response, event streams)

**Rule:**  
Do not duplicate contract field definitions in prose. Prose should explain intent, invariants, sequences, and examples.

---

### 3.4 `shared/contracts/` (authoritative schemas)

**Purpose:** Single source of truth for interfaces and cross-module contracts.

**Rules:**
- Contracts must be machine-readable (JSON Schema, OpenAPI, protobuf, etc.).
- `docs/ipc` must reference these contracts and provide examples, not re-describe fields.
- Changing a contract requires updating:
  - the schema file(s), and
  - relevant `/docs/ipc/` pages and examples

---

### 3.5 Module documentation (breadcrumb docs)

Each major module should include:

- `<module>/README.md`  
  - What it does, why it exists, public surface, primary entry points
- `<module>/architecture.md`  
  - Important design decisions, data flow, non-obvious constraints, diagrams (optional)
- `<module>/tests/README.md` (or equivalent)  
  - How to run tests, local deps, environment variables, scenario coverage notes

**Rule:** Keep module docs close to the module.

---

### 3.6 `/.context/` (optional deep dives)

**Purpose:** Fast “load only when needed” context for tricky areas.

**Rules:**
- One topic per file.
- Keep each file small and focused.
- Link to these from `AGENTS.md`, `MAP.md`, or module `architecture.md` when relevant.

---

## 4) Governance to prevent doc rot

### 4.1 No duplicate sources of truth
If something is authoritative, it must live in exactly one place:
- Interfaces → `shared/contracts/`
- “Where is X?” → `MAP.md`
- Agent entry point → `AGENTS.md`

### 4.2 PR checklist (required)
Every PR should answer these before merging:

- **Interface changed?**  
  - Update `shared/contracts/` schema(s)  
  - Update `/docs/ipc/` explanations and examples  
  - Update any e2e scenarios affected
- **Docs/code moved or new major path added?**  
  - Update `MAP.md`
- **New module added?**  
  - Add module breadcrumb docs (README + architecture + test notes)
- **New tricky logic introduced?**  
  - Add a focused `/.context/` note and link it from the relevant place

### 4.3 Soft size limits (recommended)
- `AGENTS.md`: 1–2 screens
- `.context/*`: one topic, small and focused

---

## 5) Standard templates (copy/paste)

### 5.1 `AGENTS.md` template
```md
# AGENTS

## What this repo is
<One-paragraph overview>

## Golden Path (end-to-end flow)
1. <Step> → link: <doc/code>
2. <Step> → link: <doc/code>
3. <Step> → link: <doc/code>

## How to run
- Prereqs:
- Setup:
- Run:
- Common env vars:

## How to test
- Unit:
- Integration:
- E2E:

## Where to find things (repo map)
- /docs/arch/ — system architecture, decisions
- /docs/ipc/ — protocol docs + examples
- /docs/specs/ — domain + feature specs (if present)
- /shared/contracts/ — authoritative schemas
- /tests/e2e/ — end-to-end scenarios (if present)
- /.context/ — deep dives (if present)

## Index
See MAP.md: <link>
Top docs:
- <link 1>
- <link 2>
...
```

### 5.2 `MAP.md` template
```md
# MAP

## Common questions → best file

- How do I run the project locally? → AGENTS.md
- What is the overall architecture? → docs/arch/overview.md
- Where are the interface contracts? → shared/contracts/
- How does module A talk to module B? → docs/ipc/<protocol>.md
- How do I run end-to-end tests? → tests/e2e/README.md
- Where is the <feature> spec? → docs/specs/<feature>.md
- Where is the tricky logic for <topic>? → .context/<topic>.md
```

### 5.3 IPC doc template (`/docs/ipc/<name>.md`)
```md
# <Protocol / Interface Name>

## Purpose
<What this protocol is for>

## Contract(s)
- shared/contracts/<schema-file>

## Message types (high-level)
- <Type A>: <intent>
- <Type B>: <intent>

## Sequences (examples)
### <Scenario 1>
1. <Producer> sends <Message Type>
2. <Consumer> responds with <Message Type>
Example payloads:
```json
{ "example": "payload" }
```

## Invariants & edge cases
- <Important constraint>
- <Backwards/forwards compatibility notes>
```

### 5.4 Module docs mini-template
**`<module>/README.md`**
```md
# <Module>

## Purpose
## Public API / entry points
## Dependencies
## Quickstart
```

**`<module>/architecture.md`**
```md
# <Module> Architecture

## Data flow
## Key decisions
## Non-obvious constraints
## Failure modes & observability
```

---

## 6) Adoption checklist (when applying AFDS to an existing repo)

1. Add `AGENTS.md` (root) using the template; keep it navigational.
2. Add `MAP.md` (root) and map the top ~20 questions.
3. Identify cross-module interfaces; move/define schemas under `shared/contracts/`.
4. Write `/docs/ipc/` pages that reference schemas and include sequences/examples.
5. Add breadcrumb docs to major modules.
6. Create `/.context/` notes only for truly tricky areas (and link them).
7. Add the PR checklist to CONTRIBUTING.md or your PR template.

---

## 7) Versioning

- AFDS versions should be updated only when:
  - required file set changes, or
  - governance rules change materially
- Minor edits (wording/examples) do not require version bump.
