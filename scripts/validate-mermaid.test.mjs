import assert from "node:assert/strict";
import { test } from "node:test";
import {
  buildMmdcVersionInvocation,
  checkMmdcAvailable,
  formatMissingMmdcMessage,
} from "./validate-mermaid.mjs";

test("Mermaid CLI preflight uses local npx without install", () => {
  const invocation = buildMmdcVersionInvocation("npx-test");

  const args =
    process.platform === "win32" ? invocation.args.slice(4) : invocation.args;
  assert.deepEqual(args, ["--no-install", "mmdc", "--version"]);
});

test("Mermaid CLI preflight reports unavailable command as a single failure", () => {
  const result = checkMmdcAvailable("definitely-not-a-real-npx-binary");

  assert.equal(result.ok, false);
  assert.equal(typeof result.details, "string");
  assert.notEqual(result.details.trim(), "");
});

test("missing Mermaid CLI message is actionable and printed once", () => {
  const message = formatMissingMmdcMessage(
    "npm error could not determine executable to run",
  );

  assert.match(
    message,
    /Mermaid validation requires the local Mermaid CLI \(`mmdc`\)/,
  );
  assert.match(message, /Run `npm install` from the repository root/);
  assert.match(message, /uses `npx --no-install`/);
  assert.match(message, /could not determine executable to run/);
  assert.equal(message.match(/Mermaid validation requires/g).length, 1);
});
