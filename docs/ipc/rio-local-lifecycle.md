# Rio local lifecycle

The managed deterministic Rio process owns the voice listener and a separate
management listener for the same OS account. A foreground launch and a
detached launch use the same startup reservation and the service holds a
separate lifetime lease.
Only the lease owner publishes readiness. A compatible launcher can reuse the
verified bound address. A voice port collision does not establish readiness.
A disconnect retires the attachment and leaves Rio running.

The [local lifecycle schema](../../contracts/rio-local-lifecycle.schema.json)
defines the messages and their direction. Start and reuse run through native
launch and discovery. The management channel exchanges one UTF-8 JSON object
per LF-terminated frame, with a 64 KiB cap including LF. Reads, writes,
discovery waits and idle control connections are bounded.

## Transport and authority

On Windows, Rio publishes a local named pipe with a protected same-user DACL
and remote-client rejection. The native adapter checks the OS account
and observes the original process through a retained handle.

On macOS, Rio uses an owner-only Unix stream socket in a checked local
directory. The endpoints check peer UID. The host opens an exit watch against
the kernel-reported peer before making a fresh status request on that same
connection. A pathname left behind by an unverified process blocks startup.
The product never takes over an unknown endpoint.

A version mismatch, inaccessible namespace or unverified peer prevents
management. Voice admission and pairing cannot authorize Stop.

## Stop sequence

1. Open the verified local connection and establish observation of its owner.
2. Request status on that connection. Display the current roster and explain
   that stopping Rio ends the conversation for everyone.
3. After confirmation, send Stop on that same connection with the observed
   instance and roster revision. If either changes, the request has no
   shutdown effect.
4. Wait for Rio's retirement receipt, connection closure and successful exit of the
   observed process. A sent Stop with incomplete evidence is unconfirmed.
   Start a new preview for a later explicit request.

Admitting Stop fences new voice attachments and withdraws readiness. Rio
retires active voice work and the other management connections before the
receipt. On macOS the verified socket pathname is also unlinked before the
receipt. On Windows the already-connected requesting instance retains the
pipe name until it closes. A clean subsequent start can acquire the first pipe
instance. An admitted Stop continues when its requester disconnects.

## Current application scope

The standalone roster lists admitted, unpaired voice attachments. It can
represent an empty roster or a single attachment on this base. The existing
voice path is still loopback-only. The migrated Frontend and Integration
entry points, paired roster and LAN attach and detach require the
[shared-service delivery sequence](../roadmap/kiki-rio.md).

See the [standalone run guide](../../kiki-rio/README.md) for the host commands.
