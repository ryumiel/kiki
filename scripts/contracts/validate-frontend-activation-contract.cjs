const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const Ajv2020 = require("ajv/dist/2020");

function validateFrontendActivationContract() {
  const schema = JSON.parse(
    fs.readFileSync(
      path.resolve(
        __dirname,
        "../../contracts/frontend-activation.schema.json",
      ),
      "utf8",
    ),
  );
  const validate = new Ajv2020({ strict: true }).compile(schema);
  const process_nonce = "01234567-89ab-4cde-8f01-23456789abcd";
  const request_id = "89abcdef-0123-4567-abcd-ef0123456789";
  const credential = `${process_nonce}.${request_id}`;
  const identity = { kind: "darwin", dev: 1, ino: 2 };
  const descriptor = {
    format_version: 1,
    process_nonce,
    credential,
    directory_identity: identity,
    endpoint_identity: identity,
  };
  const base = {
    protocol: "frontend-activation-v1",
    process_nonce,
    request_id,
  };
  const request = { ...base, type: "show", credential };
  const reply = { ...base, type: "result", status: "shown" };
  for (const valid of [
    descriptor,
    request,
    reply,
    { ...reply, status: "unavailable" },
  ]) {
    assert(validate(valid), JSON.stringify(validate.errors));
  }
  for (const invalid of [
    { ...descriptor, format_version: 2 },
    { ...descriptor, endpoint_identity: { ...identity, path: "/tmp/other" } },
    { ...request, type: "quit" },
    { ...request, credential: process_nonce },
    { ...request, request_id: request_id.toUpperCase() },
    { ...request, target: "integration" },
    { ...reply, credential },
    { ...reply, status: "queued" },
  ]) {
    assert(!validate(invalid));
  }
}

module.exports = { validateFrontendActivationContract };
