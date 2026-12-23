# Rio local lifecycle

The managed Rio process owns the voice listener and a separate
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

The schema validates parsed message values. In an encoded frame, field names
are lowercase and unique, and the version is the JSON integer token `1`.

## Transport and authority

On Windows, Rio publishes a local named pipe with a protected same-user DACL
and remote-client rejection. The native adapter checks the OS account
and observes the original process through a retained handle. The
[bundled Rio management test](../../crates/kiki-desktop/src/README.md#bundled-rio-management-isolation-on-windows)
exercises separate same-account pipe, reservation, and lease names in Windows
verification builds.

On macOS, Rio uses an owner-only Unix stream socket in a checked local
directory. The endpoints check peer UID. The host opens an exit watch against
the kernel-reported peer before making a fresh status request on that same
connection. A pathname left behind by an unverified process blocks startup.
The product never takes over an unknown endpoint.

Protected managed General supports deterministic, OpenAI and Grok on Windows
and macOS. Unpaired managed General supports deterministic on both platforms.
To start a new protected OpenAI General service, the same-user
child inherits the
`RIO_CODEX_AUTH_PATH` source selector and checks the existing private file
before publishing Ready. A missing or inaccessible source fails launch with
a diagnostic that omits the path and credential. The voice adapter reads
the source again for each new operation. A compatible reuse returns the
existing instance without rereading the launcher environment.

A version mismatch, inaccessible namespace or unverified peer prevents
management. Voice admission and pairing cannot authorize Stop.

## Memory startup results

On the same local connection as a fresh ready status, send
`memorystartup` with version 1 and the observed instance. Rio returns
the [startup outcomes](../specs/rio-memory-sources.md#process-startup)
for that process and closes the connection. A pending reply carries an
empty list during the background check. A completed empty list means there
are no results. The desktop requests a new snapshot only on user action.

`matches` and `remote_differs` compare advertised tips with startup pins
without deciding ancestry. `local_only` means no origin and `remote_missing`
means no matching branch. `unverified` retains a usable local pin.
`unavailable` identifies a source without a usable binding. `timeout`
leaves current availability unconfirmed. For a verified unborn Primary,
the `empty_` codes report the absence of local documents alongside the
remote outcome. `empty_remote_present` confirms only branch existence.

Each `more` frame carries 512 rows. The final `complete` frame carries
up to 512. Source IDs increase in ASCII order across all frames. Reject
an incomplete response, an instance change or an unknown code. The
service stores only IDs and outcome codes, with no Git diagnostics,
paths, credentials, documents or remote URLs. Reading the report runs no
Git operations and grants no access through a paired voice connection.

```ndjson
{"type":"memorystartup","version":1,"instance":"123456789abcdeffedcba98765432100"}
{"type":"memorystartup","version":1,"instance":"123456789abcdeffedcba98765432100","state":"complete","results":[{"id":"guide","code":"unverified"},{"id":"notes","code":"unavailable"}]}
```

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

## Observe a roster change

After reading ready status, a same-user client can send `waitroster` on that
connection with version 1 and the instance and revision from the preview.
Rio returns one current status when the revision changes, including changes
between the preview and the request. It then closes the connection. A stale
preview, service shutdown or five seconds without a change ends the wait
without a reply. Clients must obtain a fresh preview for Stop. Older hosts
close the connection on an unknown request.

## Example Stop exchange

The client requests status and Rio replies with a ready instance and an empty
roster. This service was started with an ephemeral IPv6 loopback port.
After confirmation, the client echoes the instance and revision from
that reply. Rio sends its retirement receipt after it finishes cleanup. Each
line is a separate frame on the same connection.

```ndjson
{"type":"status","version":1}
{"type":"status","version":1,"instance":"123456789abcdeffedcba98765432100","state":"ready","address":"[::1]:52147","listen":"[::1]:0","provider":"deterministic","roster":"standalone","revision":"0","clients":[],"impact":"Stopping Rio ends the conversation for everyone."}
{"type":"stop","version":1,"instance":"123456789abcdeffedcba98765432100","revision":"0"}
{"type":"retired","version":1,"instance":"123456789abcdeffedcba98765432100"}
```

## Current application scope

The standalone roster lists up to 16 admitted voice connections, including
shared observers. Each row has its own ID for the lifetime of the connection.
Readers reject repeated IDs even when the row labels differ.
Paired rows show the enrolled app and device names in a single line. An unpaired
row has a generic label. Admission and disconnection each change the roster
revision, so a Stop preview must be reopened if the set of connections changes.
Voice listens on loopback by default. A protected General instance
supports [explicit LAN access](#manage-protected-lan-access), reports its pairing
profile in ready status, and reports its current connections. See the
[shared-service delivery sequence](../roadmap/kiki-rio.md).

A ready status reports the selected provider. A protected General profile can
select `deterministic`, `openai`, or `grok`. Managed realtime OpenAI and Grok require a protected
profile. The status contains neither the provider credential nor its source
selector. Desktop clients limited to unpaired loopback reject protected
profiles at launch and attachment. The CLI controls all supported protected
profiles through the same-user management channel.

Training uses a Training-enabled OpenAI executable and the protected General
profile. The native Frontend selects the activity after pairing. The
management channel uses the standard v1 status and Stop protocol. Service
readiness precedes activity admission and provider setup.

On Windows, launch Integration with the protected listener's fixed loopback
address and host profile. For a new Rio, choose an unused port such as the one in
this PowerShell example. Core uses `7202` for its audio WebSocket by default.

```powershell
$rioPort = 17202
.\kiki-integration.exe --protected-rio "wss://127.0.0.1:$rioPort/voice" --local-rio-profile home-rio
```

Selecting **Start or reuse local Rio** reuses the ready instance if its profile
and bound address match. If Rio is absent, the action starts the deterministic
provider. The existing provider stays selected when reusing an instance.
Integration connects with its saved installation pairing and checks the server
identity as usual.
**Stop local Rio** can also be used with a protected loopback selection that
omits the Start profile. The service must report the selected bound address.
When a profile was supplied, it must also match the ready service.

## Issue a pairing code

On the verified same-user connection, query status and send the schema's
pair-code request with the ready instance observed on that connection. A ready
protected Rio returns its bound loopback address and a newly issued uppercase
code in `XXXX-XXXX` form. Rio closes the management exchange after the reply. An absent profile, stale instance or
unavailable store closes the exchange without a code. Treat the reply as secret.

The desktop apps use the same-user endpoint for local pairing controls. **Add
client** checks LAN status and requests the code from the same verified Rio
instance. When LAN is enabled, it displays that listener's address. Otherwise,
it displays the loopback address. It also uses loopback when Rio reports that
the saved LAN listener is unavailable. Revocation uses the instance and installation
ID from the displayed list. A paired remote connection cannot use these
host-local controls.

The code starts a [protected entry](rio-voice-v4.md#protected-entry). For a
remote client, use the address from `lan-status` with the code from `pair-code`.
Stop still requires the local authority and sequence above.

See the [standalone run guide](../../kiki-rio/README.md) for the host commands.

## Read or change the saved-command confirmation default

On the verified same-user connection, query status and use the ready protected
instance ID in `command_confirmation_default_get` or
`command_confirmation_default_set`. Both requests use lifecycle version 1.
Only the set operation includes a boolean `value`. Rio replies with
`command_confirmation_default_reply`, the same instance and version, and
`result: "ok"` with the current boolean or `result: "unavailable"` with no
value. See the [conversation wire guide](rio-voice-v4.md#command-confirmation-default)
for the shared setting's behavior.

## List or revoke a paired installation

Query status on the verified same-user connection, then send `pairlist` or
`pairrevoke` with the ready protected instance ID from that status. Each
operation ends the exchange. A stale instance cannot authorize either action.

A `listed` reply returns `installations` ordered by ID. Each record contains
the Rio-issued handle (`id`) for the saved enrollment, device name
(`device`) and app name (`app`).
This is the saved installation list. The voice roster in status still
describes current attachments. A list that cannot be read or returned within
the frame limit returns `unavailable` and omits `installations`. An empty array
represents a verified empty list.

Revoke targets the current enrollment handle from the list. After a new
enrollment, refresh the list to get its handle. A stale handle or a
client-provided installation ID returns `not-found`.
`revoked` confirms the stored deletion,
closure of the selected installation's authenticated transports, and retirement
of its voice attachment through the normal disconnect path. The deleted
credential is rejected on reconnect. `not-found` means the ID is absent.
`unavailable` or a missing reply leaves the outcome unconfirmed. A confirmed
storage rollback preserves the existing pairing and connection. An uncertain
commit closes only the target's transports
and requires the store to reconcile the database before admitting further
pairing work. Rio does not replay the revocation.

The following frames follow a successful status query on each respective
connection. The first two form the list exchange and the last two form the
revoke exchange.

```ndjson
{"type":"pairlist","version":1,"instance":"123456789abcdeffedcba98765432100"}
{"type":"pairlist","version":1,"instance":"123456789abcdeffedcba98765432100","result":"listed","installations":[{"id":"AQEBAQEBAQEBAQEBAQEBAQ","device":"Desk PC","app":"Frontend"}]}
{"type":"pairrevoke","version":1,"instance":"123456789abcdeffedcba98765432100","id":"AQEBAQEBAQEBAQEBAQEBAQ"}
{"type":"pairrevoke","version":1,"instance":"123456789abcdeffedcba98765432100","id":"AQEBAQEBAQEBAQEBAQEBAQ","result":"revoked"}
```

## Grant or revoke Core relay access

After a ready status query on the same-user control connection, send
`coregrant` or `corerevoke` with the current protected instance and enrollment
handle from `pairlist`. Both use the request and response fields of
`pairrevoke`. A successful grant returns `granted` and takes effect on the
next protected connection if that installation offers the Core relay feature.
A new enrollment needs a new grant.

`revoked` confirms that Rio removed the grant and settled any calls still
pending on its Core relay. The pairing and voice attachment remain usable.
A stale enrollment handle returns `not-found`. `unavailable` or a missing reply
leaves the outcome unconfirmed. Rio retires the affected Core relay if a
revocation's storage outcome is uncertain.

## Manage protected LAN access

After querying ready status, a same-user controller can send `lanstatus`,
`lanenable`, or `landisable` with the observed instance and version 1.
`lanenable` also carries the explicit bind `address`, a canonical private IP
literal with a nonzero port. Use a private IPv4 or unique-local IPv6 address on
the host. The [local lifecycle schema](../../contracts/rio-local-lifecycle.schema.json)
defines the replies. Only an `enabled` reply includes the bound address. Disable
before changing an active binding.

LAN is off for a new protected profile. Rio restores the selected binding
when it restarts. If it cannot bind that address, the local listener remains
available and LAN status reports `unavailable`. A LAN listener accepts only
[protected pairing and v4 traffic](rio-voice-v4.md#protected-entry).
Disabling LAN fences new LAN admission and retires its pending and active
transports before confirming success. Pairings, the local listener, and the
General conversation survive. A storage error or unconfirmed retirement
cannot produce a successful response. Status remains unavailable during
retirement or until Rio can confirm the stored LAN policy. If a failed enable
committed the address, the current listener stays closed until an explicit
enable or service restart.

While the LAN listener can accept a new enrollment and an invitation is open,
Rio advertises the listener on that interface as `_kiki-rio._tcp.local.`.
The DNS-SD profile uses the instance name as a display label and the SRV
record as the source of the port. Windows uses its system hostname and
macOS publishes a dedicated local hostname. Both publish one TXT `addr`
field with the numeric IP bound by the listener. The client uses that IP
only if it matches a current address for the SRV target on the receiving
interface. When native lookup cannot establish a unique endpoint for an
advertisement without `addr`, enter the address manually.
Selecting a service supplies the endpoint to the manual enrollment flow.
Rio continues to check invitation
availability even if a client still sees a cached advertisement. See
[the client procedure](remote-client.md#iphone-v4-on-a-paired-rio-host).

The protected voice service selects one connection for media at a time.
Other protected shared connections can follow the conversation as observers.
LAN control stays on the host-local management channel.
