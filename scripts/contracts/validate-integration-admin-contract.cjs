const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const Ajv2020 = require("ajv/dist/2020");

// Definition-level proof only. Actual peer admission/order belongs to adapters.
function validateIntegrationAdminContract() {
  const root = path.resolve(__dirname, "../../contracts");
  const read = (name) =>
    JSON.parse(fs.readFileSync(path.join(root, name), "utf8"));
  const schema = read("integration-admin.schema.json");
  const profile = read("integration-admin-profile.json");
  const ajv = new Ajv2020({ strict: true, allErrors: true });
  ajv.addSchema(schema);
  const client = ajv.getSchema(`${schema.$id}#/$defs/client`);
  const server = ajv.getSchema(`${schema.$id}#/$defs/server`);
  assert.equal(profile.protocol, "integration-admin");
  assert.equal(
    profile.version,
    schema.$defs.server.oneOf[0].properties.version.const,
  );
  assert.equal(profile.transport.network_fallback, false);
  for (const limit of Object.values(profile.limits)) {
    assert(Number.isSafeInteger(limit) && limit > 0);
  }
  assert(
    profile.limits.temporary_lease_ms <=
      profile.limits.max_lease_acquisition_ms,
  );
  assert(profile.limits.cleanup_timeout_ms < profile.limits.temporary_lease_ms);
  assert.equal(
    schema.$defs.operation_projection.properties.operations.maxItems,
    profile.limits.max_retained_operations,
  );
  const identity = {
    target_id: "target-a",
    instance_id: "process-a",
    connection_id: "connection-a",
    subscription_id: "subscription-a",
  };
  const base = { request_id: "request-a", ...identity };
  delete base.subscription_id;
  const hello = {
    type: "hello",
    request_id: "hello-a",
    protocol: profile.protocol,
    version: profile.version,
    role: "frontend",
    target_id: identity.target_id,
    credential: "fixture-only-not-a-secret",
  };
  assert(client(hello), JSON.stringify(client.errors));
  assert(!server(hello), "wrong direction must reject");
  assert(!client({ ...hello, protocol: "native-client" }));
  assert(!client({ ...hello, role: "integration" }));
  assert(!client({ ...hello, unexpected: true }));
  // A hello can name an unknown version so admission can reject with a typed error.
  assert(client({ ...hello, version: profile.version + 1 }));
  const ready = {
    type: "hello_reply",
    request_id: "hello-a",
    protocol: profile.protocol,
    version: profile.version,
    ...base,
    runtime_instance_id: null,
    capabilities: ["snapshot"],
    runtime_ready: false,
    retirement_event: null,
  };
  assert(server(ready), JSON.stringify(server.errors));
  assert(
    server({
      ...ready,
      retirement_event: "Local\\kiki-retired-target-instance",
    }),
  );
  assert(!server({ ...ready, retirement_event: "Global\\unrelated" }));
  const withoutRetirement = { ...ready };
  delete withoutRetirement.retirement_event;
  assert(!server(withoutRetirement));
  assert(!server({ ...ready, version: profile.version - 1 }));
  assert(!server({ ...ready, version: profile.version + 1 }));
  for (const type of ["show", "hide", "quit", "lifecycle_status"]) {
    assert(client({ type, ...base }));
    assert(!client({ type, ...base, path: "arbitrary" }));
  }
  const choices = {
    type: "settings_choices_reply",
    ...base,
    subscription_id: "subscription-a",
    category: "audio_input",
    generation: "generation-a",
    supported_kinds: [],
    admission_health: "available",
    entries: [
      {
        id: "input-0",
        label: "Headset",
        is_default: false,
        availability: "available",
        saved_selection: { status: "name", name: "Native headset" },
      },
    ],
  };
  assert(server(choices), JSON.stringify(server.errors));
  const endpoint = {
    ...choices.entries[0],
    saved_selection: {
      status: "windows_endpoint",
      endpoint_id: "{0.0.1.00000000}.{microphone-fixture}",
    },
  };
  assert(
    server({ ...choices, entries: [endpoint] }),
    JSON.stringify(server.errors),
  );
  for (const invalid of ["", "x".repeat(1025), "one\0two"]) {
    assert(
      !server({
        ...choices,
        entries: [
          {
            ...endpoint,
            saved_selection: {
              status: "windows_endpoint",
              endpoint_id: invalid,
            },
          },
        ],
      }),
    );
  }
  const ambiguous = {
    ...choices.entries[0],
    saved_selection: { status: "ambiguous" },
  };
  assert(server({ ...choices, entries: [ambiguous] }));
  assert(
    !server({
      ...choices,
      entries: [
        {
          ...ambiguous,
          saved_selection: { status: "ambiguous", name: "extra" },
        },
      ],
    }),
  );
  const unmapped = { ...choices.entries[0] };
  delete unmapped.saved_selection;
  assert(server({ ...choices, entries: [unmapped] }));
  assert(!server({ ...choices, category: "gamepad" }));
  assert(
    !server({
      ...choices,
      entries: [
        {
          ...choices.entries[0],
          saved_selection: { status: "name", name: "x".repeat(257) },
        },
      ],
    }),
  );
  const lifecycle = {
    type: "lifecycle_status_reply",
    ...base,
    process_id: 42,
    runtime_instance_id: null,
    runtime_state: "starting",
    presentation_state: "hidden",
    retirement_state: "not_requested",
  };
  assert(server(lifecycle), JSON.stringify(server.errors));
  assert(!server({ ...lifecycle, credential: "private" }));
  assert(!server({ ...lifecycle, process_id: 0 }));
  assert(!server({ ...lifecycle, retirement_state: "assumed_complete" }));
  const update = {
    type: "settings_update",
    ...base,
    resource: "runtime_settings",
    expected_revision: "opaque-generation-and-revision",
    document: { version: 3 },
  };
  assert(client(update), JSON.stringify(client.errors));
  const missingRevision = { ...update };
  delete missingRevision.expected_revision;
  assert(!client(missingRevision));
  assert(!client({ ...update, resource: "/arbitrary/file" }));
  const aircraft = {
    ...update,
    resource: "aircraft_bindings",
    resource_key: "F-14",
  };
  assert(client(aircraft), JSON.stringify(client.errors));
  const missingAircraftKey = { ...aircraft };
  delete missingAircraftKey.resource_key;
  assert(!client(missingAircraftKey));
  assert(!client({ ...aircraft, resource_key: "../F-14" }));
  assert(!client({ ...aircraft, resource_key: "" }));
  assert(!client({ ...update, resource_key: "F-14" }));
  const readAircraft = {
    ...base,
    type: "settings_read",
    resource: "aircraft_bindings",
    resource_key: "F-14",
  };
  assert(client(readAircraft));
  const replyAircraft = {
    ...base,
    type: "settings_reply",
    resource: "aircraft_bindings",
    resource_key: "F-14",
    revision: "a",
    document: {},
  };
  assert(server(replyAircraft));
  const missingReplyKey = { ...replyAircraft };
  delete missingReplyKey.resource_key;
  assert(!server(missingReplyKey));
  const commitValidator = ajv.getSchema(`${schema.$id}#/$defs/commit`);
  const commit = {
    resource: "aircraft_bindings",
    resource_key: "F-14",
    status: "committed",
    revision: "a",
    application: "restart_required",
    error: null,
  };
  assert(commitValidator(commit));
  const missingCommitKey = { ...commit };
  delete missingCommitKey.resource_key;
  assert(!commitValidator(missingCommitKey));

  assert(!client({ ...base, type: "invoke", command: "start_runtime" }));
  const admitted = {
    type: "operation_admitted",
    ...base,
    operation_id: "operation-a",
  };
  assert(server(admitted), JSON.stringify(server.errors));
  const missingOperation = { ...admitted };
  delete missingOperation.operation_id;
  assert(!server(missingOperation));
  const changed = {
    type: "state_changed",
    projection: {
      identity,
      domain: "connectivity",
      runtime_instance_id: "runtime-a",
      revision: 1,
      state: { ready: true },
    },
  };
  assert(server(changed), JSON.stringify(server.errors));
  const operationState = {
    ...changed,
    projection: {
      ...changed.projection,
      domain: "operations",
      state: {
        operations: [
          {
            operation_id: "operation-a",
            status: "running",
            results: [],
            error: null,
          },
        ],
        availability: "retained",
      },
    },
  };
  assert(server(operationState), JSON.stringify(server.errors));
  const invalidOperation = structuredClone(operationState);
  invalidOperation.projection.state.operations[0].status = "success_maybe";
  assert(!server(invalidOperation));
  assert(
    !server({
      ...operationState,
      projection: { ...operationState.projection, state: {} },
    }),
  );
  const noSubscription = structuredClone(changed);
  delete noSubscription.projection.identity.subscription_id;
  assert(!server(noSubscription));
  assert(
    !server({
      ...changed,
      projection: { ...changed.projection, revision: -1 },
    }),
  );
  assert(
    !server({
      ...changed,
      projection: { ...changed.projection, revision: 2 ** 32 },
    }),
  );
  assert(server({ type: "invalidated", identity, domain: "connectivity" }));
  assert(
    !server({
      type: "invalidated",
      identity,
      domain: "connectivity",
      state: {},
    }),
  );
  const history = {
    type: "history_reply",
    ...base,
    history: {
      entries: [],
      availability: "unknown",
      retained_from: null,
      retained_to: null,
    },
    next_cursor: null,
  };
  assert(server(history), JSON.stringify(server.errors));
  assert(
    !server({
      ...history,
      history: { ...history.history, availability: "complete" },
    }),
  );
  const credential = {
    type: "credential_reply",
    ...base,
    status: { key: "xai.api-key", configured: true, available: true },
    revision: "credential-generation-a",
  };
  assert(server(credential), JSON.stringify(server.errors));
  assert(!server({ ...credential, value: "must-not-be-returned" }));
  assert(!server({ ...changed, selection: { id: "i", generation: "g" } }));
  const acquireDemo = {
    ...base,
    type: "lease_acquire",
    subscription_id: identity.subscription_id,
    acquire_request_id: "headset-demo-request",
    kind: "vr_headset_demo",
    parameters: { draft_id: "headset-draft", settings: {} },
  };
  assert(client(acquireDemo), JSON.stringify(client.errors));
  assert(
    !client({
      ...acquireDemo,
      parameters: { ...acquireDemo.parameters, hidden_command: "start" },
    }),
  );
  const demoStatus = ajv.getSchema(`${schema.$id}#/$defs/lease_status`);
  const publishedDemo = {
    lease_id: "headset-demo",
    acquire_request_id: "headset-demo-request",
    kind: "vr_headset_demo",
    state: "running",
    outcome: "pending",
    reason: null,
    cleanup: "not_started",
    remaining_ms: 1000,
    maximum_remaining_ms: 1000,
    result: { draft_id: "headset-draft", published: true },
  };
  assert(demoStatus(publishedDemo), JSON.stringify(demoStatus.errors));
  assert(
    !demoStatus({
      ...publishedDemo,
      result: { draft_id: "headset-draft", rendered: true },
    }),
  );
  assert(
    !server({
      ...changed,
      lease_status: {
        lease_id: "lease",
        acquire_request_id: "private-acquire",
        kind: "capture_test",
        state: "running",
        outcome: "pending",
        reason: null,
        cleanup: "not_started",
        remaining_ms: 1000,
        maximum_remaining_ms: 1000,
        result: { rms: 0.25, peak: 0.5 },
      },
    }),
  );
  for (const sample of [hello, ready, update, changed, history, credential]) {
    assert(
      Buffer.byteLength(JSON.stringify(sample), "utf8") + 1 <=
        profile.limits.max_frame_bytes_including_lf,
    );
  }
  console.log(
    "Integration administration definition checks passed (no peer qualification).",
  );
}

module.exports = { validateIntegrationAdminContract };
if (require.main === module) validateIntegrationAdminContract();
