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
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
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

const workspace = fileURLToPath(new URL("../", import.meta.url)).replace(
  /\/$/,
  "",
);
const resources = [
  "contracts/intents/_grammar_tokens.json",
  "contracts/intents/_recipient_map.json",
  ...["atc", "awacs", "carrier", "flight", "groundcrew", "jtac", "tanker"].map(
    (name) => `contracts/intents/common/${name}.json`,
  ),
  "contracts/intents/f-14/jester.json",
];

// Copy only the bounded runtime inputs; these fixtures contain no checkout or user data.
function resourceFixture() {
  const fixture = mkdtempSync(join(tmpdir(), "kiki-apple-input-test-"));
  mkdirSync(join(fixture, "rio"));
  for (const resource of resources) {
    mkdirSync(dirname(join(fixture, resource)), { recursive: true });
    writeFileSync(
      join(fixture, resource),
      readFileSync(join(workspace, resource)),
    );
  }
  return fixture;
}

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
    workspace,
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
      workspace,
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
      workspace,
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
      workspace,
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
        workspace,
        timeoutMs: 2_000,
      }),
      /Smoke cancelled/,
    );
  } finally {
    clearTimeout(cancel);
  }
  for (const name of [
    "normal",
    "wrong-owner",
    "early",
    "not-ready",
    "cancelled",
  ]) {
    const record = JSON.parse(
      readFileSync(join(diagnostics, `${name}.json`), "utf8"),
    );
    assert.throws(() => process.kill(-record.pid, 0), { code: "ESRCH" });
    assert.match(record.cleanup, /Owned process group absent/);
    assert.doesNotMatch(JSON.stringify(record), /KIKI_IPC_TOKEN|Bearer/);
  }
});

test("native smoke discovers checkout resources while each attempt owns private mutable state", async () => {
  const diagnostics = mkdtempSync(join(tmpdir(), "kiki-apple-discovery-test-"));
  const source = `
    const fs = require('node:fs');
    const path = require('node:path');
    const assert = require('node:assert/strict');
    assert(fs.statSync('rio').isDirectory());
    const resources = ${JSON.stringify(resources)};
    for (const resource of resources) JSON.parse(fs.readFileSync(resource, 'utf8'));
    fs.writeFileSync(path.join(process.env.HOME, 'home-probe'), 'private');
    fs.writeFileSync(path.join(process.env.KIKI_DATA_DIR, 'data-probe'), 'private');
    console.log(JSON.stringify({cwd:process.cwd(), home:process.env.HOME, data:process.env.KIKI_DATA_DIR, endpoints:[process.env.CORE_WS_PORT,process.env.CORE_HTTP_PORT,process.env.CORE_AUDIO_WS_PORT].map(Number), resources}));
    const server = require('node:http').createServer((req,res)=>{
      res.statusCode=req.url==='/v1/state' && req.headers.authorization!=='Bearer '+process.env.KIKI_IPC_TOKEN?401:200;
      res.end(JSON.stringify({status:'ok',uptime_seconds:1}));
    });
    server.listen(Number(process.env.CORE_HTTP_PORT),'127.0.0.1');
    process.on('SIGINT',()=>server.close(()=>process.exit(0)));
  `;
  const attempts = [];
  const callerDirectory = process.cwd();
  process.chdir(diagnostics);
  try {
    for (const name of ["discovery-one", "discovery-two"]) {
      const result = await nativeSmoke({
        name,
        executable: process.execPath,
        args: ["-e", source],
        workspace,
        diagnostics,
        timeoutMs: 2000,
      });
      const observed = JSON.parse(
        readFileSync(join(diagnostics, `${name}.stdout.log`), "utf8"),
      );
      assert.equal(observed.cwd, workspace);
      assert.deepEqual(observed.resources, resources);
      assert.deepEqual(observed.endpoints, Object.values(result.endpoints));
      assert.equal(observed.home, result.allocation);
      assert.equal(observed.data, join(result.allocation, "data"));
      assert.notEqual(observed.home, process.env.HOME);
      assert.notEqual(observed.home, workspace);
      assert.equal(
        readFileSync(join(observed.home, "home-probe"), "utf8"),
        "private",
      );
      assert.equal(
        readFileSync(join(observed.data, "data-probe"), "utf8"),
        "private",
      );
      assert.throws(() => process.kill(-result.pid, 0), { code: "ESRCH" });
      attempts.push(result);
    }
  } finally {
    process.chdir(callerDirectory);
  }
  assert.notEqual(attempts[0].allocation, attempts[1].allocation);
  assert.equal(
    new Set(attempts.flatMap((attempt) => Object.values(attempt.endpoints)))
      .size,
    6,
  );
});

test("invalid checkout context rejects before launching a child", async () => {
  const diagnostics = mkdtempSync(join(tmpdir(), "kiki-apple-rejection-test-"));
  const marker = join(diagnostics, "launched");
  const fixtures = [];
  for (const missing of ["rio", ...resources]) {
    const fixture = resourceFixture();
    fixtures.push({ workspace: fixture, missing });
    rmSync(join(fixture, missing), { recursive: true });
  }
  for (const [index, value] of [undefined, "", ".", join(diagnostics, "absent")]
    .map((value) => ({ workspace: value }))
    .concat(fixtures)
    .entries()) {
    await assert.rejects(
      nativeSmoke({
        name: `invalid-${index}`,
        executable: process.execPath,
        args: [
          "-e",
          `require('node:fs').writeFileSync(${JSON.stringify(marker)}, 'launched')`,
        ],
        workspace: value.workspace,
        diagnostics,
        timeoutMs: 100,
      }),
      (error) => {
        assert.match(error.message, /workspace|resource/i);
        if (value.missing)
          assert(
            error.message.includes(
              value.missing.replace("contracts/intents/", ""),
            ),
            error.message,
          );
        return true;
      },
    );
    assert.equal(existsSync(marker), false);
    assert.equal(existsSync(join(diagnostics, `invalid-${index}.json`)), false);
  }
});

test("runtime input fixtures preserve valid contents and reject one corrupted resource before spawn", async (t) => {
  const diagnostics = mkdtempSync(
    join(tmpdir(), "kiki-apple-validation-test-"),
  );
  const baseline = resourceFixture();
  for (const resource of resources)
    assert.deepEqual(
      readFileSync(join(baseline, resource)),
      readFileSync(join(workspace, resource)),
    );
  const source = `
    const server=require('node:http').createServer((req,res)=>{
      res.statusCode=req.url==='/v1/state'&&req.headers.authorization!=='Bearer '+process.env.KIKI_IPC_TOKEN?401:200;
      res.end(JSON.stringify({status:'ok',uptime_seconds:1}));
    });
    server.listen(Number(process.env.CORE_HTTP_PORT),'127.0.0.1');
    process.on('SIGINT',()=>server.close(()=>process.exit(0)));
  `;
  assert.equal(
    (
      await nativeSmoke({
        name: "valid-fixture",
        executable: process.execPath,
        args: ["-e", source],
        workspace: baseline,
        diagnostics,
        timeoutMs: 2000,
      })
    ).success,
    true,
  );
  const grammar = JSON.parse(
    readFileSync(join(workspace, resources[0]), "utf8"),
  );
  const recipients = JSON.parse(
    readFileSync(join(workspace, resources[1]), "utf8"),
  );
  const catalog = JSON.parse(
    readFileSync(join(workspace, resources[2]), "utf8"),
  );
  const cases = [
    [resources[0], "{"],
    [resources[0], "null"],
    [resources[0], "{}"],
    [resources[0], JSON.stringify({ ...grammar, cue_words: [1] })],
    [resources[0], JSON.stringify({ ...grammar, unexpected: [] })],
    [resources[1], "{"],
    [resources[1], "null"],
    [resources[1], "{}"],
    [resources[1], JSON.stringify({ ...recipients, callsigns: [] })],
    [
      resources[1],
      JSON.stringify({ ...recipients, role_tokens: { tower: "Unknown" } }),
    ],
    [resources[1], JSON.stringify({ ...recipients, unexpected: {} })],
    [resources[2], "{"],
    [resources[2], "null"],
    [resources[2], "{}"],
    [resources[2], JSON.stringify({ ...catalog, recipient_class: "Unknown" })],
    [
      resources[2],
      JSON.stringify({
        ...catalog,
        intents: [{ ...catalog.intents[0], phrases: [1] }],
      }),
    ],
  ];
  // RawIntentEntry and DirectCommand numeric kinds, including u8 sequences.
  const numericFields = [
    ["cooldown_seconds", "18446744073709551615"],
    ["vaicom_message_id", "4294967295"],
    ["direct_command.device", "4294967295"],
    ["direct_command.command", "4294967295"],
    ["sequence", "255"],
    ["key_sequence", "255"],
  ];
  for (const [field, maximum] of numericFields) {
    const contentsFor = (raw) => {
      const value = structuredClone(catalog);
      const intent = value.intents[0];
      if (field.startsWith("direct_command.")) {
        intent.direct_command = { device: 0, command: 0, value: -1.5 };
        intent.direct_command[field.split(".")[1]] = JSON.rawJSON(raw);
      } else {
        intent[field] = field.endsWith("sequence")
          ? [JSON.rawJSON(raw)]
          : JSON.rawJSON(raw);
      }
      return JSON.stringify(value);
    };
    for (const raw of ["0", maximum]) {
      const fixture = resourceFixture();
      writeFileSync(join(fixture, resources[2]), contentsFor(raw));
      assert.equal(
        (
          await nativeSmoke({
            name: `valid-${field}-${raw}`,
            executable: process.execPath,
            args: ["-e", source],
            workspace: fixture,
            diagnostics,
            timeoutMs: 2000,
          })
        ).success,
        true,
      );
    }
    for (const raw of ["-1", String(BigInt(maximum) + 1n), "1.5", "1.0", "1e0"])
      cases.push([resources[2], contentsFor(raw)]);
  }
  for (const [index, [resource, contents]] of cases.entries()) {
    await t.test(`${index}: reject ${resource}`, async () => {
      const fixture = resourceFixture();
      writeFileSync(join(fixture, resource), contents);
      const marker = join(diagnostics, `launched-${index}`);
      await assert.rejects(
        nativeSmoke({
          name: `corrupted-${index}`,
          executable: process.execPath,
          args: [
            "-e",
            `require('node:fs').writeFileSync(${JSON.stringify(marker)},'launched')`,
          ],
          workspace: fixture,
          diagnostics,
          timeoutMs: 100,
        }),
        (error) => {
          assert.match(error.message, /Invalid.*resource/);
          assert(
            error.message.includes(resource.replace("contracts/intents/", "")),
            error.message,
          );
          return true;
        },
      );
      assert.equal(existsSync(marker), false);
      assert.equal(
        existsSync(join(diagnostics, `corrupted-${index}.json`)),
        false,
      );
    });
  }
});

test("qualification passes the known checkout to every native lifecycle target", () => {
  const controller = readFileSync(
    new URL("./apple-qualification.mjs", import.meta.url),
    "utf8",
  );
  assert.match(
    controller,
    /join\(root, "scripts\/apple-native-smoke\.mjs"\),\s*target,\s*diagnostics,\s*root,/,
  );
  const smoke = readFileSync(
    new URL("./apple-native-smoke.mjs", import.meta.url),
    "utf8",
  );
  assert.match(smoke, /\[target, diagnostics, workspace\]/);
  assert.match(
    smoke,
    /for \(const name of \["kiki-cli", "kiki-headless"\]\)[\s\S]*?nativeSmoke\(\{[^}]*workspace/,
  );
  assert.match(smoke, /name: "macos-app",[^}]*workspace/);
});
