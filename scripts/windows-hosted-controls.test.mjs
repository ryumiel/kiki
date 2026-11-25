import assert from "node:assert/strict";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  archiveResults,
  CONTROL_CASES,
  classifyCase,
  prebuildEvidence,
  runListenerIntegration,
} from "./windows-hosted-controls.mjs";

import {
  cacheObservation,
  diskObservation,
  saveObservation,
} from "./windows-hosted-observations.mjs";

test("Windows regressions invoke listener integration and reject failures", async () => {
  const calls = [];
  const run = async (...args) => {
    calls.push(args);
    return { status: 0, error: null, signal: null };
  };
  const env = { CI: "true" };
  await runListenerIntegration(run, "diagnostics", env);
  assert.deepEqual(calls[0][0].slice(1), [
    "run",
    "--config",
    "e2e/windows-listeners.config.ts",
  ]);
  assert.equal(calls[0][1], "diagnostics");
  assert.equal(calls[0][2], env);
  for (const failure of [
    { status: 1, error: null, signal: null },
    { status: null, error: "SPAWN_ERROR", signal: null },
    { status: null, error: null, signal: "SIGTERM" },
  ]) {
    await assert.rejects(
      runListenerIntegration(async () => failure, "diagnostics", env),
      /Windows listener integration failed/,
    );
  }
});

test("unwired Windows smoke source authenticates normal runtime and preserves owned cleanup", () => {
  const source = readFileSync(
    new URL("./windows-release-smoke.ps1", import.meta.url),
    "utf8",
  );
  // These are source-contract checks, not evidence of PowerShell/native
  // execution. In particular, readiness must precede success and cleanup
  // failure must override it before the required report is written.
  const obligations = [
    "$job.Start($Executable,",
    "if ($job.Wait(0))",
    "/health",
    "$body.status -ne 'ok'",
    "$body.uptime_seconds",
    "$unauthorized = $client.GetAsync($stateUrl)",
    "$unauthorized.StatusCode -ne 401",
    "$client.DefaultRequestHeaders.Authorization",
    "$authorized = $client.GetAsync($stateUrl)",
    "$authorized.StatusCode -ne 200",
    "$record.success = $true",
    "$job.Stop(); $record.cleanup",
    "$record.success = $false; $record.cleanup = 'failed'; throw",
    "$job.Dispose(); $client.Dispose()",
    "[IO.File]::WriteAllText((Join-Path $Diagnostics 'report.json')",
  ];
  let offset = 0;
  for (const obligation of obligations) {
    const found = source.indexOf(obligation, offset);
    assert.notEqual(found, -1, `Missing/incorrectly ordered: ${obligation}`);
    offset = found + obligation.length;
  }
  assert.match(source, /if \(Test-Path -LiteralPath \$Diagnostics\) \{ throw/);
  assert.match(source, /\[SmokeJob\]::new\(\)/);
  assert.match(source, /no graceful-exit claim/);
  assert.doesNotMatch(source, /Remove-Item|Stop-Process|taskkill/i);
});

test("Windows smoke initializes only desktop Integration aliases before launch", () => {
  const source = readFileSync(
    new URL("./windows-release-smoke.ps1", import.meta.url),
    "utf8",
  );
  assert.match(source, /'kiki-desktop\.exe', 'kiki-integration\.exe'/);
  const initialize = source.indexOf("$initializer.Start(");
  const launch = source.indexOf("$job.Start($Executable,");
  assert.ok(initialize >= 0 && initialize < launch);
  assert.match(source, /\$initializer\.Wait\(\$TimeoutSeconds \* 1000\)/);
  assert.match(source, /\$initializer\.ExitCode -ne 0/);
  assert.match(source, /\$initializer\.Stop\(\).*\$initializer\.Dispose\(\)/);
});

test("Windows smoke leaf has no Release build dependency or ambient child credentials", () => {
  const source = readFileSync(
    new URL("./windows-release-smoke.ps1", import.meta.url),
    "utf8",
  );
  const allowlist = source.match(/foreach \(\$name in @\(([^)]*)\)\)/)?.[1];
  assert.ok(allowlist, "Native child environment allowlist is required");
  assert.deepEqual(
    [...allowlist.matchAll(/'([^']+)'/g)].map((match) => match[1]),
    ["SystemRoot", "WINDIR", "PATH", "PATHEXT", "TEMP", "TMP"],
  );
  assert.match(source, /Resolve-Path -LiteralPath \$Executable/);
  assert.match(source, /\$environment\['KIKI_IPC_TOKEN'\] = \$token/);
  assert.doesNotMatch(source, /cargo\s+(?:build|test)|target[\\/]release/i);
  for (const path of ["ci.yml", "windows-qualification.yml"]) {
    const workflow = readFileSync(
      new URL(`../.github/workflows/${path}`, import.meta.url),
      "utf8",
    );
    assert.doesNotMatch(workflow, /windows-release-smoke\.ps1/);
  }
});

test("dev prebuild records actual compiler features/profile without claiming the Tauri launch artifact", () => {
  const target = join(tmpdir(), "kiki-prebuild-target");
  const artifact = {
    reason: "compiler-artifact",
    target: { name: "kiki-desktop", kind: ["bin"] },
    package_id: "kiki-desktop@fixture",
    executable: join(target, "debug/kiki-desktop.exe"),
    profile: { test: false, opt_level: "2" },
    features: ["default", "vosk-recognition"],
    fresh: false,
  };
  const observed = prebuildEvidence(JSON.stringify(artifact), target);
  assert.deepEqual(observed.features, artifact.features);
  assert.deepEqual(observed.profile, artifact.profile);
  assert.match(observed.meaning, /may rebuild/);
  for (const changed of [
    { executable: join(target, "../unowned.exe") },
    { profile: { test: true } },
    { features: undefined },
    { executable: undefined },
  ])
    assert.throws(() =>
      prebuildEvidence(JSON.stringify({ ...artifact, ...changed }), target),
    );
  assert.throws(() => prebuildEvidence("", target), /compiler artifact/);
  assert.throws(
    () =>
      prebuildEvidence(
        `${JSON.stringify(artifact)}\n${JSON.stringify(artifact)}`,
        target,
      ),
    /ambiguous/,
  );
});

test("negative diagnostics are preserved before a final positive leaves its receipt input in place", (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-control-archive-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const source = join(root, "results");
  const negative = join(root, "negative");
  const positive = join(root, "positive");
  mkdirSync(source);
  mkdirSync(negative);
  mkdirSync(positive);
  writeFileSync(join(source, "results.json"), "expected failure evidence");
  archiveResults(source, negative, false);
  assert.equal(existsSync(source), false);
  mkdirSync(source);
  writeFileSync(
    join(source, "results.json"),
    "final current positive evidence",
  );
  archiveResults(source, positive, true);
  assert.equal(
    readFileSync(join(source, "results.json"), "utf8"),
    "final current positive evidence",
  );
  assert.equal(
    readFileSync(join(negative, "desktop-results/results.json"), "utf8"),
    "expected failure evidence",
  );
  assert.throws(
    () => archiveResults(source, negative, true),
    /must not be overwritten/,
  );
  assert.equal(
    readFileSync(join(source, "results.json"), "utf8"),
    "final current positive evidence",
  );
});

function caseResult() {
  return {
    status: 1,
    signal: null,
    error: null,
    output: "Intentional native scenario failure",
    dataAbsent: true,
    profilesAbsent: true,
    sentinelPreserved: true,
    evidence: [
      { format: "kiki-native-process-evidence/v1", cleanup: "completed" },
    ],
    noOwnedProcesses: true,
    stats: { expected: 1, unexpected: 0, flaky: 0, skipped: 0 },
  };
}

test("expected nonzero is accepted only with the exact injection and owned cleanup", () => {
  const definition = CONTROL_CASES.find((row) => row.id === "assertion");
  assert.equal(classifyCase(definition, caseResult()), "expected-negative");
  for (const change of [
    { output: "compiler failed" },
    { status: 0 },
    { signal: "SIGTERM" },
    { error: "ENOENT" },
    { evidence: [] },
    {
      evidence: [
        { format: "kiki-native-process-evidence/v1", cleanup: "failed" },
      ],
    },
    { dataAbsent: false },
    { profilesAbsent: false },
    { sentinelPreserved: false },
    { noOwnedProcesses: false },
  ])
    assert.throws(() =>
      classifyCase(definition, { ...caseResult(), ...change }),
    );
});

test("occupied CDP cannot accept a native launch or foreign-listener contact", () => {
  const definition = CONTROL_CASES[0];
  const value = { ...caseResult(), evidence: [], output: definition.marker };
  assert.equal(classifyCase(definition, value), "expected-negative");
  assert.throws(() =>
    classifyCase(definition, { ...value, evidence: caseResult().evidence }),
  );
  assert.throws(() =>
    classifyCase(definition, { ...value, sentinelPreserved: false }),
  );
});

test("positive suite rejects empty/skipped/flaky cases independently of cache availability", () => {
  const definition = CONTROL_CASES.at(-1);
  const value = { ...caseResult(), status: 0, cache: { status: "degraded" } };
  assert.equal(classifyCase(definition, value), "positive");
  for (const stats of [
    { ...value.stats, expected: 0 },
    { ...value.stats, skipped: 1 },
    { ...value.stats, flaky: 1 },
    { ...value.stats, unexpected: 1 },
  ])
    assert.throws(() => classifyCase(definition, { ...value, stats }));
});

test("cache service failure and malformed statistics produce truthful degraded reports", () => {
  for (const result of [
    { status: 1, stdout: "", stderr: "cache storage denied" },
    { status: 0, stdout: "not JSON", stderr: "" },
    { status: 0, stdout: "[]", stderr: "" },
    { status: null, error: { code: "ENOENT" } },
  ]) {
    const report = cacheObservation(() => result, {});
    assert.equal(report.status, "degraded");
    assert.equal(report.statistics, undefined);
  }
  const parsed = cacheObservation(
    () => ({ status: 0, stdout: '{"cache_read_errors":3}' }),
    {},
  );
  assert.equal(parsed.status, "available");
  assert.equal(parsed.statistics.cache_read_errors, 3);
  assert.match(parsed.meaning, /assessed separately/);
});

test("cache diagnostic secrets are redacted without fabricating statistics", () => {
  const secret = "owned-test-secret-123";
  const report = cacheObservation(
    () => ({ status: 1, stderr: `denied ${secret}` }),
    { ACTIONS_RUNTIME_TOKEN: secret },
  );
  assert.equal(report.stderr, "denied [REDACTED]");
  assert.equal(report.status, "degraded");
});

test("required report writes remain fatal while disk observations preserve unknown state", (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-observation-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const report = cacheObservation(() => ({ status: 1 }), {});
  saveObservation(root, "cache.json", report);
  assert.equal(
    JSON.parse(readFileSync(join(root, "cache.json"))).status,
    "degraded",
  );
  const blocker = join(root, "file");
  writeFileSync(blocker, "existing file");
  assert.throws(() => saveObservation(blocker, "cache.json", report));
  assert.deepEqual(
    diskObservation(root, () => {
      throw Object.assign(new Error("unavailable"), { code: "EIO" });
    }),
    { status: "unknown", errorCode: "EIO" },
  );
  const disk = diskObservation(root, () => ({
    bsize: 4096n,
    bavail: 5n,
    blocks: 20n,
  }));
  assert.equal(disk.availableBytes, "20480");
  assert.match(disk.meaning, /not a resource sufficiency claim/);
});
