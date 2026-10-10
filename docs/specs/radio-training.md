# Radio Training

**Status:** Accepted initial scope and content-reuse direction; detailed drill
selection, feedback behavior, and implementation slicing remain pending.

## Purpose and initial scope

Provide simple Mac-local military/naval radio practice for Kiki's F-14 audience,
without Core or DCS. Begin with a small approved exercise subset from the sibling
`fighter-radio-comm-training-docs` project, reorganized for Kiki use. Do not design
an unrelated curriculum or require its entire content-generation pipeline.

The first usable experience is a short voice drill using selected material,
a learner response, and concise feedback. The exact card/subset and completion
behavior are selected during content adaptation. Carrier operations are not a
prerequisite; existing shore-based material is eligible.

## Content ownership and reuse

The source project owns its original cards, source registry, and training prompt.
Kiki owns its runtime behavior and the explicit mapping from selected content to
that behavior. Reorganization must identify the source revision, chosen cards,
required readback elements, and applicable grading rules. Record where the
maintained content lives and how Kiki consumes a bounded version; do not make a
particular developer's sibling checkout a runtime dependency.

Approved/manual content is the starting point. Generated drafts and the exported
ChatGPT pack are not interchangeable with source authority. The source's full
feedback ladder, personal profiles, historical logs, and full-flight planning
are not automatically Kiki requirements.

The content adaptation issue owns selecting the repository-local data destination
and updating its module/navigation documentation. External procedure knowledge
belongs in `docs/knowledge/` when needed; Kiki behavior remains in this spec.
Source export/provenance rules travel with reused material.

## First-delivery boundaries

Use existing Rio/native voice behavior and a direct local training integration.
A general capability registry, live Activity switching, persistent learner
profiles, curriculum progression, dynamic scenario generation, and live weather
are not prerequisites. The accepted Activity/Capability architecture remains
longer-term direction; a framework is not an acceptance criterion for this drill.

Specify only the start, response, feedback/retry, and end behavior needed by the
selected exercise. Reuse its required items and checks before inventing a new
scoring system. Resolve unclear recognition and interrupted-drill behavior
explicitly, with the existing voice lifecycle as the baseline. The Host owns
all drill state and evaluation; clients do not replicate or synchronize it.
Client connection loss ends the voice operation and abandons the current drill.
Reconnection requires explicit Start and a fresh drill, with no automatic resume
or replay. This applies to local and later LAN clients. Retention beyond a drill,
persistent progress, and richer transitions require a later concrete need.

## Source evidence and next decisions

The private source repository `ryumiel/fighter-radio-comm-training-docs` was
inspected at revision `247d494500299ca61850fdc41416f2d6db559bf9`. Source access
requires repository permission; these are restricted provenance references,
not public links. Content adaptation must record any access gap and preserve
the approved source/export policy when selecting material for Kiki.

Paths below are relative to that source repository at the inspected revision:

- `sources/source_index.yaml`
  owns source classifications and export policies.
- `scenarios/custom/tower/knfl-tw-l2-0001.yaml`
  provides approved pilot-first/readback material with required items and checks.
  It is a candidate, not the selected first exercise or newly verified real-world
  procedure evidence.
- `sources/training_prompts/fighter_radio_training_agent_prompt.md`
  supplies reusable recipient/instructor and voice-feedback behavior; adapt only
  what the chosen exercise requires.

Content adaptation, bounded feedback requirements, and simple drill lifecycle
remain the design outputs needed before implementation issues. Those outputs
must add acceptance scenarios and verification expectations to this spec.
The [platform roadmap](../roadmap/pluggable-platform-architecture.md) owns delivery
order; the [boundary ADR](../adr/activity-capability-and-client-boundaries.md)
owns domain authorization; the
[provider decision](../adr/conversation-provider-and-core-simulation.md) owns
Host/client authority. Source inspection does not establish
Kiki implementation or physical qualification.
