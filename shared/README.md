# Shared Contracts & Data

Authoritative JSON schemas and static definitions for the Jarvis IPC protocol.

## Purpose
The `shared` module acts as the Single Source of Truth (SSoT) for cross-service 
communication. It ensures that the Rust Core and Node.js Agent agree on message 
structures, intents, and validation logic.

## Authoritative Contracts
The files in `contracts/` are the **primary source of truth**. 
Do not restate these fields in other documentation.

| File | Description |
|------|-------------|
| [blocked-reasons.json](../contracts/blocked-reasons.json) | Valid reasons for tool request blockage. |
| [checklists.json](../contracts/checklists.json) | Definitions for checklist steps and IDs. |
| [checklists.schema.json](../contracts/checklists.schema.json) | Schema for validating checklist definitions. |
| [intent-definition.schema.json](../contracts/intent-definition.schema.json) | Schema for `intent_definitions/*.json` catalog files. |
| [intent-ux.json](../contracts/intent-ux.json) | Agent UX metadata (triggers, slots, gold lines). |
| [intent-ux.schema.json](../contracts/intent-ux.schema.json) | Schema for validating intent UX metadata. |
| [intent-export-metadata.json](../contracts/intent-export-metadata.json) | Static export metadata for non-catalog families (currently `SYS.*`). |
| [overlay-payload.schema.json](../contracts/overlay-payload.schema.json) | Schema for UI updates (subtitles, cards, widgets). |
| [tool-contract.json](../contracts/tool-contract.json) | High-level summary of IPC request/response pairs. |
| [tool-request.schema.json](../contracts/tool-request.schema.json) | Schema for Agent-to-Core tool requests. |
| [tool-response.schema.json](../contracts/tool-response.schema.json) | Schema for Core-to-Agent execution responses. |

## Public API
- **Schemas**: `contracts/*.schema.json`
- **Static Data**: `contracts/*.json`

## Dependencies
This module has no external runtime dependencies. It is consumed by:
- **agent-service**: For runtime validation (AJV) and type generation.
- **naval-aviation-core**: For telemetry mapping and IPC request parsing.

## Quickstart
To validate that all implementations align with these contracts:

```bash
cd agent-service && npm run validate:contracts
```
