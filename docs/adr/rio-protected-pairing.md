# Rio protected pairing

## Context

Rio clients need to recognize the intended host before disclosing pairing or
conversation data. An address can later lead to a different Rio. The
[shared conversation specification](../specs/shared-rio-conversation.md) owns
the pairing and recovery behavior.

## Decision

Use a manually transferred eight-character code for first enrollment. On a
dedicated TLS 1.3 connection, require an RFC 9383 SPAKE2+ exchange with mutual
confirmation bound to the TLS exporter, the presented leaf SPKI hash, the
participant roles and the invitation. Use the authenticated pin to stage and
send installation credentials. Retain that pin across restarts and verify it
on every saved reconnect.

Give each installation its own persistent credential. The invitation expires
independently, and Rio consumes it in the same transaction that authorizes the
installation. Keep the host key and client credentials in current-user
platform secret storage through DPAPI on Windows or the local login Keychain
on macOS. Rio retains only credential verifiers and the state
needed for enrollment and reconnect. Issuing a code remains a same-user local
management action. The [protected entry guide](../ipc/rio-voice-v3.md#protected-entry)
and [lifecycle guide](../ipc/rio-local-lifecycle.md#issue-a-pairing-code) own the
wire and admission details.

## Rationale

The code authorizes a limited number of online proof attempts. Binding the
proof to the connection authenticates the key presented by the intended Rio.
The host keeps the invitation registration record in memory until expiration,
replacement, consumption or shutdown. Persistent installation verifiers remain
independent of the temporary registration record. Separate installation
credentials give Rio a stable authorization target across restarts. Platform
secret storage preserves account custody.

## Rejected alternatives

- Trust the address or accept the first key seen there. A reused address can
  otherwise silently change which Rio receives a credential.
- Require users to provision certificates. This adds a separate setup step
  to the code-based enrollment flow.
- Retain the pairing code as the installation credential. This couples a
  short-lived authorization shared during setup to long-lived access.

## Consequences

Clients need a durable private profile. A different host key at a saved
address requires a new invitation and explicit pairing. A local management
connection retains its independent OS-user authority. The
[Rio run guide](../../kiki-rio/README.md#protected-deterministic-rio) documents
the first deterministic loopback implementation and its recovery procedures.
