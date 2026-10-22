"use strict";
const fs = require("node:fs"),
  crypto = require("node:crypto");
const { fixedPlan, nearestRank } = require("./support.cjs");
const policy = require("./semantic-policy.json");
const sha = (x) => crypto.createHash("sha256").update(x).digest("hex");
const parseLog = (text) =>
  text.split("\n").flatMap((line) => {
    try {
      return [JSON.parse(line)];
    } catch {
      return [];
    }
  });
function blind(events, cohort) {
  if (!Number.isInteger(cohort) || cohort < 1 || cohort > 5)
    throw Error("COHORT_1_TO_5_REQUIRED");
  const prefix = `c${cohort}-`,
    texts = new Map(),
    summaries = [],
    started = [];
  for (const x of events) {
    if (x.metric === "caseStart" && x.id?.startsWith(prefix))
      started.push(x.id);
    if (x.metric === "publicTranscript" && x.caseId?.startsWith(prefix)) {
      const role = x.args?.[1];
      if (role !== "rio" && role !== "pilot") continue;
      const item = texts.get(x.caseId) || { rio: [], pilot: [] };
      item[role].push({
        sequence: item[role].length + 1,
        text: x.args[2],
        final: x.args[3] === true,
      });
      texts.set(x.caseId, item);
    }
    if (x.metric === "caseSummary" && x.id?.startsWith(prefix))
      summaries.push(x);
  }
  const cases = summaries.map((x) => {
    const publicEvents = texts.get(x.id) || { rio: [], pilot: [] };
    const interruption = x.definition.interruption === true,
      deviceComplete = x.desktop.media?.live?.completed === true;
    const latest = x.latestAssessment;
    return {
      id: x.id,
      definition: x.definition,
      actual: x.actual,
      accepted: x.accepted,
      directions: x.directions,
      hostStage: x.hostStage,
      publicPilotFinalEvents: publicEvents.pilot.filter((p) => p.final),
      publicRioFinalEvents: publicEvents.rio.filter((p) => p.final),
      publicRioNonfinalEvents: publicEvents.rio.filter((p) => !p.final),
      publicTranscriptSemantics:
        "Final=true events are full generated transcripts. Nonfinal Realtime Instructor events are token deltas, while tower nonfinal events are cumulative phrase previews. Nonfinal text is retained verbatim and must not be concatenated generically or assumed fully heard.",
      playbackEvidence: {
        deviceAccountedComplete: deviceComplete,
        intentionalInterruption: interruption,
        classification: interruption
          ? "generated_or_partial_text_not_qualified_fully_heard"
          : deviceComplete
            ? "device_accounted_complete_output_not_acoustic_confirmation"
            : "playback_completion_not_qualified",
        interruptionSnapshotQualification: interruption
          ? "Driver media snapshot precedes its 30 ms wait and PTT press; no exact interrupt cursor assertion."
          : null,
      },
      latestAssessment: latest
        ? {
            status: latest.status,
            finalTranscript: latest.finalTranscript,
            stage: latest.stage,
            reference: latest.reference,
            value: latest.value,
          }
        : null,
      phrases: (x.phraseEvidence?.phrases || []).map((p) => ({
        index: p.index,
        text: p.text,
      })),
      mappingComplete: x.phraseEvidence?.completePhraseMapping === true,
    };
  });
  const completedIds = new Set(cases.map((x) => x.id));
  const projection = {
    cohort,
    observedCases: cases.length,
    declaredCases: 41,
    populationComplete: cases.length === 41,
    startedWithoutSummary: started.filter((id) => !completedIds.has(id)),
    policy,
    qualification:
      "Timing-blinded generated public speech and exact phrase text only; generated text does not prove full playback or acoustic sound.",
    cases,
  };
  const declaration = events.find((e) => e.metric === "runPlan");
  const evidenceSource = {
    runId: declaration?.runId ?? null,
    frozenManifestSHA256: declaration?.frozenManifestSHA256 ?? null,
  };
  return {
    ...projection,
    evidenceSource,
    evidenceSHA256: sha(JSON.stringify({ evidenceSource, ...projection })),
  };
}
function auditTrace(events) {
  const coverage = events.find((e) => e.metric === "directorTraceCoverage");
  if (!coverage) throw Error("AFTER_TEARDOWN_COVERAGE_REQUIRED");
  const trace = events.filter((e) => e.metric === "directorTrace"),
    by = (k) => trace.filter((e) => e.kind === k),
    hash = sha,
    errors = [];
  const counts = {};
  for (const e of trace) counts[e.kind] = (counts[e.kind] ?? 0) + 1;
  if (trace.some((e, i) => e.sequence !== i + 1))
    errors.push("TRACE_SEQUENCE_NOT_CONTIGUOUS");
  const attempts = by("providerSendAttempt"),
    dispatch = by("socketSendDispatch"),
    packetJoins = attempts.map((a) => {
      const d = dispatch.filter((d) => d.packetId === a.packetId),
        providerReturn = trace.filter(
          (d) =>
            ["providerSendReturned", "providerSendThrow"].includes(d.kind) &&
            d.packetId === a.packetId,
        ),
        socketReturn = trace.filter(
          (d) =>
            ["socketSendReturned", "socketSendThrow"].includes(d.kind) &&
            d.packetId === a.packetId,
        );
      return {
        packetId: a.packetId,
        connectionId: a.connectionId,
        type: a.payload.type,
        dispatchCount: d.length,
        dispatchPayloadMatches:
          d.length === 1 &&
          JSON.stringify(d[0].payload) === JSON.stringify(a.payload),
        providerReturns: providerReturn.length,
        socketReturns: socketReturn.length,
        providerThrew: providerReturn.some(
          (x) => x.kind === "providerSendThrow",
        ),
        socketThrew: socketReturn.some((x) => x.kind === "socketSendThrow"),
      };
    });
  const requests = by("requestTextCall").map((r) => {
    const issued = attempts.filter(
        (a) =>
          a.localRequestId === r.localRequestId &&
          a.payload.type === "response.create",
      ),
      returns = by("requestTextReturned").filter(
        (x) => x.localRequestId === r.localRequestId,
      ),
      settled = by("requestTextSettled").filter(
        (x) => x.localRequestId === r.localRequestId,
      ),
      terminal = by("sourceTextTerminal").filter(
        (x) => x.localRequestId === r.localRequestId,
      ),
      wireMatches = issued.map((a) => {
        let response;
        try {
          response = JSON.parse(a.payload.response.text);
        } catch {}
        return {
          packetId: a.packetId,
          conversationNone: response?.conversation === "none",
          exactInputMatches:
            response?.input?.[0]?.content?.[0]?.text ===
            r.serializedInput?.text,
        };
      });
    return {
      localRequestId: r.localRequestId,
      jobId: r.jobId,
      caseId: r.caseId,
      connectionId: r.connectionId,
      inputExact: r.input?.exact === true,
      serializedHashMatches:
        !!r.serializedInput &&
        hash(r.serializedInput.text) === r.serializedInput.sha256,
      isolated: r.options.isolated,
      onArguments: r.options.onArguments,
      returned: returns.length,
      settled: settled.map((s) => ({
        status: s.status,
        signalAborted: s.signalAborted,
        caseId: s.caseId,
      })),
      sourceTerminal: terminal.map((t) => ({
        sourceRequestId: t.sourceRequestId,
        responseId: t.responseId,
        outcome: t.outcome,
        connectionId: t.connectionId,
      })),
      wireMatches,
    };
  });
  const observations = by("observeCall").map((o) => {
    const u = by("updateContextCall").filter(
        (x) => x.observeId === o.observeId,
      ),
      a = attempts.filter(
        (x) =>
          x.observeId === o.observeId &&
          x.payload.type === "conversation.item.create",
      );
    let observedStateMatches = null;
    if (u.length === 1 && u[0].payload?.exact && o.payload?.exact)
      try {
        observedStateMatches =
          JSON.parse(u[0].payload.text).state === o.payload.text;
      } catch {}
    const wireMatches = a.map((x) => {
      let item;
      try {
        item = JSON.parse(x.payload.item.text);
      } catch {}
      return {
        packetId: x.packetId,
        systemTextMatchesUpdateContext:
          u.length === 1 && item?.content?.[0]?.text === u[0].payload.text,
      };
    });
    return {
      observeId: o.observeId,
      caseId: o.caseId,
      exact: o.payload?.exact === true,
      updateCalls: u.length,
      observedStateMatches,
      sends: wireMatches,
    };
  });
  return {
    coverage,
    traceEvents: trace.length,
    eventsAfterCoverage: events
      .slice(events.indexOf(coverage) + 1)
      .filter((e) => e.metric === "directorTrace").length,
    counts,
    errors,
    packetJoinFailures: packetJoins.filter(
      (p) =>
        p.dispatchCount !== 1 ||
        !p.dispatchPayloadMatches ||
        p.providerReturns !== 1 ||
        p.socketReturns !== 1,
    ),
    requestJoinFailures: requests.filter(
      (r) =>
        !r.jobId ||
        !r.inputExact ||
        !r.serializedHashMatches ||
        !r.isolated ||
        r.returned !== 1 ||
        r.settled.length !== 1 ||
        r.sourceTerminal.length !== 1 ||
        r.wireMatches.length !== 1 ||
        r.wireMatches.some((w) => !w.conversationNone || !w.exactInputMatches),
    ),
    observationJoinFailures: observations.filter(
      (o) =>
        !o.exact ||
        o.updateCalls !== 1 ||
        o.observedStateMatches !== true ||
        o.sends.some((s) => !s.systemTextMatchesUpdateContext),
    ),
    observeCallsWithoutSocketDispatch: observations
      .filter((o) => o.sends.length === 0)
      .map((o) => o.observeId),
    packetJoins,
    requests,
    observations,
  };
}
function freezeEvidence(events) {
  const declarations = events.filter((e) => e.metric === "runPlan"),
    proofs = events.filter((e) => e.metric === "terminalFreezeAttestation"),
    declaration = declarations[0],
    proof = proofs[0];
  const qualified =
    declarations.length === 1 &&
    proofs.length === 1 &&
    proof.status === "passed" &&
    proof.afterCleanup === true &&
    ["runId", "sourceHead", "frozenManifestSHA256", "configSHA256"].every(
      (key) =>
        typeof declaration[key] === "string" &&
        declaration[key].length > 0 &&
        proof[key] === declaration[key],
    );
  return {
    qualified,
    proof: proof ?? null,
    qualification:
      "Admission and after-cleanup snapshots only; immutable source custody is required throughout the run. Missing or mismatched proof permits descriptive statistics only.",
  };
}
function analyze(events, reviews) {
  const declaration = events.find((e) => e.metric === "runPlan");
  if (!declaration) throw Error("DECLARED_RUN_PLAN_REQUIRED");
  const freeze = freezeEvidence(events);
  const plan = fixedPlan(declaration.stage, declaration.cohorts),
    summary = events.find((e) => e.metric === "cohortSummary");
  if (!summary && !events.some((e) => e.metric === "fatal"))
    throw Error("TERMINAL_RUN_REQUIRED");
  const workload = require("./workload.json"),
    expectedCases = new Map();
  for (let c = 1; c <= plan.cohorts; c++)
    workload.sessions.forEach((session, si) => {
      session.turns.forEach((turn, ti) => {
        expectedCases.set(`c${c}-s${si + 1}-t${ti + 1}-${turn.name}`, turn);
      });
    });
  const cases = events.filter((e) => e.metric === "caseSummary"),
    seen = new Set(),
    reviewMap = new Map();
  for (const c of cases) {
    if (seen.has(c.id)) throw Error("DUPLICATE_CASE");
    seen.add(c.id);
  }
  for (const r of reviews) {
    if (reviewMap.has(r.id)) throw Error("DUPLICATE_SEMANTIC_REVIEW");
    reviewMap.set(r.id, r);
  }
  const normal = cases.filter((x) => !x.definition.interruption),
    radio = normal.filter((x) =>
      ["clearance", "clarify", "complete"].includes(
        x.definition.expectedAction,
      ),
    ),
    instructor = normal.filter((x) => !radio.includes(x)),
    probes = cases.filter((x) => x.definition.interruption);
  const selectedRadio = radio.map((x) => {
    const review = reviewMap.get(x.id),
      index = review?.firstUsefulPhraseIndex,
      e = x.phraseEvidence,
      phrase = Number.isInteger(index)
        ? e?.phrases?.find((p) => p.index === index)
        : null,
      text = review?.firstUsefulPhraseText,
      textMatches =
        text === undefined ||
        text === null ||
        (typeof text === "string" &&
          !!phrase &&
          text.trim() === phrase.text.trim()),
      qualified =
        !!review &&
        !!phrase &&
        e?.completePhraseMapping === true &&
        e?.exactDesktopPublicParity === true &&
        textMatches &&
        review.firstUsefulSelectionQualified !== false;
    return {
      id: x.id,
      correctness: review?.correctness ?? "missing-review",
      instructionCorrect:
        review?.correctness === "pass" &&
        review.usefulInstructionCorrect !== false,
      firstUsefulPhraseIndex: index ?? null,
      firstUsefulPhraseText: phrase?.text ?? null,
      selectionQualified: qualified,
      reviewTextMatches: textMatches,
      firstSoundUpperBoundMs:
        x.clientReleaseToAccountedSoundUpperBoundMs ?? null,
      selectedPhraseOnsetUpperBoundMs: qualified
        ? phrase.onsetAccountedUpperBoundMs
        : null,
      selectedPhraseFullyHeardUpperBoundMs: qualified
        ? phrase.fullyHeardAccountedUpperBoundMs
        : null,
    };
  });
  const semanticCounts = (items, declared) => ({
    declared,
    observed: items.length,
    pass: items.filter((x) => reviewMap.get(x.id)?.correctness === "pass")
      .length,
    fail: items.filter((x) => reviewMap.get(x.id)?.correctness === "fail")
      .length,
    uncertain: items.filter(
      (x) => reviewMap.get(x.id)?.correctness === "uncertain",
    ).length,
    missingReview: items.filter((x) => !reviewMap.has(x.id)).length,
  });
  const trace = auditTrace(events),
    parity = {
      allCaseWireParityFailures: cases
        .filter(
          (x) =>
            !x.wireContinuity ||
            !x.exactConvertedPCMParity ||
            x.wireFinalSamples !== x.expectedWireSamples,
        )
        .map((x) => x.id),
      normalDesktopPublicPCMParityFailures: normal
        .filter((x) => !x.phraseEvidence?.exactDesktopPublicParity)
        .map((x) => x.id),
      radioExactPhraseMappingFailures: radio
        .filter((x) => !x.phraseEvidence?.completePhraseMapping)
        .map((x) => x.id),
      radioUsefulSelectionMissing: selectedRadio
        .filter((x) => !x.selectionQualified)
        .map((x) => x.id),
    },
    semantics = {
      normal: semanticCounts(normal, 39 * plan.cohorts),
      radio: semanticCounts(radio, plan.normalRadio),
      instructor: semanticCounts(instructor, plan.normalInstructor),
      rawActionMismatchesRetained: normal
        .filter((x) => !x.actionPass)
        .map((x) => ({
          id: x.id,
          expected: x.definition.expectedAction,
          actual: x.actual,
          correctness: reviewMap.get(x.id)?.correctness ?? "missing-review",
        })),
    };
  const caseIdentityFailures = cases
      .filter(
        (c) =>
          !expectedCases.has(c.id) ||
          JSON.stringify(c.definition) !==
            JSON.stringify(expectedCases.get(c.id)),
      )
      .map((c) => c.id),
    missingCaseIds = [...expectedCases.keys()].filter((id) => !seen.has(id));
  const firstSound = nearestRank(
      selectedRadio.map((x) => x.firstSoundUpperBoundMs),
      plan.normalRadio,
    ),
    populationComplete =
      caseIdentityFailures.length === 0 &&
      missingCaseIds.length === 0 &&
      cases.length === plan.allCases &&
      radio.length === plan.normalRadio &&
      instructor.length === plan.normalInstructor &&
      probes.length === plan.intentionalProbes &&
      summary?.populationComplete === true;
  return {
    plan,
    caseIdentityFailures,
    missingCaseIds,
    expectedPopulation: {
      allCases: plan.allCases,
      normalRadio: plan.normalRadio,
      normalInstructor: plan.normalInstructor,
      intentionalProbes: plan.intentionalProbes,
    },
    observedPopulation: {
      allCases: cases.length,
      normalRadio: radio.length,
      normalInstructor: instructor.length,
      intentionalProbes: probes.length,
    },
    populationComplete,
    radioFirstSound: firstSound,
    radioFirstUsefulPhraseOnset: nearestRank(
      selectedRadio.map((x) => x.selectedPhraseOnsetUpperBoundMs),
      plan.normalRadio,
    ),
    radioFirstUsefulPhraseFullyHeard: nearestRank(
      selectedRadio.map((x) => x.selectedPhraseFullyHeardUpperBoundMs),
      plan.normalRadio,
    ),
    radioCorrectUsefulPhraseOnset: nearestRank(
      selectedRadio.map((x) =>
        x.instructionCorrect ? x.selectedPhraseOnsetUpperBoundMs : null,
      ),
      plan.normalRadio,
    ),
    radioCorrectUsefulPhraseFullyHeard: nearestRank(
      selectedRadio.map((x) =>
        x.instructionCorrect ? x.selectedPhraseFullyHeardUpperBoundMs : null,
      ),
      plan.normalRadio,
    ),
    firstSoundLatencyOnlyTargetMet:
      freeze.qualified &&
      populationComplete &&
      firstSound.complete &&
      firstSound.p95Ms <= 2500,
    freezeEvidence: freeze,
    descriptiveOnly: !freeze.qualified,
    semantics,
    parity,
    selectedRadio,
    trace,
    rawCohortSummary: summary ?? null,
    fatalEvents: events.filter((e) => e.metric === "fatal"),
    overallAcceptance:
      freeze.qualified &&
      plan.stage === "acceptance" &&
      populationComplete &&
      semantics.normal.pass === 39 * plan.cohorts &&
      Object.values(parity).every((x) => x.length === 0) &&
      firstSound.complete &&
      firstSound.p95Ms <= 2500 &&
      summary?.workerExit === 0 &&
      summary?.workerFailure === false &&
      summary?.privateAudio === 0 &&
      trace.coverage.events === trace.traceEvents &&
      trace.requests.length >= 39 * plan.cohorts &&
      trace.coverage.requests === trace.requests.length &&
      trace.coverage.observations === trace.observations.length &&
      trace.coverage.gap === false &&
      trace.coverage.sinkFailures === 0 &&
      trace.coverage.captureOmissions === 0 &&
      trace.errors.length === 0 &&
      trace.packetJoinFailures.length === 0 &&
      trace.requestJoinFailures.length === 0 &&
      trace.observationJoinFailures.length === 0 &&
      trace.observeCallsWithoutSocketDispatch.length === 0 &&
      trace.eventsAfterCoverage === 0 &&
      events.filter((e) => e.metric === "directorRequest").length ===
        trace.requests.length &&
      trace.counts.jobCreated >= trace.requests.length &&
      !events.some((e) =>
        ["fatal", "cleanupFailure", "desktopProcessFailed"].includes(e.metric),
      )
        ? null
        : false,
    overallAcceptanceQualification:
      "Null means all automated sample gates passed but independent safety and final-owner adjudication remain required. Independent correctness and safety adjudication required. Latency-only results do not establish overall acceptance; qualification stage is never a120-radio population.",
    policy,
  };
}
function bindReviews(events, envelopes) {
  const declaration = events.find((e) => e.metric === "runPlan");
  if (!declaration?.runId || !declaration?.frozenManifestSHA256)
    throw Error("UNIQUE_CURRENT_RUN_IDENTITY_REQUIRED");
  const plan = fixedPlan(declaration.stage, declaration.cohorts),
    seen = new Set(),
    entries = [];
  for (const envelope of envelopes) {
    const cohort = envelope?.cohort;
    if (
      !Number.isInteger(cohort) ||
      cohort < 1 ||
      cohort > plan.cohorts ||
      seen.has(cohort)
    )
      throw Error("UNIQUE_REVIEW_COHORT_REQUIRED");
    seen.add(cohort);
    const projection = blind(events, cohort);
    if (
      !projection.populationComplete ||
      envelope.evidenceSHA256 !== projection.evidenceSHA256 ||
      !Array.isArray(envelope.cases)
    )
      throw Error("REVIEW_MUST_BIND_COMPLETE_CURRENT_COHORT_EVIDENCE");
    for (const entry of envelope.cases) {
      if (typeof entry.id !== "string" || !entry.id.startsWith(`c${cohort}-`))
        throw Error("REVIEW_CASE_COHORT_MISMATCH");
      entries.push(entry);
    }
  }
  return entries;
}
function main() {
  const [mode, input, ...args] = process.argv.slice(2);
  if (!input) throw Error("EXPLICIT_LOG_REQUIRED");
  const raw = fs.readFileSync(input),
    events = parseLog(raw.toString());
  let value;
  if (mode === "blind") value = blind(events, Number(args[0]));
  else if (mode === "audit") value = auditTrace(events);
  else if (mode === "measure") {
    const reviews = bindReviews(
      events,
      args.map((p) => JSON.parse(fs.readFileSync(p))),
    );
    value = analyze(events, reviews);
  } else throw Error("EXPLICIT_BLIND_AUDIT_OR_MEASURE_REQUIRED");
  console.log(
    JSON.stringify(
      mode === "blind" ? value : { rawLogSHA256: sha(raw), ...value },
      null,
      2,
    ),
  );
}
if (require.main === module) main();
module.exports = {
  blind,
  analyze,
  auditTrace,
  parseLog,
  bindReviews,
  freezeEvidence,
};
