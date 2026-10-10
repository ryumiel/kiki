const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const Ajv = require("ajv");
const { addNativeClientFormats } = require("./native-client-formats.cjs");

const validateNativeClientContract = () => {
  const root = path.resolve(__dirname, "../../contracts");
  const load = (file) =>
    JSON.parse(fs.readFileSync(path.join(root, file), "utf8"));
  const profile = load("native-client-v2.json");
  const schema = load("native-client.schema.json");
  const fixtures = load("fixtures/native-client.json");
  assert.equal(profile.version, 2);
  assert.equal(profile.transport, "unix_stream_ndjson");
  assert.equal(profile.socket_relative_path, "runtime/rio-client/control.sock");
  // Darwin sun_path has 104 bytes; reserve one for the NUL terminator.
  assert.equal(profile.max_socket_path_bytes, 103);
  assert.equal(profile.audio.encoding, "pcm_s16le");
  assert.equal(profile.audio.channels, 1);
  assert.equal(profile.audio.sample_rate_hz, 24000);
  assert(Number.isSafeInteger(profile.audio.max_frame_samples));
  assert(profile.audio.max_frame_samples > 0);
  assert(
    Number.isSafeInteger(profile.limits.max_line_bytes) &&
      profile.limits.max_line_bytes > 0,
    "max_line_bytes must be a positive safe integer",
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
  for (const fixture of fixtures) {
    if (fixture.valid) {
      const lineBytes =
        Buffer.byteLength(JSON.stringify(fixture.message), "utf8") + 1;
      assert(
        lineBytes <= profile.limits.max_line_bytes,
        `${fixture.name}: ${lineBytes} bytes including LF exceeds max_line_bytes`,
      );
    }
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
  assert(
    validators.client({
      type: "hello",
      request_id: 1,
      version: profile.version,
    }),
    "Profile version must fit the hello envelope",
  );
  const snapshotSchema = variant("server", "outcomes_snapshot");
  assert.equal(
    snapshotSchema.properties.records.maxItems,
    profile.limits.outcome_capacity,
  );
  assert.deepEqual(
    variant("server", "outcome").properties.record,
    snapshotSchema.properties.records.items,
  );
  console.log(
    `Native-client contract validation passed: ${fixtures.length} fixtures.`,
  );
};

module.exports = { validateNativeClientContract };
