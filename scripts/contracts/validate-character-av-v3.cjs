const assert = require("node:assert/strict");
const contract = require("../../contracts/character-av-v3.json");
const { audio } = require("../../contracts/rio-voice-v4.json");

function validateCharacterAVContract() {
  assert.equal(contract.protocol, "character-av/3");
  assert.equal(contract.transport, "WSS");
  assert.equal(contract.path, "/character-av/3");
  assert.equal(contract.max_text_bytes, 65535);
  assert.deepEqual(contract.binary, {
    sender: "rio",
    profile: "rio-voice-v4.json#/audio",
    kind: "output",
    stream_id: "output_id",
    sequence: ["context", "binary+", "output_done"],
  });
  assert.equal(audio.kind[contract.binary.kind], 2);

  const identity = ["operation_id", "output_id"];
  const timing = ["epoch", "audio_pts_ns"];
  const expected = new Map([
    ["open", ["rio", ["version", "session_id"]]],
    ["offer", ["publisher", ["sdp"]]],
    ["answer", ["rio", ["sdp"]]],
    ["ready", ["publisher", []]],
    ["state", ["rio", ["state"]]],
    ["context", ["rio", [...identity, "state"], ["intent"]]],
    ["playing", ["publisher", identity, timing]],
    ["output_done", ["rio", [...identity, "final_samples"], ["transcript"]]],
    ["drained", ["publisher", [...identity, "final_samples"], timing]],
    ["cancel", ["rio", identity]],
    ["cancelled", ["publisher", identity, ["epoch", "boundary_pts_ns"]]],
  ]);
  const examples = new Map();
  for (const { sender, required_example: m, optional } of contract.frames) {
    assert.ok(expected.has(m.type), `unexpected or duplicate ${m.type}`);
    const [from, fields, extensions = []] = expected.get(m.type);
    assert.equal(sender, from);
    assert.deepEqual(Object.keys(m).sort(), ["type", ...fields].sort());
    assert.deepEqual(optional, extensions);
    if (fields.includes("operation_id")) {
      assert.match(m.operation_id, /^[0-9a-f]{32}$/);
      assert.equal(m.output_id, 1);
    }
    if (fields.includes("sdp")) assert.match(m.sdp, /^v=0\r\n.*a=candidate:/);
    examples.set(m.type, m);
    expected.delete(m.type);
  }
  assert.equal(expected.size, 0, `missing frames: ${[...expected.keys()]}`);
  assert.equal(examples.get("open").version, 3);
  assert.match(examples.get("open").session_id, /^[0-9a-f]{32}$/);
  assert.equal(examples.get("state").state, "idle");
  assert.equal(examples.get("context").state, "speaking");
  for (const m of examples.values()) {
    if ("operation_id" in m)
      assert.equal(m.operation_id, examples.get("context").operation_id);
  }
  assert.equal(examples.get("output_done").final_samples, 1);
  assert.equal(examples.get("drained").final_samples, 1);
}

module.exports = { validateCharacterAVContract };
