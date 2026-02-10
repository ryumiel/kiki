# Context Knowledge Base

This directory contains AI-assisted deep dives and technical context documents for the Jarvis project.

## Topic Files

### [voice-grading.md](voice-grading.md)
Voice recognition for comm intents is graded on a 0–10 scale based on adherence to NATOPS or DCS-practical standards. Covers slot types (required, recommended, optional) and standard grading rubrics for voice intent evaluation.

### [vaicom-chunk-parsing.md](vaicom-chunk-parsing.md)
The system replaces the VAICOM Pro App by consuming state updates directly from the VAICOM Lua scripts via UDP. Documents port architecture (33491, 33492, 44111), state chunks (1-11), and type normalization quirks in the VAICOM protocol.

### [checklist-state-machine.md](checklist-state-machine.md)
Jarvis manages interactive checklists through a unified state machine integrated with DCS telemetry. Covers lifecycle states (Inactive, Active, Completed, Aborted), global commands, and telemetry gating for automatic step verification.
