const assert = require("node:assert/strict");
const Ajv = require("ajv");
const addFormats = require("ajv-formats");
const { addNativeClientFormats } = require("./native-client-formats.cjs");
const voice = require("../../contracts/rio-voice-v4.schema.json");
const shared = require("../../contracts/rio-shared-conversation-voice-v4.schema.json");
const profile = require("../../contracts/rio-voice-v4.json");
const vectors = require("../../contracts/fixtures/rio-voice-v4.json");
const { audio, limits, version } = profile;

function validators() {
  const ajv = new Ajv({ strict: true });
  addFormats(ajv, ["uuid"]);
  addNativeClientFormats(ajv, profile);
  ajv.addFormat(
    "kiki-prompt-utf8",
    (s) => Buffer.byteLength(s) <= limits.max_prompt_field_bytes,
  );
  ajv.addSchema(
    require("../../contracts/rio-shared-conversation-v1.schema.json"),
  );
  ajv.addSchema(voice);
  ajv.addSchema(shared);
  checkScenarios(ajv);
  return (schema, direction) =>
    ajv.getSchema(`${schema.$id}#/definitions/${direction}`);
}

function checkOpening(validate) {
  const cases = new Set();
  for (const { shared: isShared, raw, text, reply, close } of vectors.opening) {
    const schema = isShared ? shared : voice;
    const client = validate(schema, "client");
    const server = validate(schema, "server");
    if (raw !== undefined) {
      assert.equal(text, undefined);
      assert.match(raw, /^\{[^\n]+\}\n$/);
      assert.equal(JSON.parse(raw).type, "hello");
      assert.equal(reply, null);
      assert.equal(close, "transport");
      cases.add(`${isShared}:raw`);
      continue;
    }
    assert.equal(text.type, "hello");
    const accepted = client(text);
    const mismatch =
      !accepted &&
      Number.isInteger(text.version) &&
      text.version >= 1 &&
      text.version <= limits.max_id &&
      client({ ...text, version });
    cases.add(
      `${isShared}:${accepted ? "ok" : mismatch ? "version" : "invalid"}`,
    );
    assert.equal(close, accepted ? null : 1002);
    if (!accepted && !(isShared && mismatch)) {
      assert.equal(reply, null);
      continue;
    }
    assert.ok(server(reply));
    assert.equal(reply.type, "hello_reply");
    assert.equal(reply.request_id, text.request_id);
    assert.equal(reply.result, accepted ? "ok" : "invalid");
    assert.equal(
      reply.reason,
      accepted ? "version_accepted" : "unsupported_version",
    );
    assert.equal(server({ ...reply, version: 3 }), false);
  }
  for (const kind of ["raw", "version", "ok"]) {
    for (const flag of [true, false]) assert.ok(cases.has(`${flag}:${kind}`));
  }
}

function checkText(validate) {
  for (const { from, valid, message } of vectors.text) {
    for (const schema of [voice, shared]) {
      assert.equal(validate(schema, from)(message), valid, message.type);
    }
  }
  const server = validate(shared, "server");
  for (const type of ["conversation_event", "conversation_history"]) {
    const publication = { ...vectors.history, type };
    assert.ok(server(publication));
    assert.equal(
      server({ ...publication, event: { type: "outcome", record: {} } }),
      false,
    );
  }
  // Whitespace inside the object counts. Never normalize before measuring.
  const record = {
    ...vectors.history,
    event: {
      type: "transcript",
      speaker: "pilot",
      text: "한",
      final: true,
      operation_id: vectors.history.event.record.operation_id,
    },
  };
  const totals = [];
  for (const { records, each, extra_last, total, action } of vectors.bytes) {
    let bytes = 0;
    let oversized = false;
    for (let i = 1; i <= records; i++) {
      const json = JSON.stringify({ ...record, seq: String(i) });
      const padding =
        each + (i === records ? extra_last : 0) - Buffer.byteLength(json);
      const payload = `${json.slice(0, -1)}${" ".repeat(padding)}}`;
      assert.ok(server(JSON.parse(payload)));
      const size = Buffer.byteLength(payload);
      oversized ||= size > limits.max_text_bytes;
      bytes += size;
    }
    assert.equal(bytes, total);
    totals.push(total);
    const evict =
      bytes > limits.max_history_bytes || records > limits.max_history_records;
    assert.equal(
      oversized ? "reject" : evict ? "evict_oldest" : "accept",
      action,
    );
  }
  assert.deepEqual(totals, [65536, 65537, 8388608, 8388609]);
}

function decode({ hex, append_zero_samples: zeros = 0 }) {
  assert.match(hex, /^(?:[0-9a-f]{2})+$/);
  const bytes = Buffer.from(hex + "0000".repeat(zeros), "hex");
  const length = bytes.length - audio.header_bytes;
  if (length < 0) return "short_header";
  if (!length) return "empty";
  if (length % 2) return "odd";
  if (length > audio.max_frame_samples * 2) return "too_long";
  const kind = Object.keys(audio.kind).find(
    (key) => audio.kind[key] === bytes[0],
  );
  if (!kind) return "kind";
  const id = bytes.readUInt32LE(audio.stream_id_u32le);
  if (!id || id > limits.max_id) return "stream_id";
  const offset = bytes.readUInt32LE(audio.start_sample_u32le);
  if (offset > limits.max_id) return "offset";
  const op = audio.operation_id;
  return {
    kind,
    operation_id: bytes.toString("hex", op.offset, op.offset + op.bytes),
    stream_id: id,
    start_sample: offset,
    samples: Array.from({ length: length / 2 }, (_, i) =>
      bytes.readInt16LE(audio.header_bytes + i * 2),
    ),
  };
}

function checkInput(chunk, next, lease) {
  if (chunk.kind !== "input") return "direction";
  if (chunk.operation_id !== lease.operation_id) return "operation";
  if (chunk.stream_id !== lease.utterance_id) return "lease";
  if (chunk.start_sample !== next)
    return chunk.start_sample > next ? "gap" : "duplicate";
  if (next + chunk.samples.length > limits.max_utterance_samples)
    return "utterance_limit";
  return null;
}

function checkPcm(validate) {
  const start = vectors.text.find(
    ({ message }) => message.type === "utterance_start",
  ).message;
  for (const operation_id of vectors.invalid_operation_ids) {
    assert.equal(validate(voice, "client")({ ...start, operation_id }), false);
  }
  const kinds = new Set();
  for (const vector of vectors.pcm) {
    const { hex, append_zero_samples: zeros = 0, samples, ...fields } = vector;
    const chunk = decode(vector);
    assert.deepEqual(
      chunk,
      { ...fields, samples: samples.concat(Array(zeros).fill(0)) },
      hex,
    );
    kinds.add(chunk.kind);
  }
  assert.deepEqual(kinds, new Set(["input", "output"]));
  for (const vector of vectors.invalid_pcm)
    assert.equal(decode(vector), vector.error, vector.hex);
  for (const vector of vectors.session) {
    const chunk = decode(vector);
    assert.equal(typeof chunk, "object");
    assert.equal(
      checkInput(chunk, vector.next, start),
      vector.error,
      vector.hex,
    );
  }
}

function samplesFromRuns(runs) {
  return Buffer.concat(
    runs.map(({ sample, count }) => {
      assert(Number.isSafeInteger(count) && count > 0);
      const word = Buffer.alloc(2);
      word.writeInt16LE(sample);
      return Buffer.alloc(count * 2, word);
    }),
  );
}

function checkCapturedSpan(span, bytes, frameSamples) {
  assert.deepEqual(bytes, samplesFromRuns(span.runs));
  let offset = span.start_sample;
  for (let pos = 0; pos < bytes.length; pos += 2 * frameSamples) {
    const chunk = bytes.subarray(pos, pos + 2 * frameSamples);
    const header = Buffer.alloc(audio.header_bytes);
    header[0] = audio.kind.input;
    Buffer.from(span.operation_id, "hex").copy(header, 1);
    header.writeUInt32LE(span.utterance_id, audio.stream_id_u32le);
    header.writeUInt32LE(offset, audio.start_sample_u32le);
    const frame = decode({
      hex: Buffer.concat([header, chunk]).toString("hex"),
    });
    assert.equal(frame.start_sample, offset);
    assert.equal(frame.kind, "input");
    offset += frame.samples.length;
    assert(offset <= limits.max_utterance_samples);
  }
  return offset;
}

function privateTaskText(text, limit) {
  return (
    text.isWellFormed() &&
    Buffer.byteLength(text, "utf8") <= limit &&
    !text.includes("\0")
  );
}

function checkScenarios(ajv) {
  const sharedSchema = require("../../contracts/rio-shared-conversation-v1.schema.json");
  const sharedFixture = require("../../contracts/fixtures/rio-shared-conversation-v1.json");
  const coreToolsSchema = require("../../contracts/core-tools-http.schema.json");
  const validateHttp = ajv.compile(coreToolsSchema);
  const { capabilities: tools } = sharedFixture.wire_cases.find(
    (entry) => entry.id === "core_current_with_purpose",
  ).message;
  const binding = { instance: "fixture" };
  assert.ok(
    validateHttp({ tools, binding }),
    ajv.errorsText(validateHttp.errors),
  );
  assert.ok(validateHttp({ tools: [], binding: null }));
  assert.ok(validateHttp({ binding, name: tools[0].id, arguments: {} }));
  assert.equal(validateHttp({ name: tools[0].id, arguments: {} }), false);
  const observedCall = {
    binding,
    name: tools[0].id,
    arguments: {},
    include_observation: true,
  };
  assert.ok(validateHttp(observedCall));
  assert.equal(
    validateHttp({ ...observedCall, include_observation: 1 }),
    false,
  );
  const observation = {
    binding: {
      core_instance_id: "core",
      mission_id: "flight",
      generation: 3,
      player_revision: 1,
    },
    scopes: { clock: "generation-3" },
  };
  for (const { result } of require("../../test-data/core-query-clock.json")) {
    assert.ok(validateHttp(result));
    assert.ok(validateHttp({ data: result, observation }));
  }
  for (const invalid of [
    { status: "current", display: "17:33:54" },
    { status: "partial", data: {} },
    { status: "unavailable", data: { elapsed: 0 } },
    { status: "stale", data: {}, extra: true },
  ]) {
    assert.equal(validateHttp(invalid), false);
    assert.equal(validateHttp({ data: invalid, observation }), false);
  }
  assert.equal(validateHttp({ data: {}, observation: { scopes: {} } }), false);
  assert.equal(
    validateHttp({ data: {}, observation: { ...observation, scopes: {} } }),
    false,
  );
  const validateWire = (
    direction,
    message,
    expected,
    name,
    contract = voice,
  ) => {
    const validate = ajv.getSchema(contract.$id + "#/definitions/" + direction);
    assert.ok(validate, direction);
    let accepted = validate(message);
    if (accepted && contract === sharedSchema) {
      if (message.type === "base_definition_request" && message.definition) {
        const names = message.definition.tools.map((tool) => tool.name);
        accepted = new Set(names).size === names.length;
      } else if (
        message.type === "session_private_task_request" &&
        message.op === "submit"
      ) {
        accepted =
          privateTaskText(message.instructions, 8000) &&
          privateTaskText(message.input, 16000);
      } else if (
        message.type === "session_private_task_reply" &&
        message.status === "completed"
      ) {
        accepted = privateTaskText(message.text, 16000);
      } else if (message.type === "base_definition_admission") {
        accepted = BigInt(message.turn) <= 0xffff_ffff_ffff_ffffn;
      }
    }
    assert.equal(
      accepted,
      expected,
      name + ": " + ajv.errorsText(validate.errors),
    );
  };
  for (const test of vectors.wire_cases)
    validateWire(test.direction, test.message, test.valid, test.id);
  for (const test of sharedFixture.wire_cases)
    validateWire(
      test.direction,
      test.message,
      test.valid,
      test.id,
      sharedSchema,
    );
  for (const scenario of vectors.scenarios) {
    let capture = [];
    let sent = 0;
    let overflow = false;
    let busy = false;
    for (const { input, expect } of scenario.steps) {
      if (input.local === "ptt_up") busy = false;
      if (!busy && input.capture_runs)
        capture.push(samplesFromRuns(input.capture_runs));
      if (input.capture_runs) {
        const samples = capture.reduce(
          (sum, part) => sum + part.length / 2,
          sent,
        );
        if (samples > profile.limits.max_utterance_samples) {
          overflow = true;
          assert(
            expect.some((event) => event.effect === "discard_pending"),
            scenario.id,
          );
        }
      }
      if (
        overflow &&
        input.server?.result === "ok" &&
        input.server.reason === "input_admitted"
      ) {
        assert.equal(expect.length, 1, scenario.id);
        assert.equal(expect[0].client?.type, "input_abort", scenario.id);
      }
      for (const observation of expect) {
        if (observation.effect === "busy") busy = true;
        if (observation.effect === "discard_pending") capture = [];
        if (observation.client?.type === "utterance_start") sent = 0;
        if (observation.client_pcm) {
          const span = observation.client_pcm;
          assert.equal(span.start_sample, sent, scenario.id);
          const bytes = Buffer.concat(capture);
          const max = profile.audio.max_frame_samples;
          checkCapturedSpan(span, bytes, bytes.length <= 2 * max ? 1 : max - 1);
          sent = checkCapturedSpan(span, bytes, max);
          capture = [];
        }
        if (observation.client?.type === "utterance_end")
          assert.equal(observation.client.final_samples, sent, scenario.id);
      }
      for (const event of [input, ...expect]) {
        for (const [channel, value] of Object.entries(event)) {
          if (channel === "client" || channel === "server")
            validateWire(channel, value, true, scenario.id);
        }
      }
    }
  }
}

function validateRioVoiceV4Contract() {
  assert.equal(version, 4);
  assert.equal(profile.framing, "websocket");
  assert.equal(profile.path, "/voice");
  assert.equal(audio.encoding, "pcm_s16le");
  assert.equal(audio.channels, 1);
  assert.equal(audio.sample_rate_hz, 24000);
  const validate = validators();
  checkOpening(validate);
  checkText(validate);
  checkPcm(validate);
  console.log(
    `Voice v4: ${vectors.opening.length} openings, ${vectors.text.length} controls, ${vectors.bytes.length} byte limits, ${vectors.pcm.length} valid and ${vectors.invalid_pcm.length} invalid PCM, ${vectors.session.length} session cases`,
  );
}

module.exports = { validateRioVoiceV4Contract };
