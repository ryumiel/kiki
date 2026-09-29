const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const Ajv = require("ajv");
const { addNativeClientFormats } = require("./native-client-formats.cjs");

const validateNativeClientContract = () => {
  const root = path.resolve(__dirname, "../../contracts");
  const load = (file) =>
    JSON.parse(fs.readFileSync(path.join(root, file), "utf8"));
  const profile = load("native-client-v1.json");
  const schema = load("native-client.schema.json");
  const fixtures = load("fixtures/native-client.json");
  assert.equal(profile.version, 1);
  assert.equal(profile.transport, "unix_stream_ndjson");
  assert.equal(profile.socket_relative_path, "runtime/rio-client/control.sock");
  // Darwin sun_path has 104 bytes; reserve one for the NUL terminator.
  assert.equal(profile.max_socket_path_bytes, 103);
  assert.equal(profile.audio.encoding, "pcm_s16le");
  assert.equal(profile.audio.channels, 1);
  assert.equal(profile.audio.sample_rate_hz, 24000);
  assert(Number.isSafeInteger(profile.audio.max_frame_samples));
  assert(profile.audio.max_frame_samples > 0);
  const expectedLimits = [
    "max_line_bytes",
    "handshake_timeout_ms",
    "heartbeat_interval_ms",
    "peer_timeout_ms",
    "write_timeout_ms",
    "media_queue_samples",
    "control_queue_messages",
    "command_reply_timeout_ms",
    "start_timeout_ms",
    "held_ptt_timeout_ms",
    "provider_close_timeout_ms",
    "pending_tools",
    "outcome_capacity",
    "outcome_retention_ms",
    "max_commands_per_connection",
    "max_outputs_per_operation",
    "max_utterance_samples",
    "playback_progress_timeout_ms",
    "provider_output_queue_samples",
    "playback_report_interval_ms",
  ];
  assert.deepEqual(Object.keys(profile.limits).sort(), expectedLimits.sort());
  for (const [key, value] of Object.entries(profile.limits)) {
    assert(
      Number.isSafeInteger(value) && value > 0,
      `Invalid profile limit ${key}`,
    );
  }
  assert(profile.limits.media_queue_samples >= profile.audio.max_frame_samples);
  assert(profile.limits.pending_tools <= profile.limits.outcome_capacity);
  assert(profile.limits.heartbeat_interval_ms < profile.limits.peer_timeout_ms);
  assert(
    profile.limits.playback_report_interval_ms <
      profile.limits.playback_progress_timeout_ms,
  );
  assert.equal(
    profile.limits.max_utterance_samples,
    (profile.audio.sample_rate_hz * profile.limits.held_ptt_timeout_ms) / 1000,
  );

  const ajv = new Ajv({ strict: true, allErrors: true });
  addNativeClientFormats(ajv, profile);
  ajv.addSchema(schema);
  const validators = Object.fromEntries(
    ["client", "server"].map((direction) => [
      direction,
      ajv.getSchema(`${schema.$id}#/definitions/${direction}`),
    ]),
  );
  const variant = (direction, type) =>
    schema.definitions[direction].oneOf.find(
      (entry) => entry.properties.type.const === type,
    );
  // Consecutive ordinary IDs leave one representable terminal End/reply slot.
  const terminalId = profile.limits.max_commands_per_connection + 1;
  for (const direction of ["client", "server"]) {
    for (const entry of schema.definitions[direction].oneOf) {
      const requestId = entry.properties.request_id;
      if (requestId) {
        assert(
          terminalId <= requestId.maximum,
          `${direction} terminal request ID`,
        );
      }
    }
  }
  assert(
    validators.client({
      type: "end",
      request_id: terminalId,
      operation_id: null,
    }),
  );
  assert(
    validators.server({
      type: "reply",
      request_id: terminalId,
      result: "ok",
      operation_id: null,
      reason: "ended",
    }),
  );
  for (const fixture of fixtures) {
    const validate = validators[fixture.direction];
    assert.equal(typeof validate, "function", fixture.name);
    assert.equal(
      validate(fixture.message),
      fixture.valid,
      `${fixture.name}: ${JSON.stringify(validate.errors)}`,
    );
  }
  for (const direction of ["client", "server"]) {
    const covered = [
      ...new Set(
        fixtures
          .filter((f) => f.valid && f.direction === direction)
          .map((f) => f.message.type),
      ),
    ].sort();
    assert.deepEqual(
      covered,
      schema.definitions[direction].oneOf
        .map((entry) => entry.properties.type.const)
        .sort(),
      `${direction} fixture coverage`,
    );
    for (const fixture of fixtures.filter(
      (f) => f.valid && f.direction === direction,
    )) {
      assert(
        !validators[direction]({ ...fixture.message, extra: true }),
        fixture.name,
      );
    }
  }
  for (const [direction, type] of [
    ["client", "input_audio"],
    ["server", "output_audio"],
  ]) {
    const frame = fixtures.find(
      (f) => f.valid && f.direction === direction && f.message.type === type,
    ).message;
    assert.equal(
      variant(direction, type).properties.pcm_base64.maxLength,
      4 * Math.ceil((profile.audio.max_frame_samples * 2) / 3),
    );
    for (const [samples, valid] of [
      [1, true],
      [profile.audio.max_frame_samples, true],
      [profile.audio.max_frame_samples + 1, false],
    ]) {
      const message = {
        ...frame,
        pcm_base64: Buffer.alloc(samples * 2).toString("base64"),
      };
      assert.equal(
        validators[direction](message),
        valid,
        `${type}: ${samples} samples`,
      );
    }
  }
  assert.equal(
    variant("client", "ptt_release").properties.final_samples.maximum,
    profile.limits.max_utterance_samples,
  );
  assert.equal(
    variant("client", "hello").properties.version.const,
    profile.version,
  );
  // Sequence caps must fit every producer/consumer identity field, not just requests.
  for (const direction of ["client", "server"]) {
    for (const entry of schema.definitions[direction].oneOf) {
      for (const [field, cap] of [
        ["utterance_id", profile.limits.max_commands_per_connection],
        ["output_id", profile.limits.max_outputs_per_operation],
      ]) {
        if (entry.properties[field])
          assert(cap <= entry.properties[field].maximum);
      }
    }
  }
  assert(profile.limits.provider_output_queue_samples < 2147483647);
  const snapshotSchema = variant("server", "outcomes_snapshot");
  assert.equal(
    snapshotSchema.properties.records.maxItems,
    profile.limits.outcome_capacity,
  );
  assert.deepEqual(
    variant("server", "outcome").properties.record,
    snapshotSchema.properties.records.items,
  );
  const recordSchema = schema.definitions.outcome_record;
  const record = {
    trace_id: "x".repeat(recordSchema.properties.trace_id.maxLength),
    operation_id: "a".repeat(32),
    intent_id: "x".repeat(recordSchema.properties.intent_id.maxLength),
    result: "executed",
    reason: "x".repeat(recordSchema.properties.reason.maxLength),
  };
  const snapshot = {
    type: "outcomes_snapshot",
    request_id: profile.limits.max_commands_per_connection,
    operation_id: record.operation_id,
    retention: "retained",
    records: Array.from(
      { length: profile.limits.outcome_capacity },
      (_, index) => ({
        ...record,
        trace_id: String(index).padStart(
          recordSchema.properties.trace_id.maxLength,
          "x",
        ),
      }),
    ),
  };
  assert(validators.server(snapshot), JSON.stringify(validators.server.errors));
  const bytes = Buffer.byteLength(JSON.stringify(snapshot));
  assert(
    bytes <= profile.limits.max_line_bytes,
    `Snapshot ${bytes} exceeds line cap`,
  );
  assert(
    !validators.server({ ...snapshot, records: [...snapshot.records, record] }),
  );
  console.log(
    `Native-client contract validation passed: ${fixtures.length} fixtures; maximum snapshot ${bytes} bytes.`,
  );
};

module.exports = { validateNativeClientContract };
