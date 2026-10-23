const assert = require("node:assert/strict");
const profile = require("../../contracts/remote-client-v2.json");
const shared = require("../../contracts/native-client-v2.json");

function validateRemoteClientContract() {
  assert.deepEqual(profile, {
    shared_profile: "native-client-v2.json",
    transport: "tcp_stream_ndjson",
    default_listen: "127.0.0.1:7202",
    allow_lan_value: "1",
    authentication: "none",
    encryption: "none",
    trust: "operator_managed_network",
  });
  // Shared wire authority is referenced, never forked into network constants.
  assert.equal(shared.version, 2);
  assert.equal(shared.audio.encoding, "pcm_s16le");
  assert.equal(shared.audio.channels, 1);
  assert.equal(shared.audio.sample_rate_hz, 24000);
  for (const value of [
    shared.audio.max_frame_samples,
    ...Object.values(shared.limits),
  ])
    assert(Number.isSafeInteger(value) && value > 0);
  console.log(
    "Remote-client binding validation passed (shared native-client v2).",
  );
}
module.exports = { validateRemoteClientContract };
