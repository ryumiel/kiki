import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { appendFileSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import {
  compareContexts,
  currentContext,
  validateContext,
} from "./ci-policy.mjs";

export const PLATFORMS = ["apple", "windows", "linux"];
const digest = (text) => createHash("sha256").update(text).digest("hex");
const hash = (v) => typeof v === "string" && /^[a-f0-9]{64}$/.test(v);
function exact(value, keys) {
  assert(value && typeof value === "object" && !Array.isArray(value));
  assert.deepEqual(
    Object.keys(value).sort(),
    [...keys].sort(),
    "Unknown/missing qualification fields",
  );
}

export function validateRequest(request) {
  exact(request, [
    "version",
    "context",
    "mode",
    "platforms",
    "run",
    "attempt",
    "workflow",
    "toolchain",
    "expectedTools",
  ]);
  assert.equal(request.version, 1);
  validateContext(request.context);
  assert.equal(request.context.event, "workflow_dispatch");
  assert(["manual", "release-candidate"].includes(request.mode));
  assert.deepEqual(
    request.platforms,
    request.mode === "release-candidate" ? PLATFORMS : [request.platforms[0]],
  );
  assert(request.platforms.every((p) => PLATFORMS.includes(p)));
  assert(/^[1-9]\d*$/.test(request.run));
  assert.equal(
    request.attempt,
    "1",
    "A new release is required for each attempt",
  );
  const file =
    request.mode === "release-candidate" ? "release" : request.platforms[0];
  assert.equal(
    request.workflow,
    `${request.context.repository}/.github/workflows/${file}-qualification.yml@${request.context.ref}`,
  );
  assert(hash(request.toolchain), "Toolchain input digest required");
  exact(request.expectedTools, ["rust", "node"]);
  assert(/^\d+\.\d+\.\d+$/.test(request.expectedTools.rust));
  assert(/^v\d+\.\d+\.\d+$/.test(request.expectedTools.node));
  return request;
}

export function authorizeRequest(value) {
  const {
    context,
    platform,
    mode,
    actor,
    owner,
    workflow,
    run,
    attempt,
    approvedHead,
    evidence,
    approvedEvidence,
    costReviewed,
    toolchain,
    expectedTools,
  } = value;
  assert(PLATFORMS.includes(platform));
  assert(
    mode === "release-candidate" || platform !== "linux",
    "Linux Release belongs to RC qualification",
  );
  assert(
    actor && actor === owner,
    "Only owner dispatch may allocate qualification",
  );
  assert.equal(costReviewed, "true", "Explicit bounded cost review required");
  assert.equal(
    approvedHead,
    context.sourceHead,
    "Released source head differs",
  );
  assert.equal(
    evidence,
    approvedEvidence,
    "Resource evidence differs from released snapshot",
  );
  assert(
    typeof evidence === "string" &&
      /^\d{4}-\d{2}-\d{2}T/.test(evidence) &&
      evidence.length <= 8192,
  );
  for (const field of ["sourceHead", "base", "head"])
    assert(
      evidence.includes(context[field]),
      `Resource evidence must bind ${field}`,
    );
  return validateRequest({
    version: 1,
    context,
    mode,
    platforms: mode === "release-candidate" ? PLATFORMS : [platform],
    run,
    attempt,
    workflow,
    toolchain,
    expectedTools,
  });
}

async function main() {
  const [command, platform] = process.argv.slice(2);
  assert.equal(command, "authorize", "Expected authorize <platform>");
  assert.equal(
    process.env.QUALIFICATION_MODE,
    "manual",
    "RC orchestration is unavailable in this policy slice",
  );
  const context = await currentContext();
  if (process.env.QUALIFICATION_CONTEXT)
    compareContexts(JSON.parse(process.env.QUALIFICATION_CONTEXT), context);
  const request = authorizeRequest({
    context,
    platform,
    mode: process.env.QUALIFICATION_MODE,
    actor: process.env.GITHUB_ACTOR,
    owner: process.env.GITHUB_REPOSITORY_OWNER,
    workflow: process.env.GITHUB_WORKFLOW_REF,
    run: process.env.GITHUB_RUN_ID,
    attempt: process.env.GITHUB_RUN_ATTEMPT,
    approvedHead: process.env.QUALIFICATION_APPROVED_HEAD,
    evidence: process.env.QUALIFICATION_EVIDENCE,
    approvedEvidence: process.env.QUALIFICATION_APPROVED_EVIDENCE,
    costReviewed: process.env.QUALIFICATION_COST_REVIEWED,
    expectedTools: {
      rust: /^channel = "([^"]+)"/m.exec(
        readFileSync("rust-toolchain.toml", "utf8"),
      )?.[1],
      node: `v${JSON.parse(readFileSync("package.json", "utf8")).volta.node}`,
    },
    toolchain: digest(
      Buffer.concat([
        readFileSync("rust-toolchain.toml"),
        readFileSync("package.json"),
      ]),
    ),
  });
  appendFileSync(
    process.env.GITHUB_OUTPUT,
    `request=${JSON.stringify(request)}\ncontext=${JSON.stringify(context)}\ncheckout_sha=${context.head}\n`,
  );
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
)
  await main();
