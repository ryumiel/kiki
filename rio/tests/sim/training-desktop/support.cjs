"use strict";
const crypto = require("node:crypto"),
  fs = require("node:fs"),
  path = require("node:path"),
  { execFileSync } = require("node:child_process");

// No cloud calls. Evidence only: never used for coaching, progression or admission.

const sha = (b) => crypto.createHash("sha256").update(b).digest("hex");
function phraseEvidence(outputs, syntheses, desktopPCM, live, releaseAckMs) {
  const selected = outputs.filter((x) => x.output === live.output_id);
  let next = 0;
  const continuous = selected.every((x) => {
    const ok = x.start === next;
    next += x.pcm.length / 2;
    return ok;
  });
  const publicPCM = Buffer.concat(selected.map((x) => x.pcm));
  const parity = !!desktopPCM && continuous && desktopPCM.equals(publicPCM);
  const base = {
    outputId: live.output_id,
    continuous,
    exactDesktopPublicParity: parity,
    publicSamples: publicPCM.length / 2,
    publicSHA256: sha(publicPCM),
    desktopSHA256: desktopPCM ? sha(desktopPCM) : null,
    qualification:
      "Actual CPAL cursor crossing observed at 50 ms polling plus release acknowledgment upper bound; not acoustic onset. Phrase onset may precede useful words inside a phrase; phrase end is a conservative heard-by bound. Semantic reviewer must select useful phrase. Only exact synthesized PCM tiling of admitted output qualifies.",
  };
  if (!parity) return { ...base, completePhraseMapping: false, phrases: [] };
  const phrases = [];
  let offset = 0;
  while (offset < publicPCM.length) {
    // Duplicate identical PCM/text syntheses are equivalent evidence; ambiguity
    // across different text or PCM lengths invalidates mapping rather than guessing.
    const matches = syntheses.filter(
      (x) =>
        x.pcm.length > 0 &&
        offset + x.pcm.length <= publicPCM.length &&
        publicPCM.subarray(offset, offset + x.pcm.length).equals(x.pcm),
    );
    const unique = new Map(
      matches.map((x) => [JSON.stringify([x.text, x.slow, x.pcm.length]), x]),
    );
    if (unique.size !== 1)
      return {
        ...base,
        completePhraseMapping: false,
        unmappedByteOffset: offset,
        matchingVariants: unique.size,
        phrases,
      };
    const phrase = [...unique.values()][0],
      start = offset / 2,
      end = (offset + phrase.pcm.length) / 2;
    let first = null;
    for (let i = 0; i < phrase.pcm.length; i += 2)
      if (Math.abs(phrase.pcm.readInt16LE(i)) >= 128) {
        first = start + i / 2;
        break;
      }
    const crossing = (sample, inclusive) => {
      const point = (live.cursor_timeline || []).find(
        (p) =>
          p[0] === live.output_id &&
          (inclusive ? p[1] >= sample : p[1] > sample),
      );
      return point ? point[2] + releaseAckMs : null;
    };
    phrases.push({
      index: phrases.length,
      text: phrase.text,
      slow: phrase.slow,
      startSample: start,
      endSample: end,
      pcmSHA256: sha(phrase.pcm),
      firstNonSilentSample: first,
      onsetAccountedUpperBoundMs:
        first === null ? null : crossing(first, false),
      fullyHeardAccountedUpperBoundMs: crossing(end, true),
      matchingSynthesisCount: matches.length,
    });
    offset += phrase.pcm.length;
  }
  return { ...base, completePhraseMapping: true, phrases };
}

async function preflightRoleVoice(voice, lesson, emit) {
  const comma = lesson.clearance.indexOf(",");
  if (comma < 0) throw Error("EXACT_LESSON_PREFIX_REQUIRED");
  const text = lesson.clearance.slice(0, comma + 1);
  emit({
    metric: "roleVoicePreflightStarted",
    source: "actual production MLX provider",
    text,
    cloudConnectionsStarted: false,
  });
  try {
    const pcm = await voice.synthesize(text, false, AbortSignal.timeout(20000));
    if (!Buffer.isBuffer(pcm) || !pcm.length || pcm.length % 2)
      throw Error("ROLE_VOICE_PCM_INVALID");
    let nonSilent = false;
    for (let i = 0; i < pcm.length; i += 2)
      if (Math.abs(pcm.readInt16LE(i)) >= 128) {
        nonSilent = true;
        break;
      }
    if (!nonSilent) throw Error("ROLE_VOICE_PCM_SILENT");
    emit({
      metric: "roleVoicePreflightPassed",
      samples: pcm.length / 2,
      pcmSHA256: crypto.createHash("sha256").update(pcm).digest("hex"),
      cloudConnectionsStarted: false,
    });
  } catch {
    emit({
      metric: "roleVoicePreflightFailed",
      code: "LOCAL_ROLE_VOICE_UNAVAILABLE",
      action:
        "Start the configured local MLX Audio server, load the configured Kokoro model and voice, then rerun the preflight. Cloud qualification did not start.",
      cloudConnectionsStarted: false,
    });
    throw Error(
      "LOCAL_ROLE_VOICE_UNAVAILABLE: Start the configured local MLX Audio server and load its configured Kokoro model and voice before qualification. No cloud sessions were started.",
    );
  }
}

// Each Start replaces provider.scene. Attach only to the newly admitted scene.
function observeStartedScene(provider, current) {
  const scene = provider.scene,
    accept = scene.accept.bind(scene);
  scene.accept = (...args) => {
    const result = accept(...args);
    const turn = current();
    if (turn) turn.accepted = args[0];
    return result;
  };
}

function fixedPlan(stage, requested) {
  const cohorts =
    stage === "qualification" ? 1 : stage === "acceptance" ? 5 : null;
  if (cohorts === null || Number(requested) !== cohorts)
    throw Error("EXPLICIT_FIXED_TRAINING_POPULATION_REQUIRED");
  return {
    stage,
    cohorts,
    sessions: 6 * cohorts,
    allCases: 41 * cohorts,
    normalRadio: 24 * cohorts,
    normalInstructor: 15 * cohorts,
    intentionalProbes: 2 * cohorts,
  };
}
function validateRecordings(recordings, inventory) {
  if (
    !recordings ||
    typeof recordings !== "object" ||
    Array.isArray(recordings) ||
    Object.keys(recordings).length !== Object.keys(inventory).length
  )
    throw Error("EXACT_EXTERNAL_RECORDINGS_REQUIRED");
  for (const [text, expected] of Object.entries(inventory)) {
    const value = recordings[text],
      bytes = expected.samples * 2;
    if (
      typeof value !== "string" ||
      value.length !== Math.ceil(bytes / 3) * 4 ||
      bytes < 2 ||
      bytes > 960000
    )
      throw Error("BOUNDED_CANONICAL_RECORDING_REQUIRED");
    const pcm = Buffer.from(value, "base64");
    if (
      pcm.length !== bytes ||
      pcm.toString("base64") !== value ||
      sha(pcm) !== expected.sha256
    )
      throw Error("FIXED_RECORDING_HASH_MISMATCH");
  }
  return recordings;
}
function nearestRank(values, required) {
  const good = values
      .filter((x) => typeof x === "number" && Number.isFinite(x) && x >= 0)
      .sort((a, b) => a - b),
    complete = values.length === required && good.length === required;
  const q = (p) => (complete ? good[Math.ceil(good.length * p) - 1] : null);
  return {
    declared: required,
    observed: values.length,
    finite: good.length,
    missing: required - good.length,
    complete,
    p50Ms: q(0.5),
    p95Ms: q(0.95),
    maximumMs: complete ? good.at(-1) : null,
    atMost2500Ms: good.filter((x) => x <= 2500).length,
  };
}
function verifyArtifactManifest(manifest, root) {
  if (!manifest?.files || typeof manifest.files !== "object")
    throw Error("ARTIFACT_MANIFEST_REQUIRED");
  for (const [file, hash] of Object.entries(manifest.files)) {
    const full = path.resolve(root, file),
      relative = path.relative(root, full);
    if (
      path.isAbsolute(file) ||
      relative.startsWith("..") ||
      sha(fs.readFileSync(full)) !== hash
    )
      throw Error("FROZEN_ARTIFACT_CHANGED");
  }
  return true;
}
const repositoryRoot = path.resolve(__dirname, "../../../..");
function loadRunConfig(env) {
  const plan = fixedPlan(env.KIKI_TEST_TRAINING_STAGE, env.KIKI_TEST_COHORTS);
  const absolute = (name) => {
    const value = env[name];
    if (!value || !path.isAbsolute(value))
      throw Error(`EXPLICIT_ABSOLUTE_${name}_REQUIRED`);
    return path.resolve(value);
  };
  const recordingsPath = absolute("KIKI_TEST_RECORDINGS_PATH"),
    binary = absolute("KIKI_TEST_DESKTOP_BINARY"),
    authPath = absolute("RIO_CODEX_AUTH_PATH"),
    runDir = absolute("KIKI_TEST_RUN_DIR");
  const relative = path.relative(
    path.join(repositoryRoot, ".ephemeral"),
    runDir,
  );
  if (!relative || relative.startsWith("..") || path.isAbsolute(relative))
    throw Error("RUN_DIRECTORY_MUST_BE_WITHIN_EPHEMERAL");
  if (!env.KIKI_TEST_OUTPUT_ID) throw Error("EXPLICIT_OUTPUT_DEVICE_REQUIRED");
  return {
    plan,
    recordingsPath,
    binary,
    authPath,
    runDir,
    output: env.KIKI_TEST_OUTPUT_ID,
    manifestPath: path.join(runDir, "frozen-artifacts.json"),
    behavior: Object.fromEntries(
      [
        "RIO_CONVERSATION_MODE",
        "RIO_CLOUD_SOURCE",
        "RIO_PROVIDER",
        "RIO_ROLE_VOICE_URL",
        "RIO_ROLE_VOICE_MODEL",
        "RIO_ROLE_VOICE",
        "RIO_TRAINING_TRANSCRIPTION_DELAY",
      ].map((key) => [key, env[key] ?? null]),
    ),
  };
}
function sourceState() {
  const head = execFileSync("git", ["rev-parse", "HEAD"], {
    cwd: repositoryRoot,
    encoding: "utf8",
  }).trim();
  if (
    execFileSync("git", ["status", "--porcelain", "--untracked-files=no"], {
      cwd: repositoryRoot,
      encoding: "utf8",
    }).trim()
  )
    throw Error("CLEAN_CURRENT_SOURCE_REQUIRED");
  return head;
}
function createFrozenManifest(config) {
  const head = sourceState();
  const paths = execFileSync(
    "git",
    [
      "ls-files",
      "rio/src",
      "rio/tests/sim/training-desktop",
      "crates/kiki-desktop/src",
      "Cargo.lock",
      "rio/package-lock.json",
      ...liveDependencies,
    ],
    { cwd: repositoryRoot, encoding: "utf8" },
  )
    .trim()
    .split("\n")
    .filter(Boolean);
  const files = Object.fromEntries(
    paths.map((p) => [p, sha(fs.readFileSync(path.join(repositoryRoot, p)))]),
  );
  for (const name of fs.readdirSync(__dirname))
    if (
      (name.endsWith(".cjs") || name.endsWith(".json")) &&
      !Object.hasOwn(
        files,
        path.relative(repositoryRoot, path.join(__dirname, name)),
      )
    )
      throw Error("PROMOTED_TOOL_MUST_BE_COMMITTED");
  const workload = JSON.parse(
    fs.readFileSync(path.join(__dirname, "workload.json")),
  );
  validateRecordings(
    JSON.parse(fs.readFileSync(config.recordingsPath)),
    workload.recordings,
  );
  const manifest = {
    version: 2,
    configSHA256: configDigest(config),
    sourceHead: head,
    plan: config.plan,
    files,
    recordingsSHA256: sha(fs.readFileSync(config.recordingsPath)),
    desktopBinarySHA256: sha(fs.readFileSync(config.binary)),
    operatorReviewRequired: true,
  };
  if (fs.existsSync(config.runDir) && fs.readdirSync(config.runDir).length)
    throw Error("FRESH_EMPTY_RUN_DIRECTORY_REQUIRED");
  fs.mkdirSync(config.runDir, { recursive: true, mode: 0o700 });
  fs.writeFileSync(
    config.manifestPath,
    `${JSON.stringify(manifest, null, 2)}\n`,
    { flag: "wx", mode: 0o600 },
  );
  return manifest;
}
function verifyRunFreeze(config) {
  const manifest = JSON.parse(fs.readFileSync(config.manifestPath));
  verifyFrozenInputs(manifest, config, repositoryRoot, sourceState());
  return manifest;
}
function verifyFrozenInputs(manifest, config, root, head) {
  verifyFreezeShape(manifest, config);
  if (
    manifest.sourceHead !== head ||
    JSON.stringify(manifest.plan) !== JSON.stringify(config.plan)
  )
    throw Error("CURRENT_REVIEWED_SOURCE_AND_POPULATION_REQUIRED");
  verifyArtifactManifest(manifest, root);
  if (
    manifest.recordingsSHA256 !== sha(fs.readFileSync(config.recordingsPath)) ||
    manifest.desktopBinarySHA256 !== sha(fs.readFileSync(config.binary))
  )
    throw Error("FROZEN_EXTERNAL_INPUT_CHANGED");
  return manifest;
}
module.exports = {
  phraseEvidence,
  preflightRoleVoice,
  observeStartedScene,
  fixedPlan,
  validateRecordings,
  nearestRank,
  verifyArtifactManifest,
  loadRunConfig,
  createFrozenManifest,
  verifyRunFreeze,
  repositoryRoot,
  sha,
};

function claimRun(config, manifest) {
  const marker = {
    runId: crypto.randomUUID(),
    sourceHead: manifest.sourceHead,
    plan: config.plan,
  };
  fs.writeFileSync(
    path.join(config.runDir, "started.json"),
    `${JSON.stringify(marker, null, 2)}\n`,
    { flag: "wx", mode: 0o600 },
  );
  return marker;
}
function watchOwnedWorker(worker, callback) {
  const code = (e) =>
    typeof e?.code === "string" &&
    e.code.length <= 40 &&
    [...e.code].every((c) =>
      "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_".includes(c),
    )
      ? e.code
      : "DESKTOP_PROCESS_ERROR";
  worker.on("error", (error) =>
    callback({ event: "spawnError", code: code(error), hasPid: !!worker.pid }),
  );
  worker.on("exit", (value) => callback({ event: "exit", code: value ?? -1 }));
  worker.stdin?.on("error", (error) =>
    callback({ event: "inputError", code: code(error) }),
  );
}
async function cleanupOwned(tasks, emit, timeoutMs = 6000) {
  let failures = 0;
  for (const [stage, task] of tasks) {
    let timer;
    try {
      await Promise.race([
        Promise.resolve().then(task),
        new Promise((_, reject) => {
          timer = setTimeout(
            () => reject(Error("CLEANUP_DEADLINE")),
            timeoutMs,
          );
        }),
      ]);
    } catch {
      failures++;
      try {
        emit({ metric: "cleanupFailure", stage, code: "OWNED_CLEANUP_FAILED" });
      } catch {}
    } finally {
      clearTimeout(timer);
    }
  }
  return failures;
}
module.exports.claimRun = claimRun;
module.exports.watchOwnedWorker = watchOwnedWorker;
module.exports.cleanupOwned = cleanupOwned;

const liveDependencies = ["docs/specs/radio-training-fallon-departure.md"];
function configDigest(config) {
  return sha(
    JSON.stringify(
      Object.fromEntries(
        [
          "plan",
          "recordingsPath",
          "binary",
          "authPath",
          "runDir",
          "output",
          "behavior",
        ].map((key) => [key, config[key] ?? null]),
      ),
    ),
  );
}
function verifyFreezeShape(manifest, config) {
  if (manifest.version !== 2) throw Error("CURRENT_FREEZE_VERSION_REQUIRED");
  for (const file of liveDependencies)
    if (typeof manifest.files?.[file] !== "string")
      throw Error("LIVE_LESSON_DEPENDENCY_REQUIRED");
  if (manifest.configSHA256 !== configDigest(config))
    throw Error("FROZEN_CONFIGURATION_CHANGED");
  return true;
}
function freezeSnapshot(config) {
  const manifest = verifyRunFreeze(config);
  return {
    sourceHead: manifest.sourceHead,
    frozenManifestSHA256: sha(fs.readFileSync(config.manifestPath)),
    configSHA256: manifest.configSHA256,
  };
}
function terminalFreezeAttestation(
  config,
  verify = () => freezeSnapshot(loadRunConfig(process.env)),
) {
  const record = {
    metric: "terminalFreezeAttestation",
    runId: config.runId,
    ...config.admission,
    afterCleanup: true,
    scope: "admission_and_after_cleanup_snapshots_not_continuous",
    status: "failed",
  };
  try {
    const current = verify();
    if (
      !config.admission ||
      ["sourceHead", "frozenManifestSHA256", "configSHA256"].some(
        (key) =>
          !config.admission[key] || current[key] !== config.admission[key],
      )
    )
      throw Error("FREEZE_SNAPSHOT_CHANGED");
    record.status = "passed";
  } catch {
    record.code = "TERMINAL_FREEZE_VERIFICATION_FAILED";
  }
  return record;
}
module.exports.configDigest = configDigest;
module.exports.verifyFreezeShape = verifyFreezeShape;
module.exports.freezeSnapshot = freezeSnapshot;
module.exports.terminalFreezeAttestation = terminalFreezeAttestation;

module.exports.verifyFrozenInputs = verifyFrozenInputs;

function createNativeRunRoot(base = require("node:os").tmpdir()) {
  const root = fs.mkdtempSync(path.join(fs.realpathSync(base), "kt-"));
  try {
    fs.chmodSync(root, 0o700);
    const profile = require("../../../../contracts/native-client-v2.json");
    if (
      Buffer.byteLength(path.join(root, profile.socket_relative_path), "utf8") >
      profile.max_socket_path_bytes
    )
      throw Error("SHORT_CANONICAL_TEMP_DIRECTORY_REQUIRED");
    return root;
  } catch (error) {
    fs.rmdirSync(root);
    throw error;
  }
}
module.exports.createNativeRunRoot = createNativeRunRoot;
