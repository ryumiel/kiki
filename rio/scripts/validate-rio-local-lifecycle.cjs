const assert = require("node:assert/strict");
const schema = require("../../contracts/rio-local-lifecycle.schema.json");

function validateRioLocalLifecycleContract(ajv) {
  ajv.addSchema(schema);
  const client = ajv.getSchema(`${schema.$id}#/$defs/client-to-rio`);
  const service = ajv.getSchema(`${schema.$id}#/$defs/rio-to-client`);
  const instance = "123456789abcdeffedcba98765432100";
  const query = { type: "status", version: 1 };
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
}

module.exports = { validateRioLocalLifecycleContract };
