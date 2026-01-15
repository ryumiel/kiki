# Naval Aviation Voice Companion for DCS (VR)

*Project overview + starter architecture & planning brief (Draft — subject to change)*

> **Status:** Draft document to kick off an AI-agent-driven workflow for architecture and planning.
> **Important:** This is **not a concrete/locked plan**. Requirements, scope, and architecture **may change** during actual planning and implementation.

---

## 1) Purpose

Build a local-first companion that helps a VR pilot (starting with **F-14 Tomcat in DCS World**) by:

1. **Training naval aviation radio communication** (“Ready Room” mode).
2. **Providing contextual, real-time assistance in mission** (“In the Cockpit” mode): callouts, coaching, checklists, comm phrasing, and optional automation of DCS comm actions.
3. **Reducing VR friction via allowlisted system actions** (“System Mode”): e.g., reset seat position, toggle performance overlay.

---

## 2) Core concepts

### 2.1 Operating modes

* **Ready Room (Non-Gaming):** structured comm training, grading, drills, debrief logs.
* **In the Cockpit (Gaming):** DCS telemetry + cockpit + radio + briefing form a **Context Snapshot** that drives coaching/checklists/comms assist.
* **System Mode (Capability Layer):** allowlisted OS/app toggles/macros, usable in either mode.

### 2.2 Context Snapshot

A continuously-updated state representation (target ~10–30 Hz) that includes:

* kinematics/attitude (IAS/alt/AoA/etc.)
* aircraft config (gear/flaps/hook/DLC/etc.)
* radios (selected radio + freq/preset/mod if available)
* mission entities (carrier/tanker/AWACS callsigns if known)
* conversation state (STT confidence, pending confirmations)

This snapshot is the “single source of truth” for gating automation and showing “why” something happened.

### 2.3 Two-lane behavior model

* **Local lane (hard-realtime):** safety/latency-critical cues and deterministic checklists (must work even if AI/network fails).
* **AI lane (voice agent):** natural dialogue, intent recognition, comm phrasing, grading, tool-calling.

### 2.4 Allowlist-only automation

Automation is only allowed for **predefined intents/actions**:

* DCS comm automation: only known mappings (intent → comm-menu path / command).
* System Mode: only configured action IDs (no arbitrary shell execution).

---

## 3) Primary use-cases

### 3.1 Ready Room (training)

* **Teach + drill + grade** naval aviation comm patterns.
* Provide **corrected lines** as text (and voice), with scoring/rubrics.
* Keep a session log for later review.

Example:

* Scenario: CASE I recovery comms practice
* User speaks a line → app transcribes → grades → shows corrected “gold line” → stores results.

### 3.2 In the Cockpit (DCS VR)

* **Checklist initiation** (manual “Landing checks”) and optional auto-trigger (entering break / approach cues).
* **Coaching callouts** (on-speed AOA guidance, energy cues in BFM) with rate limiting.
* **Comms assist**:

  * User says: “Texaco, Sniper 3, approaching for refuel”
  * System resolves intent + checks prerequisites (radio/recipient available)
  * Executes DCS comm action if safe; otherwise displays “Blocked reason” + fix.

### 3.3 System Mode (VR QoL)

* Voice-trigger allowlisted actions:

  * “Reset seat position”
  * “Toggle performance overlay”
* Confirmation required per-action (configurable), plus global kill switch.

---

## 4) External references (implementation inspirations)

These are references and *not* mandates; they inform feasibility and design patterns.

### 4.1 DCS cockpit/telemetry data

* **DCS-BIOS**: Export.lua-based integration enabling external software/hardware to interact with clickable cockpits. ([GitHub][1])

### 4.2 DCS comms automation inspiration

* **VAICOM Community**: VoiceAttack-oriented comms workflow for DCS; useful as a behavioral reference for comm menu automation and VR usability patterns. ([GitHub][2])

### 4.3 Voice agent runtime with Grok (xAI) via LiveKit

* LiveKit’s **xAI plugin** supports Grok Voice Agent API via a `RealtimeModel` for low-latency two-way voice. ([LiveKit Docs][3])
* LiveKit Agents framework overview (Python/Node oriented) for building realtime AI apps. ([LiveKit Docs][4])

### 4.4 VR overlay direction (OpenXR)

* Overlay approaches and the `XR_EXTX_overlay` ecosystem are discussed in Khronos community threads; practical implementations exist (e.g., LunarG sample layer). ([Khronos Forums][5])

---

## 5) Requirements summary (what we’ve defined so far)

### 5.1 High-level requirements (v0.1–v0.2 consolidated)

* Two modes + System Mode capability layer.
* Voice I/O with subtitles and “low-confidence” fallback to text prompts.
* Context-driven checklists/callouts.
* Comms coaching + grading.
* DCS comm automation guarded by prerequisites + confidence threshold + explainability.
* Desktop UI for management + VR OpenXR overlay for glanceable info.
* Local-only degraded mode when AI is unavailable.

### 5.2 Standard blocked reasons

When automation is refused:

* `RADIO_NOT_SELECTED`, `FREQ_MISMATCH`, `RECIPIENT_NOT_AVAILABLE`,
* `LOW_CONFIDENCE`, `COOLDOWN_ACTIVE`, `KILL_SWITCH_ENABLED`,
* `INTENT_NOT_ALLOWLISTED`, `NOT_IMPLEMENTED`

### 5.3 Intent catalog (first 20)

* 12 comm intents (tanker/AWACS/ATC/carrier/wingman)
* 4 checklists (startup/takeoff/landing/refuel)
* 2 coaching intents (approach on-speed, BFM energy cues)
* 2 system intents (seat reset, perf overlay toggle)

### 5.4 v0.3 progress (spec sheets started)

We produced full “spec sheet” detail for:

* `COMMS.TANKER_REQUEST_REFUEL`
* `COMMS.BALL_CALL`
* `COMMS.MARSHAL_CHECKIN`

(Next: complete remaining comm intents + checklist scripts + phase detection rules.)

---

## 6) Draft architecture options

> **Note:** This section is intentionally “draft.” We’ll refine it once we choose concrete constraints (latency targets, API choices, VR overlay approach, and how much we automate in DCS).

### Option A — Recommended starter: **Rust Core + Agent Service**

**Rust local app** (authoritative product core):

* DCS ingest (DCS-BIOS / telemetry)
* Context Snapshot + local rules (hard-realtime)
* Desktop UI + VR overlay
* Tool execution (comm menu driver, macros, checklists)
* Logging & replay

**Agent service (Node/Python)**:

* LiveKit Agents + xAI `RealtimeModel` voice agent
* Intent recognition + comm phrasing + tool calls
* Sends tool requests back to Rust

Why this is attractive:

* Keeps latency-critical and system integration close to the sim (Rust).
* Uses LiveKit/xAI where it’s strongest: realtime voice and agent orchestration. ([LiveKit Docs][3])

### Option B — All-Rust with direct realtime protocol

* Rust implements the realtime voice protocol directly (no LiveKit Agents runtime).
* Pros: single runtime, tighter control.
* Cons: more custom work; less “agent framework” leverage.

### Common building blocks (both options)

* **Context Engine**: builds snapshot; detects phases; manages cooldowns and pending confirmations.
* **Rule Engine (local lane)**: triggers warnings, checklists, rate-limits callouts.
* **AI Orchestrator (AI lane)**: decides “say vs show vs tool-call”.
* **Tool Bridge**: executes allowlisted actions (DCS comm, radio, overlay, system macros).

---

## 7) Data flow (conceptual)

1. **DCS → Ingestors → Context Snapshot**
2. Local rules evaluate snapshot:

   * warnings / checklist triggers / simple coaching
3. Voice input (mic) → STT → intent candidates + confidence
4. AI lane refines intent + fills slots + chooses action:

   * speak coaching / show corrected comm / call tool
5. Tool bridge executes (or blocks) with standardized reason codes
6. Desktop + VR overlay show:

   * subtitles, checklist steps, comm card, warning banners
7. Everything is logged.

---

## 8) AI-agent workflow kickoff (how to use this document)

This doc is intended as the **seed** for an “AI Agent workflow” that iterates specs and produces implementation-ready artifacts.

### 8.1 Expected AI-agent deliverables (next iterations)

1. **Complete spec sheets** for all 12 comm intents

   * slots, gold lines (NATOPS-ish vs DCS-practical), rubric, gating, UX
2. **Checklist definitions** (startup/takeoff/landing/refuel)

   * step lists, triggers, voice commands, failure handling
3. **Phase detection rules** (minimum viable)

   * approach/groove/refuel/BFM detection using only available snapshot fields
4. **Tool contract** (Rust ↔ agent service)

   * message envelopes, tool schema, ack/error contract, reason codes
5. **Module boundaries** (Rust core)

   * ingest/context/rules/overlay/dcs/system/logging
6. **Test plan**

   * offline simulation of snapshots + scripted voice inputs + expected tool outcomes

### 8.2 Guardrails for the agent workflow

* Preserve **allowlist-only** execution for both DCS automation and System Mode.
* Prefer **local deterministic behavior** for anything time-critical or safety-like.
* Always provide **explainability**: “what I did / why / why blocked”.
* Keep VR UI minimal; avoid clutter and spam (rate limiting).

---

## 9) Risks & unknowns (explicitly acknowledged)

* **Telemetry completeness varies** per aircraft/module; radio state may be partially observable.
* **Comms automation reliability** depends on how we implement menu navigation/mapping (inspired by VAICOM patterns but not identical). ([GitHub][2])
* **VR overlay implementation** varies by runtime and extension support; may need a pragmatic approach (layer, companion overlay, or fallback to desktop HUD). ([Khronos Forums][5])
* **Latency**: network round-trip to cloud AI may be too slow for certain callouts → reinforces the local-lane design.
* **Scope creep**: plenty of “nice-to-have” features; we should keep a tight “v0.1 playable” bar.

---

## 10) What “success” looks like (initial milestone definition)

A minimal but real “it works” milestone:

* In VR, you get **subtitles + checklist widget + comm card** overlay.
* The system reads enough DCS state to:

  * run a landing checklist,
  * give basic on-speed approach coaching (rate-limited),
  * parse and handle **one comm automation** (e.g., tanker request) with proper gating and blocked reasons.
* System Mode can run **two allowlisted actions** with confirmations and kill switch.
* All events are logged and reviewable on the desktop UI.

---

## 11) Statement of flexibility

This document provides a solid starting point for architecture and planning, **but it is intentionally non-final**.
During planning/implementation we may:

* change intent sets and rubrics,
* alter overlay implementation approach,
* adjust the AI integration strategy,
* revise context fields and gating rules,
* tighten or expand system action allowlists.

---

[1]: https://github.com/DCS-Skunkworks/dcs-bios?utm_source=chatgpt.com "DCS-Skunkworks/dcs-bios: Data export tool for DCS."
[2]: https://github.com/Penecruz/VAICOM-Community?utm_source=chatgpt.com "Penecruz/VAICOM-Community: VAICOM for DCS World"
[3]: https://docs.livekit.io/agents/models/realtime/plugins/xai/?utm_source=chatgpt.com "xAI Grok Voice Agent API plugin"
[4]: https://docs.livekit.io/agents/integrations/xai/?utm_source=chatgpt.com "xAI and LiveKit"
[5]: https://community.khronos.org/t/overlay-app-with-openxr-and-cpp/110533?utm_source=chatgpt.com "Overlay app with OpenXR and Cpp"
