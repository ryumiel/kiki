import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  appendFileSync,
  copyFileSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import buildEvidence from "./apple-build-evidence.cjs";
import { validateContext as validateHistoricalContext } from "./ci-policy.mjs";

export const PLATFORMS = ["apple", "windows", "linux"];
const digest = (text) => createHash("sha256").update(text).digest("hex");
const sha = (v) =>
  typeof v === "string" && /^[a-f0-9]{40}$/.test(v) && !/^0+$/.test(v);
const hash = (v) => typeof v === "string" && /^[a-f0-9]{64}$/.test(v);
function exact(value, keys) {
  assert(value && typeof value === "object" && !Array.isArray(value));
  assert.deepEqual(
    Object.keys(value).sort(),
    [...keys].sort(),
    "Unknown/missing qualification fields",
  );
}

function validateQualificationContext(context) {
  exact(context, ["event", "repository", "ref", "qualified_commit_sha"]);
  assert.equal(context.event, "workflow_dispatch");
  assert.equal(context.ref, "refs/heads/main");
  assert(/^[\w.-]+\/[\w.-]+$/.test(context.repository));
  assert(
    sha(context.qualified_commit_sha),
    "Expected full qualified commit SHA",
  );
}

function resolveQualificationTarget(target, dispatchSha, git) {
  assert(sha(dispatchSha));
  assert.equal(
    git("rev-parse", "HEAD"),
    dispatchSha,
    "Dispatch checkout differs",
  );
  assert(
    target && target.trim() === target,
    "Missing or malformed qualification target",
  );
  const isObjectId = /^[0-9a-f]{40}$/i.test(target);
  let revision = target.toLowerCase();
  if (!isObjectId) {
    revision = target.startsWith("refs/tags/") ? target : `refs/tags/${target}`;
    git("check-ref-format", revision);
    revision = git("show-ref", "--verify", "--hash", revision);
  }
  const commit = git(
    "rev-parse",
    "--verify",
    "--end-of-options",
    `${revision}^{commit}`,
  );
  if (isObjectId) assert.equal(commit, revision, "Expected a commit object");
  git("merge-base", "--is-ancestor", commit, dispatchSha);
  return commit;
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
  if (request.version === 1) validateHistoricalContext(request.context);
  else {
    assert.equal(request.version, 2);
    validateQualificationContext(request.context);
  }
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
    context.qualified_commit_sha,
    "Released commit differs",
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
  assert(
    evidence.split(/[^a-fA-F0-9]+/).includes(context.qualified_commit_sha),
    "Resource evidence must bind qualified commit",
  );
  return validateRequest({
    version: 2,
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

export function validateReceipt(request, platform, receipt) {
  validateRequest(request);
  assert(request.platforms.includes(platform));
  const historical = request.version === 1;
  const commitField = historical ? "checkout" : "qualified_commit_sha";
  exact(receipt, [
    "version",
    "request",
    "platform",
    commitField,
    "completed",
    "profile",
    "tools",
    "workloads",
    "files",
  ]);
  assert.equal(receipt.version, request.version);
  assert.deepEqual(
    receipt.request,
    request,
    "Stale/mismatched qualification request",
  );
  assert.equal(receipt.platform, platform);
  const expected = historical
    ? request.context.head
    : request.context.qualified_commit_sha;
  assert.equal(receipt[commitField], expected, "Candidate checkout differs");
  assert.equal(receipt.completed, true, "Incomplete qualification");
  assert.equal(
    receipt.profile,
    request.mode === "release-candidate" ? "release" : "dev/debug",
  );
  exact(receipt.tools, ["rust", "node", "host"]);
  assert(
    receipt.tools.rust.startsWith(`rustc ${request.expectedTools.rust} `),
    "Rust toolchain differs",
  );
  assert.equal(
    receipt.tools.node,
    request.expectedTools.node,
    "Node toolchain differs",
  );
  assert.equal(
    receipt.tools.host,
    platform === "apple"
      ? "aarch64-apple-darwin"
      : platform === "linux"
        ? "x86_64-unknown-linux-gnu"
        : "x86_64-pc-windows-msvc",
  );
  const required =
    platform === "linux"
      ? ["linux-release"]
      : platform === "apple"
        ? ["apple-native"]
        : ["windows-desktop-e2e"];
  if (request.mode === "release-candidate" && platform !== "linux")
    required.push(`${platform}-release`);
  assert.deepEqual(Object.keys(receipt.workloads).sort(), required.sort());
  for (const result of Object.values(receipt.workloads))
    assert.equal(result, "success");
  assert(
    Array.isArray(receipt.files) && receipt.files.length > 0,
    "Required proof is missing",
  );
  const seen = new Set();
  for (const f of receipt.files) {
    exact(f, ["path", "sha256", "bytes"]);
    assert(
      typeof f.path === "string" &&
        f.path &&
        !f.path.startsWith("/") &&
        !f.path.includes("\\") &&
        !f.path.split("/").includes(".."),
    );
    assert(!seen.has(f.path));
    seen.add(f.path);
    assert(hash(f.sha256) && Number.isSafeInteger(f.bytes) && f.bytes > 0);
  }
  return receipt;
}

export function qualificationGate(request, needs, receipts) {
  validateRequest(request);
  assert.equal(
    request.version,
    2,
    "Current qualification requires a single commit",
  );
  for (const platform of request.platforms) {
    assert.equal(
      needs[platform]?.result,
      "success",
      `${platform}: required success`,
    );
    validateReceipt(request, platform, receipts[platform]);
  }
  return true;
}

export function verifyFiles(root, receipt) {
  for (const file of receipt.files) {
    const bytes = readFileSync(join(root, file.path));
    assert.equal(bytes.length, file.bytes, "Evidence length differs");
    assert.equal(digest(bytes), file.sha256, "Evidence digest differs");
  }
}

export function workloadProof(platform, report, nativeEvidence = []) {
  if (platform === "linux") {
    assert.equal(report.completed, true);
    assert.equal(report.platform, "linux");
    assert.equal(report.profile, "release");
    assert(report.artifacts.length > 0);
    assert(
      report.smokes.length === 2 &&
        report.smokes.every((s) => s.success === true),
    );
  } else if (platform === "apple") {
    assert.equal(report.completed, true, "Apple workload incomplete");
    assert.equal(report.laneQualified, true, "Apple native proof missing");
    assert.equal(report.appleCoverage?.laneQualified, true);
  } else {
    assert(report.stats?.expected > 0, "Native E2E executed no scenarios");
    for (const key of ["unexpected", "flaky", "skipped"])
      assert.equal(report.stats[key], 0, `Native E2E ${key}`);
    assert(nativeEvidence.length > 0, "Missing owned native cleanup evidence");
    for (const record of nativeEvidence) {
      assert.equal(record.format, "kiki-native-process-evidence/v1");
      assert.equal(
        record.cleanup,
        "completed",
        "Native cleanup did not complete",
      );
    }
  }
  return true;
}

export const WINDOWS_CONTROL_IDS = [
  "windows-regressions",
  "occupied-cdp",
  "startup",
  "assertion",
  "teardown",
  "positive",
];

export function validateWindowsControls(checkout, evidence) {
  const { report, cache, before, after, afterPrebuild } = evidence;
  assert.equal(report.checkout, checkout, "Hosted controls candidate differs");
  assert.equal(report.completed, true, "Hosted controls incomplete");
  validateDesktopPrebuild(checkout, report.prebuild);
  assert.deepEqual(
    report.cases.map((c) => c.id),
    WINDOWS_CONTROL_IDS,
    "Required hosted cases missing, reordered or duplicated",
  );
  for (const record of report.cases) {
    const expected =
      record.id === "windows-regressions"
        ? "passed"
        : record.id === "positive"
          ? "positive"
          : "expected-negative";
    assert.equal(
      record.outcome,
      expected,
      `Hosted control ${record.id} failed`,
    );
    if (record.id !== "windows-regressions") {
      assert(Number.isInteger(record.exitCode));
      assert(
        record.id === "positive"
          ? record.exitCode === 0
          : record.exitCode !== 0,
      );
      assert.equal(
        record.cleanup,
        record.id === "occupied-cdp"
          ? "refused before native root; absent data"
          : "completed; independently observed process exit and absent data/profile",
        "Hosted control cleanup missing",
      );
    }
  }
  assert(
    ["available", "degraded"].includes(cache.status),
    "Malformed cache observation",
  );
  if (cache.status === "degraded")
    assert.equal(
      cache.statistics,
      undefined,
      "Degraded cache cannot invent statistics",
    );
  else
    assert(
      cache.statistics &&
        typeof cache.statistics === "object" &&
        !Array.isArray(cache.statistics),
    );
  for (const disk of [before, afterPrebuild, after]) {
    assert(
      ["observed", "unknown"].includes(disk.status),
      "Malformed disk observation",
    );
    if (disk.status === "unknown")
      assert(typeof disk.errorCode === "string" && disk.errorCode);
    else
      for (const key of ["availableBytes", "totalBytes"])
        assert(/^\d+$/.test(disk[key]));
  }
  assert(
    typeof report.limitation === "string" &&
      report.limitation.includes("No real console Ctrl+C"),
    "Console evidence limitation missing",
  );
  return true;
}

export function validateDesktopPrebuild(checkout, report) {
  assert.equal(report.checkout, checkout, "Prebuild candidate differs");
  assert.equal(report.completed, true, "Desktop prebuild incomplete");
  assert.equal(report.requestedProfile, "dev (default cargo build)");
  assert.equal(
    report.targetExistedBefore,
    false,
    "Cold prebuild adopted previous target output",
  );
  assert.equal(report.exitCode, 0);
  assert.deepEqual(report.command, [
    "cargo",
    "build",
    "--locked",
    "-p",
    "kiki-desktop",
    "--bin",
    "kiki-desktop",
    "--message-format=json",
  ]);
  assert(
    typeof report.artifact.package === "string" && report.artifact.package,
    "Prebuild package identity missing",
  );
  assert.equal(report.artifact.profile.test, false);
  assert.equal(report.artifact.profile.opt_level, "0");
  assert(report.artifact.features.includes("default"));
  assert.equal(
    resolve(report.artifact.executable),
    resolve(report.target, "debug/kiki-desktop.exe"),
  );
  assert.equal(resolve(report.target), resolve(report.cwd, "target"));
  assert.match(report.rust, /^host: x86_64-pc-windows-msvc$/m);
  assert(typeof report.cargo === "string" && report.cargo.startsWith("cargo "));
  assert.equal(report.linker, "link.exe");
  const elapsed = Date.parse(report.finishedAt) - Date.parse(report.startedAt);
  assert(
    Number.isFinite(elapsed) && elapsed >= 0,
    "Prebuild timing missing or inconsistent",
  );
  return true;
}

function windowsControlFiles(directory, checkout) {
  const controls = join(directory, "controls");
  const names = [
    "report.json",
    "windows-sccache.json",
    "disk-before-controls.json",
    "disk-after-controls.json",
    "disk-after-prebuild.json",
  ];
  const files = names.map((name) => join(controls, name));
  const [report, cache, before, after, afterPrebuild] = files.map((path) =>
    JSON.parse(readFileSync(path, "utf8")),
  );
  validateWindowsControls(checkout, {
    report,
    cache,
    before,
    after,
    afterPrebuild,
  });
  const buildOutput = ["stdout.log", "stderr.log"]
    .map((name) =>
      readFileSync(join(controls, "desktop-prebuild", name), "utf8"),
    )
    .join("\n");
  const captured = buildEvidence.captureCargoOutput(buildOutput);
  const products = captured.compilerMessages
    .split("\n")
    .map((line) => JSON.parse(line))
    .filter(
      (row) =>
        row.reason === "compiler-artifact" &&
        row.target?.name === "kiki-desktop" &&
        row.target.kind.includes("bin"),
    );
  assert.equal(
    products.length,
    1,
    "Archived prebuild compiler product missing/ambiguous",
  );
  const actual = products[0];
  for (const [field, value] of Object.entries({
    package: actual.package_id,
    executable: actual.executable,
    profile: actual.profile,
    features: actual.features,
    fresh: actual.fresh,
  }))
    assert.deepEqual(
      report.prebuild.artifact[field],
      value,
      `Archived prebuild ${field} differs`,
    );

  for (const id of ["desktop-prebuild", ...WINDOWS_CONTROL_IDS]) {
    const path = join(controls, id);
    const logs = ["stdout.log", "stderr.log"].map((name) => join(path, name));
    assert(
      logs.some((file) => readFileSync(file).length > 0),
      "Hosted control diagnostics empty",
    );
    for (const file of logs) if (readFileSync(file).length) files.push(file);
    const archive = join(path, "desktop-results");
    if (
      id !== "desktop-prebuild" &&
      id !== "windows-regressions" &&
      id !== "occupied-cdp"
    ) {
      const entries = readdirSync(archive);
      assert(
        entries.includes("native-endpoints.json"),
        "Archived endpoint proof missing",
      );
      assert(
        entries.some((name) => /^native-process-evidence-.*\.json$/.test(name)),
        "Archived cleanup proof missing",
      );
      for (const name of entries.filter((name) => name.endsWith(".json")))
        files.push(join(archive, name));
    }
  }
  return files;
}

export function authorizeQualification(platform, env, run = execFileSync) {
  const git = (...args) => run("git", args, { encoding: "utf8" }).trimEnd();
  const shared = env.QUALIFICATION_CONTEXT
    ? JSON.parse(env.QUALIFICATION_CONTEXT)
    : undefined;
  if (shared) validateQualificationContext(shared);
  const context = {
    event: env.GITHUB_EVENT_NAME,
    repository: env.GITHUB_REPOSITORY,
    ref: env.GITHUB_REF,
    qualified_commit_sha: resolveQualificationTarget(
      shared?.qualified_commit_sha ?? env.QUALIFICATION_TARGET,
      env.GITHUB_SHA,
      git,
    ),
  };
  validateQualificationContext(context);
  if (shared) assert.deepEqual(shared, context);
  const readCandidate = (file) =>
    run("git", ["show", `${context.qualified_commit_sha}:${file}`]);
  const rustToolchain = readCandidate("rust-toolchain.toml");
  const manifest = readCandidate("package.json");
  return authorizeRequest({
    context,
    platform,
    mode: env.QUALIFICATION_MODE,
    actor: env.GITHUB_ACTOR,
    owner: env.GITHUB_REPOSITORY_OWNER,
    workflow: env.GITHUB_WORKFLOW_REF,
    run: env.GITHUB_RUN_ID,
    attempt: env.GITHUB_RUN_ATTEMPT,
    approvedHead: env.QUALIFICATION_APPROVED_HEAD,
    evidence: env.QUALIFICATION_EVIDENCE,
    approvedEvidence: env.QUALIFICATION_APPROVED_EVIDENCE,
    costReviewed: env.QUALIFICATION_COST_REVIEWED,
    expectedTools: {
      rust: /^channel = "([^"]+)"/m.exec(rustToolchain.toString())?.[1],
      node: `v${JSON.parse(manifest).volta.node}`,
    },
    toolchain: digest(Buffer.concat([rustToolchain, manifest])),
  });
}

export function writeQualificationReceipt(
  request,
  platform,
  directory,
  { cwd = process.cwd(), run = execFileSync } = {},
) {
  validateRequest(request);
  assert.equal(request.version, 2);
  assert(request.platforms.includes(platform));
  const checkout = run("git", ["rev-parse", "HEAD"], {
    cwd,
    encoding: "utf8",
  }).trim();
  const source =
    platform === "apple"
      ? join(directory, "workload/report.json")
      : platform === "linux"
        ? join(directory, "release/report.json")
        : join(cwd, "desktop/test-results/results.json");
  const cleanupPaths =
    platform === "windows"
      ? readdirSync(join(cwd, "desktop/test-results"))
          .filter((f) => /^native-process-evidence-.*\.json$/.test(f))
          .map((f) => join(cwd, "desktop/test-results", f))
      : [];
  const report = JSON.parse(readFileSync(source, "utf8"));
  workloadProof(
    platform,
    report,
    cleanupPaths.map((p) => JSON.parse(readFileSync(p, "utf8"))),
  );
  if (platform !== "windows") assert.equal(report.checkout, checkout);
  else {
    const inventory = JSON.parse(
      readFileSync(join(cwd, "desktop/e2e/scenarios.json"), "utf8"),
    );
    assert(inventory.version === 1 && inventory.scenarios.length > 0);
    assert.equal(
      report.stats.expected,
      inventory.scenarios.length,
      "Final native suite differs from fixed scenario inventory",
    );
  }
  mkdirSync(directory, { recursive: true });
  const root = join(directory, "proof");
  mkdirSync(root); // Exclusive: previous receipt cannot supply current proof.
  const files = [];
  const inputs = [source, ...cleanupPaths];
  if (platform === "windows") {
    inputs.push(...windowsControlFiles(directory, checkout));
    assert.equal(
      run("git", ["diff", "HEAD", "--name-only"], {
        cwd,
        encoding: "utf8",
      }),
      "",
      "Native qualification changed tracked inputs",
    );
  }
  const workloads = {
    [platform === "linux"
      ? "linux-release"
      : platform === "apple"
        ? "apple-native"
        : "windows-desktop-e2e"]: "success",
  };
  if (request.mode === "release-candidate" && platform !== "linux") {
    const releasePath = join(directory, "release/report.json");
    const release = JSON.parse(readFileSync(releasePath, "utf8"));
    assert.equal(release.completed, true, "Release workload incomplete");
    assert.equal(release.checkout, checkout);
    assert.equal(release.platform, platform);
    assert.equal(release.profile, "release");
    assert(release.artifacts.length > 0 && release.smokes.length > 0);
    assert(release.smokes.every((smoke) => smoke.success === true));
    inputs.push(releasePath);
    workloads[`${platform}-release`] = "success";
  }
  for (const [i, path] of inputs.entries()) {
    const controlSuffix =
      platform === "windows"
        ? relative(join(directory, "controls"), resolve(path))
        : "";
    const leaf =
      controlSuffix &&
      !isAbsolute(controlSuffix) &&
      !controlSuffix.split(/[\\/]/).includes("..")
        ? `controls/${controlSuffix.replaceAll("\\", "/")}`
        : `evidence-${i}.json`;
    mkdirSync(dirname(join(root, leaf)), { recursive: true });
    copyFileSync(path, join(root, leaf));
    const bytes = readFileSync(path);
    files.push({ path: leaf, bytes: bytes.length, sha256: digest(bytes) });
  }
  const rust = run("rustc", ["-vV"], { cwd, encoding: "utf8" });
  const receipt = {
    version: 2,
    request,
    platform,
    qualified_commit_sha: checkout,
    completed: true,
    profile: request.mode === "release-candidate" ? "release" : "dev/debug",
    tools: {
      rust,
      node: process.version,
      host: /^host: (.+)$/m.exec(rust)?.[1],
    },
    workloads,
    files,
  };
  validateReceipt(request, platform, receipt);
  writeFileSync(
    join(root, "receipt.json"),
    `${JSON.stringify(receipt, null, 2)}\n`,
    { flag: "wx" },
  );
}

export function verifyQualificationArtifacts(request, directory, needs) {
  validateRequest(request);
  const receipts = {};
  for (const p of request.platforms) {
    const root = resolve(directory, p);
    receipts[p] = JSON.parse(readFileSync(join(root, "receipt.json"), "utf8"));
    validateReceipt(request, p, receipts[p]);
    verifyFiles(root, receipts[p]);
  }
  qualificationGate(request, needs, receipts);
}

async function main() {
  const [command, platform, directory] = process.argv.slice(2);
  if (command === "authorize") {
    const request = authorizeQualification(platform, process.env);
    const { context } = request;
    appendFileSync(
      process.env.GITHUB_OUTPUT,
      `request=${JSON.stringify(request)}\ncontext=${JSON.stringify(context)}\nqualified_commit_sha=${context.qualified_commit_sha}\n`,
    );
  } else if (command === "receipt") {
    const request = JSON.parse(process.env.QUALIFICATION_REQUEST);
    writeQualificationReceipt(request, platform, directory);
  } else if (command === "gate") {
    const request = JSON.parse(process.env.QUALIFICATION_REQUEST);
    verifyQualificationArtifacts(
      request,
      platform,
      JSON.parse(process.env.QUALIFICATION_NEEDS),
    );
    console.log(
      `Qualified ${request.mode} candidate ${request.context.qualified_commit_sha}: ${request.platforms.join(", ")}`,
    );
  } else
    throw new Error("Expected authorize <platform> or gate <download-root>");
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
)
  await main();
