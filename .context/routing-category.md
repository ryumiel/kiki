# RoutingCategory Enum

The system uses `RoutingCategory` as the single source of truth for intent routing and validation.

## What It Is

`RoutingCategory` is a typed enum (replacing the legacy `CommIntentCategory` enum and stringly-typed `Option<String>` fields) that captures which recipient category an intent is routed to. It determines:

- Radio validation: which recipient types can execute this intent
- VAICOM integration: what reccat string to send to VAICOM
- Grammar generation: which recipient tokens are speakable in radio/ICS contexts
- Future phase gating: flight phase constraints per category

## Definition

Located in: `src/core/intents/catalog.rs`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RoutingCategory {
    Tanker,
    Awacs,
    Atc,
    Carrier,
    Wingman,
    Ground,
    Jester,
    Jtac,
}
```

## Variants and VAICOM Reccat Mapping

| Variant | VAICOM reccat | Notes |
|---------|---------------|-------|
| `Tanker` | `"Tanker"` | 1:1 mapping |
| `Awacs` | `"AWACS"` | 1:1 mapping |
| `Atc` | `"ATC"` | Shared with Carrier (airfield towers) |
| `Carrier` | `"ATC"` | Shared with Atc (carrier controllers: marshal, LSO, tower) |
| `Wingman` | `"Flight"` | 1:1 mapping (flight lead, wingman) |
| `Ground` | `"Crew"` | 1:1 mapping (ground crew, support) |
| `Jester` | (ICS-only) | No VAICOM reccat; cockpit AI on intercom |
| `Jtac` | `"JTAC"` | 1:1 mapping (joint terminal attack controller) |

**Note on Carrier→"ATC":** Carrier-specific controllers (marshal, LSO, tower) are grouped under the VAICOM `"ATC"` reccat alongside shore ATC. This is correct for the wire protocol. Discrimination between airfield ATC and carrier ATC is handled at validation time using recipient metadata (unit type, mission context).

## Where It Lives

- **Definition**: `src/core/intents/catalog.rs`
- **Intent entries**: `IntentEntry.routing_category` field (type `Option<RoutingCategory>`)
- **Intent definitions**: JSON files in `intent_definitions/` directory use the `category` field (normalized to `RoutingCategory` at runtime)

## Traits

### `Display`

Converts to human-readable lowercase: `"tanker"`, `"awacs"`, `"atc"`, `"carrier"`, `"wingman"`, `"ground"`, `"jester"`, `"jtac"`.

### `FromStr`

Parses from lowercase strings or case-insensitive. Used when loading intent definitions from JSON.

### `From<RoutingCategory> for RecipientClass`

Maps `RoutingCategory` to `RecipientClass` for grammar generation. **Important:** `RecipientClass` is a separate enum in `src/core/speech/mod.rs` that controls which recipient tokens appear in speech grammars. It is not a routing concern — it's purely for grammar generation.

```rust
impl From<RoutingCategory> for RecipientClass {
    fn from(cat: RoutingCategory) -> Self {
        match cat {
            RoutingCategory::Tanker => RecipientClass::Tanker,
            RoutingCategory::Awacs => RecipientClass::Awacs,
            RoutingCategory::Atc => RecipientClass::Atc,
            RoutingCategory::Carrier => RecipientClass::Carrier,
            RoutingCategory::Wingman => RecipientClass::Flight,
            RoutingCategory::Ground => RecipientClass::GroundCrew,
            RoutingCategory::Jester => RecipientClass::Jester,
            RoutingCategory::Jtac => RecipientClass::Jtac,
        }
    }
}
```

## Key Methods

### `vaicom_reccat()`

Returns the VAICOM recipient category string (`"Tanker"`, `"AWACS"`, `"ATC"`, `"Flight"`, `"Crew"`, `"JTAC"`, etc.). Used when sending tool requests to VAICOM.

```rust
pub fn vaicom_reccat(&self) -> &'static str {
    match self {
        RoutingCategory::Tanker => "Tanker",
        RoutingCategory::Awacs => "AWACS",
        RoutingCategory::Atc => "ATC",
        RoutingCategory::Carrier => "ATC",
        RoutingCategory::Wingman => "Flight",
        RoutingCategory::Ground => "Crew",
        RoutingCategory::Jtac => "JTAC",
        RoutingCategory::Jester => "Jester",  // ICS-only, no VAICOM reccat
    }
}
```

### `requires_ics()`

Returns `true` if the intent requires the ICS (intercom) system. Used by radio validation gates.

```rust
pub fn requires_ics(&self) -> bool {
    matches!(self, RoutingCategory::Ground | RoutingCategory::Jester)
}
```

### `is_compatible_with_reccat(reccat: &str)`

Checks whether this routing category is compatible with a given VAICOM recipient category string. Handles Carrier↔ATC sharing.

```rust
pub fn is_compatible_with_reccat(&self, reccat: &str) -> bool {
    let expected = self.vaicom_reccat();
    if expected == reccat {
        return true;
    }
    // Carrier and Atc both map to "ATC" reccat (shared category)
    matches!(self, RoutingCategory::Carrier | RoutingCategory::Atc) && reccat == "ATC"
}
```

**Design note:** No hardcoded compatibility exceptions. If future intents require special compatibility rules (e.g., phase-dependent), those must be implemented as data-driven constraints in the intent definitions or as explicit validation functions in the tool bridge.

## Relationship to RecipientClass

**Do not confuse `RoutingCategory` with `RecipientClass`.**

- **`RoutingCategory`** (in `src/core/intents/catalog.rs`): Determines which recipients can execute an intent. Used for radio validation, VAICOM routing, and intent gating.
- **`RecipientClass`** (in `src/core/speech/mod.rs`): Determines which recipient tokens appear in speech grammar. Pure grammar generation concern, unrelated to validation.

A single `RoutingCategory` may map to multiple `RecipientClass` variants (e.g., `RoutingCategory::Wingman` → `RecipientClass::Flight`), or vice versa. They serve different purposes.

## Migration from CommIntentCategory

The legacy `CommIntentCategory` enum in `src/core/comms/intents.rs` has been deleted. All references have been replaced with `RoutingCategory`:

- `CommIntentCategory::Tanker` → `RoutingCategory::Tanker`
- `CommIntentCategory::Awacs` → `RoutingCategory::Awacs`
- `CommIntentCategory::Atc` → `RoutingCategory::Atc`
- `CommIntentCategory::Carrier` → `RoutingCategory::Carrier`
- `CommIntentCategory::Wingman` → `RoutingCategory::Wingman`
- `CommIntentCategory::Ground` → `RoutingCategory::Ground`
- (New) `RoutingCategory::Jester`
- (New) `RoutingCategory::Jtac`

The old `Option<String>` routing_category fields on intents have been typed as `Option<RoutingCategory>`, providing compile-time safety.

## Intent Integration

Intent definitions in JSON (`intent_definitions/*.json`) use a `category` field:

```json
{
  "id": "COMMS.ATC_INBOUND",
  "description": "Request inbound vector from ATC",
  "category": "atc",
  "phrases": ["request inbound", "inbound"],
  ...
}
```

At runtime, the `IntentCatalog` normalizes the JSON `category` string to a typed `RoutingCategory`:

```rust
pub struct IntentEntry {
    pub id: String,
    pub description: String,
    pub routing_category: Option<RoutingCategory>,  // Typed!
    pub phrases: Vec<String>,
    ...
}
```

## Design Decision: No Hardcoded Exceptions

The `RoutingCategory` enum is intentionally **minimal and exhaustive**. There are no special cases or priority overrides baked into the enum itself. All routing logic is **data-driven**:

- **Validation rules** → Implemented in `src/core/tool_bridge.rs` with explicit functions
- **Compatibility constraints** → Implemented as runtime checks (e.g., `is_compatible_with_reccat()`)
- **Future phase gating** → Will be implemented as additional constraints in intent definitions or validation layer

This ensures the system remains maintainable and extensible without enum bloat.

## Pointers

- **Intent Catalog** (runtime loader): `src/core/intents/catalog.rs`
- **Intent Definitions** (JSON source files): `intent_definitions/` (8 files: atc, carrier, awacs, tanker, flight, crew, jtac, jester)
- **Intent Schema** (contract): `contracts/intent-definition.schema.json`
- **Tool Bridge** (validation logic): `src/core/tool_bridge.rs`
- **Speech Grammar** (grammar generation): `src/core/speech/grammar.rs` and `src/core/speech/mod.rs` (RecipientClass)
- **Design Document**: `docs/design/IntentRoutingAndRadioGating.md`
