# Activity and Capability Platform Roadmap

> **Status:** Active
> **Affected areas:** Rio, native clients, Core integration, contracts and IPC

## Goal

Deliver a voice companion that supports General conversation, military/naval
Radio Training for the F-14 audience, and retained DCS integration through the
accepted Activity/Capability boundaries. Deliver Mac-local General first, local
Radio Training next, and remote iOS client access afterward.

## Why This Is A Roadmap Item

The outcome crosses session composition, domain behavior, native-client
contracts, presentation, and physical qualification. It requires multiple
reviewable changes; a generic plugin framework is not itself the user outcome.

## Current Status

The existing same-Mac native voice path has scoped qualification with simulated
Core. General now has separate Core-free Rio composition, authoritative native
mode reporting and client readiness, with reproducible actual-peer software
qualification and a separately observed real microphone and audible-playback
journey. Mac-local General and the first local Fallon Training drill are qualified.
The [Training release qualification](../specs/radio-training.md#release-qualification)
links the completed physical journey and implementation evidence. Remote iOS
access begins with joint minimal protocol design and implementation on one Mac;
iOS implementation and physical qualification are
next; native conversation UI improvements remain
separate follow-through in [#353](https://github.com/ryumiel/kiki/issues/353). The
[boundary decision](../adr/activity-capability-and-client-boundaries.md) is
accepted direction; it does not claim the target architecture already ships.

## Pilot-Visible Outcomes

- A Mac user can converse with Kiki without Core or DCS.
- An F-14-oriented learner can practice the first military/naval aviation radio
  exchanges locally without a running simulator.
- An iOS client can later use a Host's voice experience without hosting Rio,
  provider credentials, or capability execution.
- Existing DCS operation remains available throughout the transition.

## Technical Enablers

The first usable outcome is [General voice chat](../specs/general-voice-chat.md),
using the existing Mac client and Rio lifecycle. Its composition separation and
single-version mode reporting do not require Activity switching, a capability
registry, external-action tools, or remote transport.

Local Radio Training builds on General qualification. Its
[owning spec](../specs/radio-training.md) selects one approved exercise from
`fighter-radio-comm-training-docs` and defines content ownership, bounded
feedback, drill lifetime, and acceptance. The delivered drill uses the existing
voice path. Neither a generalized registry nor live
Activity switching is required for the first training delivery.

Remote iOS access then extends the local voice experience over a user-managed
LAN. The [remote-client scope](../specs/remote-client-voice-session.md) excludes
public-network hardening and product-managed VPN/Tailscale access. Users arrange
wider reachability themselves. Reuse the native-client v2 application protocol and implement the minimum
network binding/access behavior for the existing voice lifecycle; no device-management or remote-training
state platform is required. Client networking remains separate from remote DCS
execution and generalized remote capability hosting.

## Remote delivery sequence

1. Reuse the native-client v2 schema, codecs, fixtures, and lifecycle while
   implementing a network adapter and separate Mac client against Rio over
   loopback. Define network connection/access rules with that implementation. Keep the
   authoritative contract, IPC docs, codecs, and tests aligned as exchanges evolve.
2. Verify protocol failures and real Mac microphone/playback through that path,
   first for General and then one already-qualified Host-owned Training drill.
3. Implement the iOS client against the proven remote contract.
4. Qualify a physical Mac/iOS pair over LAN, including connection loss and
   explicit fresh-drill restart, before declaring remote delivery complete.

The [remote spec](../specs/remote-client-voice-session.md#qualification-boundaries)
owns the required evidence. The first coherent outcome is a working, verified
Mac remote voice path, not a separately completed design document. Resolve
architectural and access-policy choices before implementing the affected part;
a complete standalone wire specification is not an entry gate. Verification
stages are acceptance gates, not automatic issue boundaries. Split later work
only for an independently useful completion boundary or concrete delivery
constraint. Mac verification alone does not close the remote iOS delivery.

## Key Risks / Unknowns

- Native mode reporting uses one supported protocol version; mismatched peers
  must be updated together.
- Core-free General must retain DCS validation and unknown/no-replay regressions.
- Offline tests cannot establish physical Mac microphone/playback usability.
- Training changes must preserve the qualified interpretation, advisory grading,
  playback, and cancellation behavior; new scenarios need their own acceptance evidence.
- LAN connection setup, remote media/protocol design, and physical iOS
  qualification remain open; public-network hardening is excluded.

These remaining decisions govern remote access and follow-through; they do not
reopen completed local General or Training qualification.

## Dependencies

- [General voice behavior](../specs/general-voice-chat.md)
- [Native lifecycle](../specs/native-client-voice-session.md)
- [Activity/Capability decision](../adr/activity-capability-and-client-boundaries.md)
- [Remote-client deployment](../adr/remote-client-deployment.md)
- [Rio topology and transition](../arch/rio-boundary.md)
- [Native-client IPC](../ipc/native-client.md)
- [Contract authority registry](../../contracts/README.md)

## Exit Criteria

- General satisfies its owning spec, including a physical same-Mac journey with
  Core absent and preserved DCS regression behavior.
- Local military/naval Radio Training satisfies an accepted behavior spec and
  qualifies an explicit scenario without Core or DCS.
- The remote protocol passes Mac conformance and real-voice verification through
  its actual gateway before iOS implementation.
- Remote iOS client access satisfies its accepted contract and behavior spec,
  including physical General conversation, one Host-owned training drill, and
  fresh-drill recovery after connection loss; no training synchronization is required.
- General and Training cannot dispatch DCS actions; domain state remains with
  its owner. A capability registry is not required to prove that behavior.
- Owning architecture, specs, contracts, and module docs describe the delivered
  behavior and its limits.

## Non-Goals

- Dynamic plugin loading, a marketplace, or a public plugin SDK.
- Relocating DCS crates or the world model merely to demonstrate a boundary.
- Requiring remote DCS/capability execution before remote client access.
- Treating the earlier plugin RFC's full traits, renderer extensions, or typed
  raw-ingest relay as accepted requirements of this delivery.
- Changing Windows/DCS defaults or bundling CI/governance/release policy reform.

## Closeout Rule

Keep implementation truth in the linked owners. When these outcomes are
qualified, reduce this roadmap to remaining outcome-level work or retire it
through the repository workflow; issue status and evidence history stay in
GitHub rather than becoming a parallel tracker here.
