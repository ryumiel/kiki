const assert = require("node:assert/strict");
const Ajv = require("ajv");
const addFormats = require("ajv-formats");
const { addNativeClientFormats } = require("./native-client-formats.cjs");
const schema = require("../../contracts/rio-voice-v3.schema.json");
const fixture = require("../../contracts/fixtures/rio-voice-v3.json");
const profile = require("../../contracts/rio-voice-v3.json");
const sharedSchema = require("../../contracts/rio-shared-conversation-v1.schema.json");
const sharedFixture = require("../../contracts/fixtures/rio-shared-conversation-v1.json");

const coreToolsSchema = require("../../contracts/core-tools-http.schema.json");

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

// Peer harnesses can pass the input_audio frames actually observed at this step.
function compareClientPcm(expected, frames) {
  const wanted = expected.runs
    ? samplesFromRuns(expected.runs)
    : Buffer.from(expected.pcm_base64, "base64");
  const chunks = [];
  let offset = expected.start_sample;
  for (const frame of frames) {
    assert.equal(frame.type, "input_audio");
    assert.equal(frame.operation_id, expected.operation_id);
    assert.equal(frame.utterance_id, expected.utterance_id);
    assert.equal(frame.start_sample, offset);
    const bytes = Buffer.from(frame.pcm_base64, "base64");
    assert.equal(bytes.toString("base64"), frame.pcm_base64);
    assert(bytes.length > 0 && bytes.length % 2 === 0);
    assert(bytes.length <= 2 * profile.audio.max_frame_samples);
    offset += bytes.length / 2;
    assert(offset <= profile.limits.max_utterance_samples);
    chunks.push(bytes);
  }
  assert(Buffer.concat(chunks).equals(wanted), "PCM content differs");
  return offset;
}

// Exercise the same capture oracle with two legal frame sizes.
function checkCapturedSpan(span, bytes, frameSamples, validateWire, name) {
  const frames = [];
  for (let pos = 0; pos < bytes.length; pos += 2 * frameSamples) {
    const frame = {
      type: "input_audio",
      operation_id: span.operation_id,
      utterance_id: span.utterance_id,
      start_sample: span.start_sample + pos / 2,
      pcm_base64: bytes
        .subarray(pos, pos + 2 * frameSamples)
        .toString("base64"),
    };
    validateWire("client", frame, true, name);
    frames.push(frame);
  }
  return compareClientPcm(span, frames);
}

function privateTaskText(text, limit) {
  return (
    text.isWellFormed() &&
    Buffer.byteLength(text, "utf8") <= limit &&
    !text.includes("\0")
  );
}

function validateRioVoiceV3Contract() {
  const ajv = new Ajv({ strict: true, allErrors: true });
  addFormats(ajv, ["uuid"]);
  addNativeClientFormats(ajv, profile);
  ajv.addFormat(
    "kiki-prompt-utf8",
    (text) =>
      Buffer.byteLength(text, "utf8") <= profile.limits.max_prompt_field_bytes,
  );
  ajv.addSchema(schema);
  ajv.addSchema(sharedSchema);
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
    contract = schema,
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
  assert.equal(profile.version, fixture.version);
  for (const test of fixture.wire_cases)
    validateWire(test.direction, test.message, test.valid, test.id);
  for (const { direction, line } of sharedFixture.invalid_feedback_unicode)
    validateWire(
      direction,
      JSON.parse(line),
      false,
      "invalid Feedback Unicode",
      sharedSchema,
    );
  for (const test of sharedFixture.wire_cases)
    validateWire(
      test.direction,
      test.message,
      test.valid,
      test.id,
      sharedSchema,
    );
  for (const scenario of fixture.scenarios) {
    let capture = [];
    let sent = 0;
    let overflow = false;
    let busy = false;
    for (const { input, expect } of scenario.steps) {
      if (input.local === "ptt_up") busy = false;
      if (!busy && input.capture_pcm_base64)
        capture.push(Buffer.from(input.capture_pcm_base64, "base64"));
      if (!busy && input.capture_runs)
        capture.push(samplesFromRuns(input.capture_runs));
      if (input.capture_runs || input.capture_pcm_base64) {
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
          checkCapturedSpan(
            span,
            bytes,
            bytes.length <= 2 * max ? 1 : max - 1,
            validateWire,
            scenario.id,
          );
          sent = checkCapturedSpan(span, bytes, max, validateWire, scenario.id);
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

module.exports = { compareClientPcm, validateRioVoiceV3Contract };
