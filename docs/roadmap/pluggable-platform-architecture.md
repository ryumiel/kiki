# Activity and Capability Platform Roadmap

> **Status:** Complete
> **Affected areas:** Rio, native clients, Core integration, contracts and IPC

## Delivered outcome

The General → local Radio Training → foreground iOS LAN sequence is complete.
Clients share Rio session and wire authority; provider credentials, capabilities
and Training state remain on the Host. Existing DCS operation is retained.

The accepted exit criteria are covered by the owning behavior and qualification
artifacts:

- [General voice chat](../specs/general-voice-chat.md) owns Core-free conversation.
- [Radio Training](../specs/radio-training.md#release-qualification) owns the first
  qualified Fallon drill.
- [Remote client voice](../specs/remote-client-voice-session.md) owns LAN client
  behavior, failure handling and explicit fresh-drill recovery.
- [Remote client qualification](../ipc/remote-client.md#verification-and-qualification)
  records Mac protocol/voice and physical iOS evidence, including route recovery
  and the limits of the tested configuration.
- [Activity and Capability boundaries](../adr/activity-capability-and-client-boundaries.md)
  owns domain authorization; network connectivity grants no DCS authority.

## Remaining boundaries

No additional outcome is required to close this roadmap. Native conversation UI
improvements, remote DCS/capability transport, broader headset and sustained-use
qualification, public-network hardening and release distribution remain separate
work. A generalized plugin registry, marketplace, live Activity switching or
client-side Training synchronization is not implied by this delivery.

The [roadmap index](README.md#delivery-sequencing) owns subsequent sequencing.
Implementation details remain in code and its linked owners; issue status and
review evidence remain in GitHub.
