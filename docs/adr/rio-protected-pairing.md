# Rio protected pairing

## Context

Rio clients need to recognize the intended host before disclosing pairing or
conversation data. An address can later lead to a different Rio. The
[shared conversation specification](../specs/shared-rio-conversation.md) owns
the pairing and recovery behavior.

## Decision

Use a manually transferred host-issued invitation to establish the expected
Rio public key. Require a full pinned TLS 1.3 handshake and proof of key possession
before a client sends pairing or reconnect data. Retain that pin across
restarts. An identity mismatch calls for explicit new pairing.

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

The invitation transfers the authority to pair and the expected identity
together, so users can select their Rio without provisioning certificates.
Separating the one-use secret from its public-key pin lets the host replace or
consume the invitation while preserving its identity. A distinct credential
for each installation gives Rio a stable authorization target across restarts.
Platform secret storage preserves account custody while the service stores only
the verifier required to check a credential.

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
