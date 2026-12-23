const assert = require("node:assert/strict");
const schema = require("../../contracts/rio-local-lifecycle.schema.json");
const pairing = require("../../contracts/rio-protected-pairing.schema.json");

function validateRioLocalLifecycleContract(ajv) {
  ajv.addSchema(schema);
  const client = ajv.getSchema(`${schema.$id}#/$defs/client-to-rio`);
  const serviceSchema = ajv.getSchema(`${schema.$id}#/$defs/rio-to-client`);
  const service = (message) =>
    serviceSchema(message) &&
    (message.type !== "status" ||
      message.state !== "ready" ||
      new Set(message.clients.map(({ id }) => id)).size ===
        message.clients.length);
  const instance = "123456789abcdeffedcba98765432100";
  const query = { type: "status", version: 1 };
  const startup = { type: "memorystartup", version: 1, instance };
  const results = [
    { id: "guide", code: "remote_differs" },
    { id: "notes", code: "unavailable" },
  ];
  const report = { ...startup, state: "complete", results };
  assert.ok(client(startup) && !service(startup));
  assert.ok(service(report) && !client(report));
  assert.ok(
    !service({ ...report, results: [{ id: "guide", code: "pulled" }] }),
  );
  for (const [state, min, max] of [
    ["pending", 0, 0],
    ["more", 512, 512],
    ["complete", 0, 512],
  ]) {
    for (const length of [0, 1, 511, 512, 513]) {
      const page = Array.from({ length }, (_, i) => ({
        id: `item_${i}`,
        code: "matches",
      }));
      assert.equal(
        service({ ...report, state, results: page }),
        length >= min && length <= max,
        `${state} with ${length} results`,
      );
    }
    for (const invalid of [null, {}, ""]) {
      assert.equal(service({ ...report, state, results: invalid }), false);
    }
  }
  assert.ok(
    !service({ ...report, results: [{ ...results[0], path: "private" }] }),
  );
  assert.ok(
    !service({ ...report, results: [{ id: "guide", code: "diagnostic" }] }),
  );
  const preview = {
    type: "status",
    version: 1,
    instance,
    state: "ready",
    address: "127.0.0.1:40000",
    listen: "127.0.0.1:0",
    provider: "deterministic",
    roster: "standalone",
    revision: "0",
    clients: [],
    impact: "Stopping Rio ends the conversation for everyone.",
  };
  const confirm = { type: "stop", version: 1, instance, revision: "0" };
  const change = { ...confirm, type: "waitroster" };
  assert.ok(client(change) && !service(change));
  assert.ok(!client({ ...change, revision: "01" }));
  assert.ok(!client({ ...change, instance: "unknown" }));
  assert.ok(!client({ ...change, id: "extra" }));
  assert.ok(!client({ type: change.type, version: 1, instance }));
  const retired = { type: "retired", version: 1, instance };
  assert.ok(
    client(query) && service(preview) && client(confirm) && service(retired),
  );
  assert.ok(
    !client(preview) &&
      !client(retired) &&
      !service(query) &&
      !service(confirm),
  );
  for (const provider of ["deterministic", "openai", "grok"]) {
    const protectedReady = { ...preview, provider, profile: "fixture" };
    assert.ok(service(protectedReady) && !client(protectedReady));
    assert.ok(!service({ ...protectedReady, profile: "INVALID" }));
  }
  assert.ok(service({ ...preview, provider: "openai" }));
  assert.ok(!service({ ...preview, provider: "grok" }));
  assert.ok(!service({ ...preview, provider: "unknown", profile: "fixture" }));
  const roster = Array.from({ length: 16 }, (_, index) => ({
    id: String(index + 1),
    label: index === 0 ? "Integration · Flight PC" : "Frontend · iPhone",
  }));
  const protectedRoster = { ...preview, profile: "fixture", revision: "16" };
  assert.ok(service({ ...protectedRoster, clients: roster }));
  assert.ok(!service({ ...protectedRoster, clients: [roster[0], roster[0]] }));
  assert.ok(
    !service({
      ...protectedRoster,
      clients: [roster[0], { ...roster[1], id: roster[0].id }],
    }),
  );
  assert.ok(
    !service({
      ...protectedRoster,
      clients: [{ id: "1", label: "Two\nlines" }],
    }),
  );
  assert.ok(
    !service({
      ...protectedRoster,
      clients: [...roster, { id: "17", label: "Additional observer" }],
    }),
  );
  for (const revision of ["0", "18446744073709551615"]) {
    assert.ok(
      client({ ...confirm, revision }) && service({ ...preview, revision }),
    );
  }
  for (const revision of ["001", "-1", "18446744073709551616"]) {
    assert.ok(
      !client({ ...confirm, revision }) && !service({ ...preview, revision }),
    );
  }
  for (const [limit, readyWith] of [
    [255, (address) => ({ ...preview, address })],
    [255, (listen) => ({ ...preview, listen })],
    [20, (id) => ({ ...preview, clients: [{ id, label: "Unpaired" }] })],
    [128, (label) => ({ ...preview, clients: [{ id: "1", label }] })],
  ]) {
    assert.ok(service(readyWith("😀".repeat(limit))));
    assert.ok(!service(readyWith("😀".repeat(limit + 1))));
  }
  for (const invalid of [
    { ...query, version: 2 },
    { ...query, type: "start" },
    { ...confirm, revision: null },
    { ...confirm, instance: "different" },
    { ...confirm, extra: true },
  ]) {
    assert.ok(!client(invalid), JSON.stringify(invalid));
  }
  for (const invalid of [
    { ...preview, state: "stopping" },
    { ...preview, roster: "unavailable" },
    { ...preview, clients: null },
    { ...preview, revision: undefined },
    { ...retired, address: preview.address },
  ]) {
    assert.ok(!service(invalid), JSON.stringify(invalid));
  }

  const issue = { type: "paircode", version: 1, instance };
  const invitation = {
    ...issue,
    address: preview.address,
    code: "2345-ABCD",
  };
  assert.ok(client(issue) && service(invitation));
  assert.ok(!client(invitation) && !service(issue));

  const pairList = { ...issue, type: "pairlist" };
  const id = Buffer.alloc(16, 1).toString("base64url");
  const installation = { id, device: "Example device", app: "Example app" };
  const listReply = {
    ...pairList,
    result: "listed",
    installations: [installation],
  };
  const revoke = { ...issue, type: "pairrevoke", id };
  assert.ok(client(pairList) && client(revoke) && service(listReply));
  assert.ok(service({ ...pairList, result: "unavailable" }));
  assert.ok(service({ ...listReply, installations: [] }));
  assert.ok(!service(pairList) && !service({ ...pairList, result: "listed" }));
  for (const result of ["revoked", "not-found", "unavailable"]) {
    assert.ok(service({ ...revoke, result }));
  }
  assert.ok(!client(listReply) && !service(revoke));
  assert.ok(!client({ ...revoke, id: `${id.slice(0, -1)}B` }));
  assert.ok(!service({ ...revoke, result: "ok" }));
  for (const key of ["code", "credential", "verifier"]) {
    const record = { ...installation, [key]: "unexpected" };
    assert.ok(!service({ ...listReply, installations: [record] }));
    assert.ok(!client({ ...revoke, [key]: "unexpected" }));
  }

  for (const [type, success, otherSuccess] of [
    ["coregrant", "granted", "revoked"],
    ["corerevoke", "revoked", "granted"],
  ]) {
    const frame = { ...revoke, type };
    assert.ok(client(frame) && !service(frame));
    assert.ok(!client({ ...frame, id: "device-name" }));
    for (const result of [success, "not-found", "unavailable"]) {
      const reply = { ...frame, result };
      assert.ok(service(reply) && !client(reply));
    }
    assert.ok(!service({ ...frame, result: otherSuccess }));
  }

  const lanStatus = { type: "lanstatus", version: 1, instance };
  const lanDisable = { ...lanStatus, type: "landisable" };
  const address = "192.168.77.2:17323";
  const lanEnable = { ...lanStatus, type: "lanenable", address };
  for (const frame of [lanStatus, lanDisable, lanEnable]) {
    assert.ok(client(frame) && !service(frame));
    const unavailable = { ...frame, result: "unavailable" };
    delete unavailable.address;
    assert.ok(service(unavailable) && !client(unavailable));
  }
  assert.ok(service({ ...lanStatus, result: "enabled", address }));
  assert.ok(service({ ...lanEnable, result: "enabled" }));
  assert.ok(service({ ...lanDisable, result: "disabled" }));
  assert.ok(!client({ ...lanStatus, address }));
  assert.ok(!client({ ...lanDisable, address }));
  assert.ok(!client({ ...lanStatus, type: "lanenable" }));
  assert.ok(!service({ ...lanDisable, result: "enabled", address }));
  assert.ok(!service({ ...lanStatus, result: "enabled" }));
  assert.ok(!service({ ...lanStatus, result: "disabled", address }));
  assert.ok(!service({ ...lanStatus, result: "unavailable", address }));
  assert.ok(!service({ ...lanStatus, type: "lanenable", result: "disabled" }));

  ajv.addSchema(pairing);
  const request = ajv.getSchema(`${pairing.$id}#/$defs/client-to-rio`);
  const result = ajv.getSchema(`${pairing.$id}#/$defs/rio-to-client`);
  const reconnect = {
    type: "reconnect",
    installation: Buffer.alloc(16, 1).toString("base64url"),
    credential: Buffer.alloc(32, 2).toString("base64url"),
  };
  const deviceid = Buffer.alloc(16, 4).toString("base64url");
  const enroll = {
    ...reconnect,
    type: "enroll",
    app: "Example app",
    device: "Example device",
    deviceid,
  };
  const confirmation = Buffer.alloc(32, 3).toString("base64url");
  const shareBytes = Buffer.alloc(65, 1);
  shareBytes[0] = 4;
  const share = shareBytes.toString("base64url");
  assert.ok(request(enroll) && request(reconnect));
  assert.ok(request({ type: "prove", share }));
  assert.ok(!request({ type: "prove", share: `${share}=` }));
  assert.ok(request({ type: "confirm", confirmation }));
  assert.ok(result({ type: "invitation", invitation: deviceid }));
  assert.ok(result({ type: "verify", share, confirmation }));
  assert.ok(result({ type: "confirm", status: "ok" }));
  assert.ok(result({ type: "reconnect", status: "ok" }));
  assert.ok(!request({ ...reconnect, secret: deviceid }));

  const deviceReconnect = ajv.getSchema(
    `${pairing.$id}#/$defs/device-reconnect`,
  );
  assert.ok(!deviceReconnect(reconnect));
  assert.ok(!request({ ...enroll, deviceid: undefined }));
  assert.ok(!request({ ...enroll, secret: deviceid, sequence: "1" }));
  for (const deviceAware of [enroll, { ...reconnect, deviceid }]) {
    assert.ok(request(deviceAware));
    assert.ok(!request({ ...deviceAware, deviceid: `${deviceid}=` }));
    assert.ok(
      !request({ ...deviceAware, deviceid: `${deviceid.slice(0, -1)}B` }),
    );
  }
  assert.ok(result({ type: "reconnect", status: "reenrollment_required" }));
  assert.ok(!result({ type: "enroll", status: "reenrollment_required" }));
  assert.ok(!result({ type: "confirm", status: "reenrollment_required" }));
}

module.exports = { validateRioLocalLifecycleContract };
