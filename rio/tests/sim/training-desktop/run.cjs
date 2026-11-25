"use strict";
// Explicit runner: production composition/provider, session, gateway, Rust worker,
// callback/ring/resampler and physical CPAL playback. Never virtual-drain audio.
const fs = require("node:fs"),
  path = require("node:path");
const { spawn } = require("node:child_process");
const crypto = require("node:crypto");
function safeFailure(error) {
  const value = error?.code ?? error?.message;
  return typeof value === "string" &&
    value.length <= 120 &&
    [...value].every((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_".includes(c))
    ? value
    : "TRAINING_DESKTOP_RUN_FAILED";
}
async function run(config) {
  const { performance } = require("node:perf_hooks");
  const { setTimeout: sleep } = require("node:timers/promises");
  const { configuredProvider } = require("../../../src/conversation/config");
  const {
    selectServiceComposition,
  } = require("../../../src/transport/native-source");
  const { ConversationSession } = require("../../../src/conversation/session");
  const { NativeGateway } = require("../../../src/transport/native-gateway");
  const manifest = JSON.parse(
    fs.readFileSync(path.join(__dirname, "workload.json")),
  );
  const recordings = support.validateRecordings(
    JSON.parse(fs.readFileSync(config.recordingsPath)),
    manifest.recordings,
  );
  const output = config.output,
    binary = config.binary,
    runPlan = config.plan;
  const repeats = runPlan.cohorts;
  const frozenManifestSHA256 = support.sha(
    fs.readFileSync(config.manifestPath),
  );
  if (
    !output ||
    !binary ||
    !path.isAbsolute(binary) ||
    !Number.isInteger(repeats) ||
    ![1, 5].includes(repeats)
  )
    throw Error("EXPLICIT_BINARY_OUTPUT_AND_BOUNDED_COHORTS_REQUIRED");
  if (process.env.KIKI_TEST_LIVE_APPROVED !== "1")
    throw Error("REQUIRES_REVIEWED_EXPLICIT_LIVE_DISPATCH");
  const composition = selectServiceComposition();
  if (
    composition.mode !== "training" ||
    composition.voiceRoute !== "kiki_frontend" ||
    composition.provider !== "openai"
  )
    throw Error("EXPLICIT_TRAINING_KIKI_FRONTEND_OPENAI_REQUIRED");
  const declared = manifest.sessions.flatMap((s) => s.turns);
  if (
    manifest.sessions.length !== 6 ||
    declared.length !== 41 ||
    declared.filter(
      (x) =>
        !x.interruption &&
        ["clearance", "clarify", "complete"].includes(x.expectedAction),
    ).length !== 24 ||
    declared.filter((x) => x.interruption).length !== 2
  )
    throw Error("DECLARED_POPULATION_CHANGED");
  const epoch = performance.now();
  let current = null,
    directorTrace = null,
    session,
    gateway,
    worker,
    held = null,
    phase = "local_setup";
  const emit = (x) =>
    console.log(JSON.stringify({ elapsedMs: performance.now() - epoch, ...x }));
  const results = [],
    events = [],
    desktopPCM = new Map();
  const { phraseEvidence } = require("./support.cjs");
  let buffer = "",
    stderr = "",
    workerExit = null,
    workerFailure = false;
  async function until(fn, ms, label) {
    const end = performance.now() + ms;
    while (!fn()) {
      if (performance.now() > end) throw Error(label);
      if (workerFailure) throw Error("DESKTOP_PROCESS_FAILED");
      if (workerExit !== null) throw Error(`DESKTOP_EXIT_${workerExit}`);
      await sleep(10);
    }
  }
  async function event(name, id) {
    await until(
      () =>
        events.some(
          (e) => e.event === name && (id === undefined || e.id === id),
        ),
      120000,
      `MISSING_DESKTOP_EVENT_${name}`,
    );
    const n = events.findIndex(
      (e) => e.event === name && (id === undefined || e.id === id),
    );
    return events.splice(n, 1)[0];
  }
  function send(x) {
    worker.stdin.write(`${JSON.stringify(x)}\n`);
  }
  return (async () => {
    emit({
      metric: "runPlan",
      ...runPlan,
      runId: config.runId,
      sourceHead: config.admission.sourceHead,
      configSHA256: config.admission.configSHA256,
      frozenManifestSHA256,
      qualification:
        "Frozen operator-reviewed desktop training workload. Prior runs remain separate retained evidence. No semantic fail-fast, retry or selective reroll.",
    });
    const root = support.createNativeRunRoot();
    const pcmRoot = fs.mkdtempSync(path.join(config.runDir, "pcm-"));
    fs.chmodSync(pcmRoot, 0o700);
    const provider = configuredProvider(composition);
    if (!provider || !provider.director || !provider.assessor)
      throw Error("EXPECTED_PRODUCTION_DIRECTED_PROVIDER");
    directorTrace = require("./trace.cjs").instrument(
      provider.director,
      emit,
      () => current,
      provider,
    );
    const { LESSON } = require("../../../src/conversation/training-drill");
    const voice = provider.voice,
      synthesize = voice.synthesize.bind(voice);
    voice.synthesize = async (text, slow, signal) => {
      const c = current;
      const pcm = await synthesize(text, slow, signal);
      if (c)
        c.syntheses.push({
          text,
          slow,
          pcm: Buffer.from(pcm),
          abortedAtReturn: signal.aborted,
        });
      emit({
        metric: "synthesisPCM",
        caseId: c?.id,
        text,
        slow,
        samples: pcm.length / 2,
        pcmSHA256: crypto.createHash("sha256").update(pcm).digest("hex"),
        abortedAtReturn: signal.aborted,
      });
      return pcm;
    };
    const director = provider.director,
      act = director.act.bind(director);
    director.act = function (...args) {
      const c = current;
      emit({ metric: "directorRequest", caseId: c?.id, context: args[0] });
      let result;
      try {
        result = Reflect.apply(act, this, args);
      } catch (error) {
        emit({
          metric: "directorFailed",
          caseId: c?.id,
          reason: "DIRECTOR_ACT_THROW",
        });
        throw error;
      }
      result.then(
        (value) => {
          try {
            c?.directions.push(value);
            emit({ metric: "directorDone", caseId: c?.id, value });
          } catch {}
        },
        () => {
          try {
            emit({
              metric: "directorFailed",
              caseId: c?.id,
              reason: "DIRECTOR_ACT_REJECTED",
            });
          } catch {}
        },
      );
      return result;
    };
    const assessor = provider.assessor,
      assess = assessor.assess.bind(assessor);
    assessor.assess = async (context, signal) => {
      const c = current;
      if (!c?.definition.holdRealAssessment) return assess(context, signal);
      let release;
      const gate = new Promise((r) => {
        release = r;
      });
      held = { release, signal, value: null };
      const thisHeld = held;
      const value = await assess(context, signal);
      thisHeld.value = value;
      emit({ metric: "realAssessmentHeld", caseId: c.id, value });
      await gate;
      emit({
        metric: "realAssessmentLateSettlement",
        caseId: c.id,
        signalAborted: signal.aborted,
        value,
      });
      return value;
    };
    const transcription = provider.transcription,
      append = transcription.append.bind(transcription);
    transcription.append = (pcm) => {
      if (current) {
        current.appendCount++;
        if (!current.released) current.beforeCommitAppends++;
      }
      return append(pcm);
    };
    const commit = transcription.commit.bind(transcription);
    transcription.commit = async (...args) => {
      if (current) current.released = true;
      const c = current;
      const r = await commit(...args);
      emit({ metric: "transcriptFinal", caseId: c?.id, value: r });
      return r;
    };
    let privateAudio = 0;
    const ab = assessor.provider;
    if (ab?.event) {
      const original = ab.event.bind(ab);
      ab.event = (connection, e) => {
        if (
          ["response.audio.delta", "response.output_audio.delta"].includes(
            e.type,
          )
        )
          privateAudio += Buffer.from(e.delta || "", "base64").length;
        return original(connection, e);
      };
    }
    session = new ConversationSession(
      {
        sendToolRequest: async () => {
          throw Error("CORE_DISPATCH_FORBIDDEN");
        },
      },
      {
        nativeTranscript: (...a) => {
          emit({ metric: "publicTranscript", caseId: current?.id, args: a });
          gateway.nativeTranscript(...a);
        },
        nativeAudio: (...a) => {
          const accepted = gateway.nativeAudio(...a);
          if (current && accepted) {
            current.outputs.push({
              operation: a[0],
              output: a[1],
              start: a[2],
              pcm: Buffer.from(a[3]),
            });
          }
          emit({
            metric: "publicAudioAdmission",
            caseId: current?.id,
            accepted,
            operation: a[0],
            output: a[1],
            start: a[2],
            samples: a[3].length / 2,
            pcmSHA256: crypto.createHash("sha256").update(a[3]).digest("hex"),
          });
          if (!accepted)
            emit({
              metric: "audioNotAccepted",
              caseId: current?.id,
              operation: a[0],
              output: a[1],
              start: a[2],
              bytes: a[3].length,
            });
          return accepted;
        },
        nativeOutputDone: (...a) => gateway.nativeOutputDone(...a),
        nativeInputAborted: (...a) => {
          emit({ metric: "inputAborted", caseId: current?.id, args: a });
          gateway.nativeInputAborted(...a);
        },
        nativeOutputAborted: (...a) => {
          emit({ metric: "outputAborted", caseId: current?.id, args: a });
          gateway.nativeOutputAborted(...a);
        },
        nativeOperationEnded: (...a) => {
          emit({ metric: "operationEnded", caseId: current?.id, args: a });
          gateway.nativeOperationEnded(...a);
        },
        nativeOutcome: (...a) => gateway.nativeOutcome(...a),
        health: () => gateway.refreshStatus("provider_changed"),
        done: () => gateway.refreshStatus("response_done"),
      },
      10000,
      "training",
    );
    const nativeInput = session.nativeInput.bind(session);
    session.nativeInput = (operation, utterance, start, pcm) => {
      const accepted = nativeInput(operation, utterance, start, pcm);
      if (current) {
        current.wireChunks.push({
          start,
          samples: pcm.length / 2,
          beforeWireCommit: !current.wireReleased,
          accepted,
        });
        current.wirePCM.push(Buffer.from(pcm));
      }
      emit({
        metric: "wireInput",
        caseId: current?.id,
        start,
        samples: pcm.length / 2,
        beforeWireCommit: !current?.wireReleased,
        accepted,
        sha256: crypto.createHash("sha256").update(pcm).digest("hex"),
      });
      return accepted;
    };
    const nativeRelease = session.nativeRelease.bind(session);
    session.nativeRelease = (operation, utterance, count) => {
      if (current) {
        current.wireReleased = true;
        current.finalWireSamples = count;
      }
      emit({ metric: "wireRelease", caseId: current?.id, finalSamples: count });
      return nativeRelease(operation, utterance, count);
    };
    gateway = new NativeGateway(
      root,
      session,
      provider,
      () => false,
      "training",
    );
    phase = "local_endpoint";
    await gateway.listen();
    phase = "role_voice_preflight";
    await require("./support.cjs").preflightRoleVoice(
      provider.voice,
      LESSON,
      emit,
    );
    phase = "desktop_startup";
    emit({
      metric: "declaredPopulation",
      cohorts: repeats,
      sessionCount: 6 * repeats,
      allCases: 41 * repeats,
      normalRadio: 24 * repeats,
      normalInstructor: 15 * repeats,
      intentionalCancellationProbes: 2 * repeats,
      manifest,
      qualification:
        "synthetic paced input through actual desktop callback/resampler; actual CPAL/CoreAudio accounted output; not acoustic onset. First useful phrase onset/end bounds require independent semantic selection and exact desktop/public/synthesis PCM parity",
    });
    worker = spawn(
      binary,
      [
        "--exact",
        "--ignored",
        "client_transport::client_transport_live_training_driver::live_desktop_training_driver",
        "--nocapture",
      ],
      {
        cwd: support.repositoryRoot,
        env: {
          ...process.env,
          KIKI_NATIVE_ENDPOINT: gateway.path,
          KIKI_DATA_DIR: root,
          KIKI_TEST_PCM_ROOT: pcmRoot,
          KIKI_TEST_CAPTURE_RATE: "48000",
        },
        stdio: ["pipe", "pipe", "pipe"],
      },
    );
    worker.stdout.on("data", (data) => {
      buffer += data;
      let n = buffer.indexOf("\n");
      while (n >= 0) {
        const line = buffer.slice(0, n).trim();
        buffer = buffer.slice(n + 1);
        if (line.startsWith("{")) {
          try {
            const e = JSON.parse(line);
            if (e.media?.live?.completed_pcm_base64) {
              const pcm = Buffer.from(
                e.media.live.completed_pcm_base64,
                "base64",
              );
              desktopPCM.set(e.id, pcm);
              e.media.live.completed_pcm_sha256 = crypto
                .createHash("sha256")
                .update(pcm)
                .digest("hex");
              e.media.live.completed_pcm_samples = pcm.length / 2;
              delete e.media.live.completed_pcm_base64;
            }
            events.push(e);
            emit({ metric: "desktopEvent", ...e });
          } catch {
            emit({ metric: "desktopNonJSON", line });
          }
        } else if (line) emit({ metric: "desktopNonJSON", line });
        n = buffer.indexOf("\n");
      }
    });
    worker.stderr.on("data", (data) => {
      stderr += data;
      emit({ metric: "desktopStderr", text: String(data) });
    });
    support.watchOwnedWorker(worker, (record) => {
      if (record.event === "exit") {
        workerExit = record.code;
        emit({ metric: "desktopExit", code: workerExit });
      } else {
        workerFailure = true;
        process.exitCode = 1;
        if (record.event === "spawnError" && !record.hasPid) workerExit = -1;
        emit({ metric: "desktopProcessFailed", ...record });
      }
    });
    await event("ready");
    phase = "journey";
    for (let cohort = 1; cohort <= repeats; cohort++)
      for (let s = 0; s < manifest.sessions.length; s++) {
        send({ op: "start" });
        await event("start");
        // Start replaces scene, so observe this newly admitted object.
        require("./support.cjs").observeStartedScene(provider, () => current);

        for (let t = 0; t < manifest.sessions[s].turns.length; t++) {
          const definition = manifest.sessions[s].turns[t],
            id = `c${cohort}-s${s + 1}-t${t + 1}-${definition.name}`;
          if (definition.releaseRealAssessment) {
            if (!held?.value) throw Error("HELD_REAL_ASSESSMENT_NOT_READY");
            held.release();
            await sleep(200);
            emit({
              metric: "lateAssessmentReleaseCheck",
              id,
              status: provider.latestAssessment?.status,
              signalAborted: held.signal.aborted,
            });
          }
          if (definition.waitLatestAssessment)
            await until(
              () =>
                ["available", "unavailable"].includes(
                  provider.latestAssessment?.status,
                ),
              20000,
              "ASSESSMENT_NOT_SETTLED",
            );
          current = {
            id,
            definition,
            directions: [],
            accepted: null,
            released: false,
            appendCount: 0,
            beforeCommitAppends: 0,
            wireChunks: [],
            wirePCM: [],
            wireReleased: false,
            syntheses: [],
            outputs: [],
          };
          emit({
            metric: "caseStart",
            id,
            cohort,
            sessionIndex: s + 1,
            definition,
            assessment: provider.latestAssessment,
          });
          const pcm = recordings[definition.text];
          if (!pcm) throw Error("FIXED_RECORDING_MISSING");
          const pcmPath = path.join(pcmRoot, "turn.pcm");
          fs.writeFileSync(pcmPath, Buffer.from(pcm, "base64"), {
            mode: 0o600,
          });
          send({
            op: "turn",
            id,
            path: pcmPath,
            interrupt: !!definition.interruption,
          });
          const desktop = await event(
            definition.interruption ? "turn_interrupted" : "turn_done",
            id,
          );
          const expectedPCM = Buffer.from(pcm, "base64");
          for (let i = 0; i < expectedPCM.length; i += 2) {
            const v = Math.fround(
              Math.fround(expectedPCM.readInt16LE(i) / 32768) * 32767,
            );
            expectedPCM.writeInt16LE(
              v < 0 ? -Math.round(-v) : Math.round(v),
              i,
            );
          }
          const wirePCM = Buffer.concat(current.wirePCM);
          let next = 0;
          const continuous = current.wireChunks.every((c) => {
            const yes = c.accepted && c.start === next;
            next += c.samples;
            return yes;
          });
          const r = {
            id,
            cohort,
            sessionIndex: s + 1,
            definition,
            desktop,
            interruptionMetricQualification: definition.interruption
              ? "media snapshot taken before 30 ms wait and press; no active Director or exact trigger cursor assertion"
              : null,
            wireContinuity: continuous,
            wireFinalSamples: current.finalWireSamples,
            expectedWireSamples: expectedPCM.length / 2,
            exactConvertedPCMParity: wirePCM.equals(expectedPCM),
            expectedWireSHA256: crypto
              .createHash("sha256")
              .update(expectedPCM)
              .digest("hex"),
            wireChunks: current.wireChunks,
            wireBytes: current.wirePCM.reduce((n, b) => n + b.length, 0),
            wireSHA256: crypto
              .createHash("sha256")
              .update(Buffer.concat(current.wirePCM))
              .digest("hex"),
            actual: current.accepted?.action ?? null,
            accepted: current.accepted,
            directions: current.directions,
            appendCount: current.appendCount,
            beforeCommitAppends: current.beforeCommitAppends,
            latestAssessment: provider.latestAssessment,
            hostStage: provider.scene.stage,
          };
          r.phraseEvidence = phraseEvidence(
            current.outputs,
            current.syntheses,
            desktopPCM.get(id),
            desktop.media.live,
            desktop.release_ack_ms ?? 0,
          );
          desktopPCM.delete(id);
          r.syntheses = current.syntheses.map((x) => ({
            text: x.text,
            slow: x.slow,
            samples: x.pcm.length / 2,
            pcmSHA256: crypto.createHash("sha256").update(x.pcm).digest("hex"),
            abortedAtReturn: x.abortedAtReturn,
          }));
          r.actionPass = r.actual === definition.expectedAction;
          r.workerReleaseToAccountedSoundMs =
            desktop.media.live.first_non_silent_played_ms;
          r.clientReleaseToAccountedSoundUpperBoundMs =
            r.workerReleaseToAccountedSoundMs === null
              ? null
              : r.workerReleaseToAccountedSoundMs +
                (desktop.release_ack_ms ?? 0);
          results.push(r);
          emit({ metric: "caseSummary", ...r });
          await sleep(300);
        }
        send({ op: "end" });
        await event("end");
        current = null;
        held?.release();
        held = null;
      }
    send({ op: "quit" });
    await until(() => workerExit !== null, 10000, "DESKTOP_EXIT_TIMEOUT");
    const radio = results.filter(
      (r) =>
        !r.definition.interruption &&
        ["clearance", "clarify", "complete"].includes(
          r.definition.expectedAction,
        ),
    );
    const latencies = radio
      .map((r) => r.clientReleaseToAccountedSoundUpperBoundMs)
      .filter(Number.isFinite)
      .sort((a, b) => a - b);
    const p95 =
      latencies.length === 24 * repeats
        ? latencies[Math.ceil(latencies.length * 0.95) - 1]
        : null;
    emit({
      metric: "cohortSummary",
      allCases: results.length,
      normalRadio: radio.length,
      expectedRadio: 24 * repeats,
      observedRadioOnsets: latencies.length,
      p95ClientReleaseToAccountedSoundUpperBoundMs: p95,
      wireParityFailures: results
        .filter(
          (r) =>
            !r.wireContinuity ||
            !r.exactConvertedPCMParity ||
            r.wireFinalSamples !== r.expectedWireSamples,
        )
        .map((r) => r.id),
      normalActionFailures: results
        .filter((r) => !r.definition.interruption && !r.actionPass)
        .map((r) => r.id),
      privateAudio,
      lateAudio: null,
      lateAudioQualification:
        "not inferred from successful admissions; inspect generation/abort raw logs independently",
      workerExit,
      workerFailure,
      populationComplete: results.length === 41 * repeats,
      acceptanceTargetMs: 2500,
      firstSoundLatencyOnlyAcceptance: p95 !== null && p95 <= 2500,
      firstUsefulInstruction:
        "independent semantic selection required from case phraseEvidence; onset/end bounds follow actual CPAL timeline, not duration extrapolation",
      semanticReviewRequired: true,
    });
    if (
      workerFailure ||
      workerExit !== 0 ||
      results.length !== 41 * repeats ||
      results.some(
        (r) =>
          (!r.definition.interruption && !r.actionPass) ||
          !r.wireContinuity ||
          !r.exactConvertedPCMParity ||
          r.wireFinalSamples !== r.expectedWireSamples,
      ) ||
      privateAudio
    )
      process.exitCode = 1;
  })()
    .catch((error) => {
      emit({
        metric: "fatal",
        reason:
          safeFailure(error) === "TRAINING_DESKTOP_RUN_FAILED" &&
          phase === "local_endpoint"
            ? "NATIVE_ENDPOINT_STARTUP_FAILED"
            : safeFailure(error),
        phase,
        action:
          phase === "local_endpoint" || phase === "local_setup"
            ? "Use a short canonical private temporary directory; native endpoint ancestry, permissions and ACL checks must pass."
            : phase === "role_voice_preflight"
              ? "Check the configured local MLX role voice service before starting another reviewed attempt."
              : "Check the retained desktop and component diagnostics before starting another reviewed attempt.",
        observedCases: results.length,
        populationComplete: false,
        p95Qualified: false,
      });
      process.exitCode = 1;
    })
    .finally(async () => {
      const failures = await support.cleanupOwned(
        [
          ["heldAssessment", () => held?.release()],
          [
            "desktop",
            async () => {
              if (worker && workerExit === null) {
                worker.stdin.end();
                await sleep(500);
                if (workerExit === null) {
                  worker.kill("SIGTERM");
                  const deadline = performance.now() + 5000;
                  while (workerExit === null && performance.now() < deadline)
                    await sleep(20);
                  if (workerExit === null)
                    throw Error("OWNED_DESKTOP_EXIT_TIMEOUT");
                }
              }
            },
          ],
          ["gateway", () => gateway?.close()],
          ["session", () => session?.close()],
        ],
        emit,
      );
      if (failures) process.exitCode = 1;
      if (directorTrace)
        emit({
          metric: "directorTraceCoverage",
          phase: "after_teardown",
          ...directorTrace.coverage(),
        });
      emit({ metric: "retainedErrors", stderr });
      const attestation = support.terminalFreezeAttestation(config);
      if (attestation.status !== "passed") process.exitCode = 1;
      emit(attestation);
    });
}
const support = require("./support.cjs");
async function main() {
  const config = support.loadRunConfig(process.env);
  if (process.argv[2] === "freeze") {
    const m = support.createFrozenManifest(config);
    console.log(
      JSON.stringify({
        metric: "frozen",
        sourceHead: m.sourceHead,
        plan: m.plan,
        manifestSHA256: support.sha(fs.readFileSync(config.manifestPath)),
      }),
    );
    return;
  }
  if (process.argv[2] !== "run")
    throw Error("EXPLICIT_FREEZE_OR_RUN_COMMAND_REQUIRED");
  if (process.env.KIKI_TEST_LIVE_APPROVED !== "1")
    throw Error("REVIEWED_OPERATOR_OPT_IN_REQUIRED");
  const reviewed = support.verifyRunFreeze(config);
  config.admission = support.freezeSnapshot(config);
  config.runId = support.claimRun(config, reviewed).runId;
  await run(config);
}
if (require.main === module)
  main().catch((error) => {
    console.error(
      JSON.stringify({
        code: safeFailure(error),
        action:
          "Check explicit input paths, fixed recording hashes, reviewed source freeze and operator opt-in.",
      }),
    );
    process.exitCode = 1;
  });
module.exports = { main };
