"use strict";
const assert = require("node:assert/strict");
const { test } = require("node:test");
const {
  phraseEvidence,
  preflightRoleVoice,
  observeStartedScene,
  fixedPlan,
  validateRecordings,
  nearestRank,
  verifyArtifactManifest,
} = require("./support.cjs");
test("fixed population permits one diagnostic or five acceptance cohorts only", () => {
  assert.equal(fixedPlan("qualification", "1").allCases, 41);
  assert.equal(fixedPlan("acceptance", "5").normalRadio, 120);
  assert.equal(fixedPlan("acceptance", "5").allCases, 205);
  assert.throws(() => fixedPlan("acceptance", "1"));
  assert.throws(() => fixedPlan("qualification", "5"));
});
test("recordings require exact declared bytes and bounded canonical encoding", () => {
  const text = "fixed utterance",
    pcm = Buffer.from([0, 1, 1, 0]),
    crypto = require("node:crypto"),
    inventory = {
      [text]: {
        samples: 2,
        sha256: crypto.createHash("sha256").update(pcm).digest("hex"),
      },
    };
  assert.equal(
    validateRecordings({ [text]: pcm.toString("base64") }, inventory)[text],
    pcm.toString("base64"),
  );
  assert.throws(() => validateRecordings({}, inventory));
  assert.throws(() =>
    validateRecordings(
      { [text]: Buffer.alloc(4).toString("base64") },
      inventory,
    ),
  );
  assert.throws(() =>
    validateRecordings({ [text]: `${pcm.toString("base64")}junk` }, inventory),
  );
  assert.throws(() =>
    validateRecordings(
      { [text]: pcm.toString("base64"), extra: "private" },
      inventory,
    ),
  );
});
test("missing observations never get filtered into a passing percentile", () => {
  assert.equal(nearestRank([1, 2, 3, null], 4).p95Ms, null);
  assert.equal(nearestRank([1, 2, 3, 4], 4).p95Ms, 4);
  assert.equal(nearestRank([1, 2, 3, 4], 120).p95Ms, null);
});
test("artifact manifests fail closed on changed input or source", () => {
  const fs = require("node:fs"),
    os = require("node:os"),
    path = require("node:path"),
    crypto = require("node:crypto"),
    root = fs.mkdtempSync(path.join(os.tmpdir(), "training-freeze-"));
  try {
    fs.writeFileSync(path.join(root, "fixture"), "original");
    const manifest = {
      files: {
        fixture: crypto.createHash("sha256").update("original").digest("hex"),
      },
    };
    assert.equal(verifyArtifactManifest(manifest, root), true);
    fs.writeFileSync(path.join(root, "fixture"), "changed");
    assert.throws(() => verifyArtifactManifest(manifest, root));
    assert.throws(() =>
      verifyArtifactManifest({ files: { "../outside": "x" } }, root),
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
test("exact PCM tiling follows actual cursor gaps and rejects ambiguous text", () => {
  const a = Buffer.from([0, 0, 0, 1]),
    b = Buffer.from([1, 1, 2, 2]),
    pcm = Buffer.concat([a, b]),
    live = {
      output_id: 7,
      cursor_timeline: [
        [7, 0, 100],
        [7, 2, 200],
        [7, 2, 2000],
        [7, 3, 2100],
        [7, 4, 2200],
      ],
    },
    outputs = [{ output: 7, start: 0, pcm }],
    synth = [
      { text: "Callsign", slow: false, pcm: a },
      { text: "Task", slow: false, pcm: b },
    ];
  const e = phraseEvidence(outputs, synth, pcm, live, 5);
  assert.equal(e.completePhraseMapping, true);
  assert.equal(e.phrases[1].onsetAccountedUpperBoundMs, 2105);
  assert.equal(e.phrases[1].fullyHeardAccountedUpperBoundMs, 2205);
  assert.equal(
    phraseEvidence(
      outputs,
      [...synth, { text: "Different", slow: false, pcm: b }],
      pcm,
      live,
      5,
    ).completePhraseMapping,
    false,
  );
  assert.equal(
    phraseEvidence(outputs, [...synth, synth[0]], pcm, live, 5)
      .completePhraseMapping,
    true,
  );
  assert.equal(
    phraseEvidence(outputs, synth, Buffer.alloc(8), live, 5)
      .exactDesktopPublicParity,
    false,
  );
  assert.equal(
    phraseEvidence([{ output: 7, start: 1, pcm }], synth, pcm, live, 5)
      .completePhraseMapping,
    false,
  );
  assert.equal(
    phraseEvidence(outputs, synth, pcm, { ...live, cursor_timeline: [] }, 5)
      .phrases[0].onsetAccountedUpperBoundMs,
    null,
  );
});
test("MLX preflight uses exact prefix before cloud and hides private errors", async () => {
  const events = [],
    lesson = { clearance: "Gunfighter One One, fixed clearance." };
  let args;
  await preflightRoleVoice(
    {
      synthesize: async (...a) => {
        args = a;
        return Buffer.from([0, 1]);
      },
    },
    lesson,
    (x) => events.push(x),
  );
  assert.equal(args[0], "Gunfighter One One,");
  assert.equal(args[1], false);
  assert(args[2] instanceof AbortSignal);
  assert.equal(events.at(-1).metric, "roleVoicePreflightPassed");
  for (const voice of [
    {
      synthesize: async () => {
        throw Error("private credential");
      },
    },
    { synthesize: async () => Buffer.alloc(20) },
    { synthesize: async () => Buffer.from([1]) },
  ])
    await assert.rejects(
      preflightRoleVoice(voice, lesson, (x) => events.push(x)),
      (e) => e.message.startsWith("LOCAL_ROLE_VOICE_UNAVAILABLE:"),
    );
  assert(!JSON.stringify(events).includes("private credential"));
});
test("each Start observes a new admitted scene and excludes rejected acceptance", () => {
  const provider = { scene: null };
  let current;
  for (let i = 0; i < 2; i++) {
    provider.scene = {
      accept(d) {
        return d.action;
      },
    };
    observeStartedScene(provider, () => current);
    current = { accepted: null };
    const d = { action: "complete" };
    assert.equal(provider.scene.accept(d), "complete");
    assert.equal(current.accepted, d);
  }
  provider.scene = {
    accept() {
      throw Error("reject");
    },
  };
  observeStartedScene(provider, () => current);
  current = { accepted: null };
  assert.throws(() => provider.scene.accept({ action: "complete" }));
  assert.equal(current.accepted, null);
});

test("one immutable start marker prevents repeating a frozen attempt", () => {
  const fs = require("node:fs"),
    path = require("node:path"),
    os = require("node:os"),
    { claimRun } = require("./support.cjs"),
    runDir = fs.mkdtempSync(path.join(os.tmpdir(), "training-start-"));
  try {
    const first = claimRun(
      { runDir, plan: { cohorts: 5 } },
      { sourceHead: "test" },
    );
    assert(first.runId);
    assert.throws(() =>
      claimRun({ runDir, plan: { cohorts: 5 } }, { sourceHead: "test" }),
    );
    assert.equal(
      JSON.parse(fs.readFileSync(path.join(runDir, "started.json"))).runId,
      first.runId,
    );
  } finally {
    fs.rmSync(runDir, { recursive: true, force: true });
  }
});
test("owned spawn failures are handled without exposing arbitrary errors", async () => {
  const { spawn } = require("node:child_process"),
    { watchOwnedWorker } = require("./support.cjs"),
    worker = spawn(`${process.execPath}-missing`, [], {
      stdio: ["pipe", "pipe", "pipe"],
    }),
    events = [];
  await new Promise((resolve) =>
    watchOwnedWorker(worker, (event) => {
      events.push(event);
      if (event.event === "spawnError") resolve();
    }),
  );
  assert.equal(events[0].event, "spawnError");
  assert.equal(events[0].code, "ENOENT");
  assert.equal(events[0].hasPid, false);
});
test("bounded teardown attempts later owners and contains reporting failures", async () => {
  const { cleanupOwned } = require("./support.cjs"),
    calls = [];
  const failures = await cleanupOwned(
    [
      [
        "gateway",
        () => {
          calls.push("gateway");
          throw Error("private");
        },
      ],
      [
        "session",
        () => {
          calls.push("session");
        },
      ],
      ["stalled", () => new Promise(() => {})],
      ["coverage", () => calls.push("coverage")],
    ],
    () => {
      throw Error("sink");
    },
    5,
  );
  assert.equal(failures, 2);
  assert.deepEqual(calls, ["gateway", "session", "coverage"]);
});

test("freeze requires the live lesson card and configuration binding", () => {
  const { verifyFreezeShape, configDigest } = require("./support.cjs");
  const card = "docs/specs/radio-training-fallon-departure.md";
  const config = { plan: { cohorts: 5 }, output: "device", behavior: {} };
  const manifest = {
    version: 2,
    files: { [card]: "hash" },
    configSHA256: configDigest(config),
  };
  assert.equal(verifyFreezeShape(manifest, config), true);
  assert.throws(() => verifyFreezeShape({ ...manifest, files: {} }, config), {
    message: "LIVE_LESSON_DEPENDENCY_REQUIRED",
  });
  assert.throws(
    () => verifyFreezeShape(manifest, { ...config, output: "other" }),
    { message: "FROZEN_CONFIGURATION_CHANGED" },
  );
  assert.throws(() => verifyFreezeShape({ ...manifest, version: 1 }, config));
});
test("terminal attestation binds the admitted freeze and contains verification failures", () => {
  const { terminalFreezeAttestation } = require("./support.cjs");
  const admission = {
    sourceHead: "head",
    frozenManifestSHA256: "freeze",
    configSHA256: "config",
  };
  const config = { runId: "run", admission };
  const good = terminalFreezeAttestation(config, () => ({ ...admission }));
  assert.equal(good.status, "passed");
  assert.equal(good.afterCleanup, true);
  for (const field of Object.keys(admission)) {
    assert.equal(
      terminalFreezeAttestation(config, () => ({
        ...admission,
        [field]: "changed",
      })).status,
      "failed",
    );
  }
  const failed = terminalFreezeAttestation(config, () => {
    throw Error("secret raw failure");
  });
  assert.equal(failed.status, "failed");
  assert(!JSON.stringify(failed).includes("secret"));
});

test("terminal verifier detects live card, external input, head and config drift", () => {
  const fs = require("node:fs"),
    path = require("node:path"),
    os = require("node:os");
  const { verifyFrozenInputs, configDigest, sha } = require("./support.cjs");
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "freeze-proof-"));
  try {
    const card = "docs/specs/radio-training-fallon-departure.md";
    fs.mkdirSync(path.dirname(path.join(root, card)), { recursive: true });
    fs.writeFileSync(path.join(root, card), "lesson");
    const config = {
      plan: { cohorts: 5 },
      binary: path.join(root, "binary"),
      recordingsPath: path.join(root, "recordings"),
    };
    fs.writeFileSync(config.binary, "binary");
    fs.writeFileSync(config.recordingsPath, "recordings");
    const manifest = {
      version: 2,
      sourceHead: "head",
      plan: config.plan,
      configSHA256: configDigest(config),
      files: { [card]: sha(Buffer.from("lesson")) },
      desktopBinarySHA256: sha(Buffer.from("binary")),
      recordingsSHA256: sha(Buffer.from("recordings")),
    };
    assert.equal(verifyFrozenInputs(manifest, config, root, "head"), manifest);
    for (const file of [
      path.join(root, card),
      config.binary,
      config.recordingsPath,
    ]) {
      const original = fs.readFileSync(file);
      fs.writeFileSync(file, "changed");
      assert.throws(() => verifyFrozenInputs(manifest, config, root, "head"));
      fs.writeFileSync(file, original);
    }
    assert.throws(() => verifyFrozenInputs(manifest, config, root, "other"));
    assert.throws(() =>
      verifyFrozenInputs(
        manifest,
        { ...config, behavior: { RIO_ROLE_VOICE: "other" } },
        root,
        "head",
      ),
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("freeze binds the requested transcription delay behavior", () => {
  const {
      loadRunConfig,
      configDigest,
      repositoryRoot,
    } = require("./support.cjs"),
    path = require("node:path");
  const env = {
    KIKI_TEST_TRAINING_STAGE: "acceptance",
    KIKI_TEST_COHORTS: "5",
    KIKI_TEST_RECORDINGS_PATH: "/recordings",
    KIKI_TEST_DESKTOP_BINARY: "/binary",
    RIO_CODEX_AUTH_PATH: "/explicit-auth-path",
    KIKI_TEST_RUN_DIR: path.join(
      repositoryRoot,
      ".ephemeral",
      "configuration-test",
    ),
    KIKI_TEST_OUTPUT_ID: "device",
    RIO_TRAINING_TRANSCRIPTION_DELAY: "low",
  };
  assert.notEqual(
    configDigest(loadRunConfig(env)),
    configDigest(
      loadRunConfig({ ...env, RIO_TRAINING_TRANSCRIPTION_DELAY: "minimal" }),
    ),
  );
});

test("native run root resolves symlink ancestors and stays private and socket-bounded", () => {
  const fs = require("node:fs"),
    os = require("node:os"),
    path = require("node:path");
  const { createNativeRunRoot } = require("./support.cjs");
  const fixture = fs.mkdtempSync(
    path.join(
      process.platform === "darwin" ? "/private/tmp" : os.tmpdir(),
      "root-test-",
    ),
  );
  let root;
  try {
    fs.mkdirSync(path.join(fixture, "real"));
    fs.symlinkSync(path.join(fixture, "real"), path.join(fixture, "alias"));
    root = createNativeRunRoot(path.join(fixture, "alias"));
    assert.equal(root, fs.realpathSync(root));
    assert.equal(fs.statSync(root).mode & 0o777, 0o700);
    assert(
      Buffer.byteLength(path.join(root, "runtime/rio-client/control.sock")) <=
        103,
    );
  } finally {
    if (root) fs.rmSync(root, { recursive: true, force: true });
    fs.rmSync(fixture, { recursive: true, force: true });
  }
});

test("canonical native run root passes actual macOS gateway startup without cloud or voice", {
  skip: process.platform !== "darwin",
}, () => {
  const { execFileSync } = require("node:child_process"),
    { repositoryRoot } = require("./support.cjs");
  const script = `
    const fs=require('node:fs');
    const {createNativeRunRoot}=require('./rio/tests/sim/training-desktop/support.cjs');
    const {NativeGateway}=require('./rio/src/transport/native-gateway');
    const root=createNativeRunRoot();
    const gateway=new NativeGateway(root,{endNative:async()=>{}},null,()=>false,'training');
    (async()=>{try{await gateway.listen();console.log('NATIVE_ENDPOINT_READY');}finally{await gateway.close();fs.rmSync(root,{recursive:true,force:true});}})().catch(()=>{process.exitCode=1;});
  `;
  const output = execFileSync(
    process.execPath,
    ["-r", "./rio/node_modules/ts-node/register", "-e", script],
    {
      cwd: repositoryRoot,
      env: { ...process.env, TS_NODE_PROJECT: "rio/tsconfig.json" },
      encoding: "utf8",
      timeout: 10000,
    },
  );
  assert(output.includes("NATIVE_ENDPOINT_READY"));
});

test("overlength canonical socket path rejects and removes only its new private root", () => {
  const fs = require("node:fs"),
    os = require("node:os"),
    path = require("node:path"),
    { createNativeRunRoot } = require("./support.cjs");
  const fixture = fs.mkdtempSync(path.join(os.tmpdir(), "overlength-root-"));
  try {
    const base = path.join(fixture, "x".repeat(110));
    fs.mkdirSync(base);
    fs.writeFileSync(path.join(base, "retained"), "unchanged");
    assert.throws(() => createNativeRunRoot(base), {
      message: "SHORT_CANONICAL_TEMP_DIRECTORY_REQUIRED",
    });
    assert.deepEqual(fs.readdirSync(base), ["retained"]);
    assert.equal(
      fs.readFileSync(path.join(base, "retained"), "utf8"),
      "unchanged",
    );
  } finally {
    fs.rmSync(fixture, { recursive: true, force: true });
  }
});
