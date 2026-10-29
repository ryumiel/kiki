import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { runOwnedCommand } from "./apple-command.mjs";
import { nativeSmoke } from "./apple-native-smoke.mjs";
import {
  desktopTestArtifact,
  IGNORED,
  IOS_TARGET,
  MAC_TARGET,
  NATIVE_FAMILIES,
  parseTests,
  validateActivation,
  validateAppleTools,
  validateNativeResults,
} from "./apple-qualification.mjs";

test("qualification requires owner activation, fresh exact-head release and resource evidence", () => {
  const value = {
    event: "pull_request",
    actor: "owner",
    owner: "owner",
    label: "qualify-apple",
    head: "a".repeat(40),
    approvedHead: "a".repeat(40),
    evidence:
      "Dated included usage, bounded attempt cost and possible overage assessment",
  };
  assert.equal(validateActivation(value), true);
  for (const patch of [
    { event: "pull_request_target" },
    { actor: "other" },
    { owner: "" },
    { evidence: " " },
    { label: "other" },
    { approvedHead: "b".repeat(40) },
    { approvedHead: "" },
    { head: "" },
    { head: "0".repeat(40), approvedHead: "0".repeat(40) },
  ])
    assert.throws(() => validateActivation({ ...value, ...patch }));
  assert.equal(
    validateActivation({
      ...value,
      event: "workflow_dispatch",
      costReviewed: "true",
    }),
    true,
  );
  assert.throws(() =>
    validateActivation({
      ...value,
      event: "workflow_dispatch",
      costReviewed: "false",
    }),
  );
  assert.throws(() =>
    validateActivation({
      ...value,
      event: "workflow_dispatch",
      verified: "true",
    }),
  );
});

test("PR bootstrap cannot allocate qualification on publication or reuse manual evidence", () => {
  const workflow = readFileSync(
    new URL("../.github/workflows/apple-qualification.yml", import.meta.url),
    "utf8",
  );
  assert.match(workflow, /pull_request:\s*types: \[labeled\]/);
  assert.doesNotMatch(
    workflow,
    /pull_request_target|types:.*(?:opened|synchronize|reopened)/,
  );
  assert.match(workflow, /github.actor == github.repository_owner/);
  assert.match(
    workflow,
    /ACTIVATION_APPROVED_HEAD: \$\{\{ vars.APPLE_QUALIFICATION_HEAD \}\}/,
  );
  assert.match(
    workflow,
    /ACTIVATION_MANUAL_EVIDENCE: \$\{\{ inputs.resource_evidence \}\}/,
  );
  assert.match(
    workflow,
    /ACTIVATION_PR_EVIDENCE: \$\{\{ vars.APPLE_QUALIFICATION_RESOURCE_EVIDENCE \}\}/,
  );
  assert.match(
    workflow,
    /ACTIVATION_COST_REVIEWED: \$\{\{ inputs.cost_reviewed \}\}/,
  );
  assert.doesNotMatch(workflow, /zero_spend_verified/);
  assert.match(workflow, /needs: authorize/);
  assert.match(workflow, /permissions:\s*contents: read/);
});

const tools = () => ({
  platform: "darwin",
  arch: "arm64",
  xcode: "Xcode 26.3\nBuild version 17C",
  sdk: "26.2",
  runtimes: {
    runtimes: [
      {
        isAvailable: true,
        version: "26.0.1",
        identifier: "com.apple.CoreSimulator.SimRuntime.iOS-26-0",
      },
    ],
  },
  targets: `${MAC_TARGET}\n${IOS_TARGET}`,
  wrapper: "",
  workspaceWrapper: "",
});

test("preflight rejects wrong host, SDK, runtime, target and wrappers", () => {
  assert.equal(validateAppleTools(tools()).arch, "arm64");
  for (const patch of [
    { platform: "linux" },
    { arch: "x64" },
    { xcode: "Xcode 16.4" },
    { sdk: "18.5" },
    { runtimes: { runtimes: [] } },
    { targets: MAC_TARGET },
    { wrapper: "sccache" },
    { workspaceWrapper: "cache" },
  ])
    assert.throws(() => validateAppleTools({ ...tools(), ...patch }));
});

test("inventory and execution proof reject silently absent or ignored native tests", () => {
  const names = NATIVE_FAMILIES.map((family) => `${family}actual_case`);
  const ignored = Object.keys(IGNORED);
  const inventory = [...names, ...ignored];
  const output = [
    ...names.map((name) => `test ${name} ... ok`),
    ...ignored.map((name) => `test ${name} ... ignored, explicit owner`),
  ].join("\n");
  assert.equal(
    Object.keys(validateNativeResults(inventory, ignored, output)).length,
    inventory.length,
  );
  assert.equal(
    Object.keys(
      validateNativeResults(
        inventory,
        ignored,
        output.replace(" ... ok", " - should panic ... ok"),
      ),
    ).length,
    inventory.length,
  );
  assert.throws(() =>
    validateNativeResults(
      inventory,
      ignored,
      output.replace(" ... ok", " ... FAILED"),
    ),
  );
  assert.throws(() =>
    validateNativeResults(
      inventory,
      ignored,
      output.replace(" ... ok", " ... ignored"),
    ),
  );
  assert.throws(() =>
    validateNativeResults(
      inventory,
      ignored,
      output.split("\n").slice(1).join("\n"),
    ),
  );
  assert.throws(() => validateNativeResults(names.slice(1), [], output));
  assert.throws(() =>
    validateNativeResults(inventory, [...ignored, "unowned::test"], output),
  );
  assert.throws(() => parseTests("0 tests, 0 benchmarks"));
  assert.throws(() => parseTests("one: test\none: test"));
  assert.deepEqual(parseTests("one: test\n1 test, 0 benchmarks"), ["one"]);
});

test("Cargo discovery requires the executable binary test target", () => {
  const artifact = {
    reason: "compiler-artifact",
    target: { name: "kiki-desktop", kind: ["bin"] },
    profile: { test: true },
    executable: "/owned/desktop-test",
  };
  assert.equal(
    desktopTestArtifact(JSON.stringify(artifact)),
    artifact.executable,
  );
  for (const value of [
    { ...artifact, target: { name: "kiki_desktop_lib", kind: ["lib"] } },
    { ...artifact, profile: { test: false } },
    { ...artifact, executable: null },
  ])
    assert.throws(() => desktopTestArtifact(JSON.stringify(value)));
  assert.throws(() =>
    desktopTestArtifact(
      `${JSON.stringify(artifact)}\n${JSON.stringify(artifact)}`,
    ),
  );
});

test("command controller preserves failures and bounds a hung process", async () => {
  const directory = mkdtempSync(join(tmpdir(), "kiki-apple-command-test-"));
  const run = (name, source, timeoutMs = 2_000) =>
    runOwnedCommand(process.execPath, ["-e", source], {
      cwd: directory,
      env: { PATH: process.env.PATH },
      stdoutPath: join(directory, `${name}.stdout`),
      stderrPath: join(directory, `${name}.stderr`),
      timeoutMs,
    });
  assert.match(await run("pass", "console.log('observed')"), /observed/);
  await assert.rejects(
    run("fail", "console.error('failure retained'); process.exit(7)"),
    /command failed/,
  );
  assert.match(
    readFileSync(join(directory, "fail.stderr"), "utf8"),
    /failure retained/,
  );
  await assert.rejects(
    run("timeout", "setInterval(()=>{},100)", 100),
    /timed out/,
  );
  await assert.rejects(
    run(
      "descendant",
      "require('node:child_process').spawn(process.execPath,['-e','setInterval(()=>{},100)'],{stdio:'ignore'}).unref()",
    ),
    /owned descendants/,
  );
});

test("native smoke requires real health plus normal shutdown, and retains early-exit diagnostics", async () => {
  const diagnostics = mkdtempSync(join(tmpdir(), "kiki-apple-smoke-test-"));
  const source = `const http=require('node:http'); const server=http.createServer((req,res)=>{res.statusCode=req.url==='/v1/state'&&req.headers.authorization!=='Bearer '+process.env.KIKI_IPC_TOKEN?401:200;res.setHeader('content-type','application/json');res.end(JSON.stringify({status:'ok',uptime_seconds:1}));}); server.listen(Number(process.env.CORE_HTTP_PORT),'127.0.0.1');process.on('SIGINT',()=>server.close(()=>process.exit(0)));`;
  const result = await nativeSmoke({
    name: "normal",
    executable: process.execPath,
    args: ["-e", source],
    diagnostics,
    timeoutMs: 2_000,
  });
  assert.equal(result.success, true);
  assert.equal(result.authenticatedReadiness, true);
  await assert.rejects(
    nativeSmoke({
      name: "wrong-owner",
      executable: process.execPath,
      args: ["-e", source.replace("?401:200", "?200:200")],
      diagnostics,
      timeoutMs: 2_000,
    }),
    /reject unauthenticated/,
  );
  await assert.rejects(
    nativeSmoke({
      name: "early",
      executable: process.execPath,
      args: ["-e", "console.error('early diagnostic');process.exit(4)"],
      diagnostics,
      timeoutMs: 2_000,
    }),
    /Early exit/,
  );
  assert.match(
    readFileSync(join(diagnostics, "early.stderr.log"), "utf8"),
    /early diagnostic/,
  );
  await assert.rejects(
    nativeSmoke({
      name: "not-ready",
      executable: process.execPath,
      args: ["-e", "setInterval(()=>{},100)"],
      diagnostics,
      timeoutMs: 100,
    }),
    /readiness timed out/,
  );
  const cancel = setTimeout(() => process.emit("SIGTERM"), 100);
  try {
    await assert.rejects(
      nativeSmoke({
        name: "cancelled",
        executable: process.execPath,
        args: ["-e", "setInterval(()=>{},100)"],
        diagnostics,
        timeoutMs: 2_000,
      }),
      /Smoke cancelled/,
    );
  } finally {
    clearTimeout(cancel);
  }
});
