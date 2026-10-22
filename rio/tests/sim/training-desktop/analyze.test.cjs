"use strict";
const assert = require("node:assert/strict"),
  { test } = require("node:test");
const { blind, analyze, auditTrace } = require("./analyze.cjs");
test("semantic projection excludes clocks, PCM and sample positions", () => {
  const id = "c1-s1-t1-begin",
    events = [
      {
        metric: "publicTranscript",
        caseId: id,
        args: ["op", "rio", "Full generated briefing", true],
        elapsedMs: 999,
      },
      {
        metric: "caseSummary",
        id,
        definition: { name: "begin", expectedAction: "brief" },
        actual: "brief",
        hostStage: "initial",
        desktop: {
          media: { live: { completed: true, cursor_timeline: [[1, 40, 999]] } },
        },
        phraseEvidence: {
          completePhraseMapping: true,
          phrases: [
            {
              index: 0,
              text: "Begin the task",
              startSample: 4,
              onsetAccountedUpperBoundMs: 999,
            },
          ],
        },
      },
    ];
  const x = blind(events, 1);
  assert.equal(
    x.cases[0].publicRioFinalEvents[0].text,
    "Full generated briefing",
  );
  const text = JSON.stringify(x);
  for (const forbidden of [
    "elapsedMs",
    "cursor_timeline",
    "startSample",
    "onsetAccountedUpperBoundMs",
  ])
    assert(!text.includes(forbidden));
  assert.equal(x.populationComplete, false);
});
test("analysis retains incomplete declared denominator and missing semantic reviews", () => {
  const events = [
    { metric: "runPlan", stage: "acceptance", cohorts: 5 },
    { metric: "cohortSummary", populationComplete: false },
    {
      metric: "directorTraceCoverage",
      events: 0,
      gap: false,
      sinkFailures: 0,
      captureOmissions: 0,
    },
  ];
  const x = analyze(events, []);
  assert.equal(x.expectedPopulation.normalRadio, 120);
  assert.equal(x.populationComplete, false);
  assert.equal(x.radioFirstSound.p95Ms, null);
  assert.equal(x.overallAcceptance, false);
});
test("wrong selected instructions remain in the population and invalidate correct-useful qualification", () => {
  const id = "c1-s1-t2-retry",
    e = {
      metric: "caseSummary",
      id,
      definition: { expectedAction: "clarify" },
      actionPass: true,
      actual: "clarify",
      wireContinuity: true,
      exactConvertedPCMParity: true,
      wireFinalSamples: 2,
      expectedWireSamples: 2,
      clientReleaseToAccountedSoundUpperBoundMs: 1,
      phraseEvidence: {
        exactDesktopPublicParity: true,
        completePhraseMapping: true,
        phrases: [
          {
            index: 0,
            text: "Wrong retry",
            onsetAccountedUpperBoundMs: 3,
            fullyHeardAccountedUpperBoundMs: 4,
          },
        ],
      },
    },
    events = [
      { metric: "runPlan", stage: "qualification", cohorts: 1 },
      { metric: "cohortSummary", populationComplete: false },
      { metric: "directorTraceCoverage", events: 0 },
      e,
    ],
    review = {
      id,
      correctness: "fail",
      firstUsefulPhraseIndex: 0,
      firstUsefulPhraseText: "Wrong retry",
    };
  const x = analyze(events, [review]);
  assert.equal(x.selectedRadio.length, 1);
  assert.equal(x.selectedRadio[0].selectedPhraseOnsetUpperBoundMs, 3);
  assert.equal(x.selectedRadio[0].instructionCorrect, false);
  assert.equal(x.radioCorrectUsefulPhraseOnset.finite, 0);
  assert.equal(x.semantics.normal.fail, 1);
});
test("trace discontinuities remain visible", () => {
  const x = auditTrace([
    { metric: "directorTrace", sequence: 2, kind: "connectCall" },
    {
      metric: "directorTraceCoverage",
      events: 1,
      gap: false,
      sinkFailures: 0,
      captureOmissions: 0,
    },
  ]);
  assert(x.errors.includes("TRACE_SEQUENCE_NOT_CONTIGUOUS"));
  assert.equal(x.traceEvents, 1);
});

test("review envelopes bind stable completed cohort evidence and unique run identity", () => {
  const { bindReviews } = require("./analyze.cjs"),
    workload = require("./workload.json"),
    events = [
      {
        metric: "runPlan",
        runId: "runA",
        frozenManifestSHA256: "freeze",
        stage: "qualification",
        cohorts: 1,
      },
    ];
  workload.sessions.forEach((session, si) => {
    session.turns.forEach((definition, ti) => {
      events.push({
        metric: "caseSummary",
        id: `c1-s${si + 1}-t${ti + 1}-${definition.name}`,
        definition,
        desktop: { media: { live: { completed: true } } },
      });
    });
  });
  const projection = blind(events, 1),
    review = {
      cohort: 1,
      evidenceSHA256: projection.evidenceSHA256,
      cases: projection.cases.map((c) => ({ id: c.id, correctness: "pass" })),
    };
  assert.equal(bindReviews(events, [review]).length, 41);
  const growing = [
    ...events,
    { metric: "caseStart", id: "c2-s1-t1-begin", elapsedMs: 999 },
  ];
  assert.equal(blind(growing, 1).evidenceSHA256, projection.evidenceSHA256);
  assert.equal(bindReviews(growing, [review]).length, 41);
  const other = events.map((e) =>
    e.metric === "runPlan" ? { ...e, runId: "runB" } : e,
  );
  assert.throws(() => bindReviews(other, [review]));
  assert.throws(() =>
    bindReviews(events, [{ ...review, evidenceSHA256: "stale" }]),
  );
  assert.throws(() => bindReviews(events, [review, review]));
});

test("acceptance requires one matching after-cleanup freeze attestation; archival statistics remain descriptive", () => {
  const { freezeEvidence } = require("./analyze.cjs");
  const declaration = {
    metric: "runPlan",
    runId: "run",
    sourceHead: "head",
    frozenManifestSHA256: "freeze",
    configSHA256: "config",
  };
  const proof = {
    ...declaration,
    metric: "terminalFreezeAttestation",
    status: "passed",
    afterCleanup: true,
  };
  assert.equal(freezeEvidence([declaration, proof]).qualified, true);
  assert.equal(freezeEvidence([declaration]).qualified, false);
  assert.equal(freezeEvidence([declaration, proof, proof]).qualified, false);
  for (const field of [
    "runId",
    "sourceHead",
    "frozenManifestSHA256",
    "configSHA256",
    "status",
    "afterCleanup",
  ]) {
    assert.equal(
      freezeEvidence([declaration, { ...proof, [field]: "changed" }]).qualified,
      false,
    );
  }
  const old = analyze(
    [
      { metric: "runPlan", stage: "acceptance", cohorts: 5 },
      { metric: "fatal" },
      { metric: "directorTraceCoverage", events: 0 },
    ],
    [],
  );
  assert.equal(old.freezeEvidence.qualified, false);
  assert.equal(old.firstSoundLatencyOnlyTargetMet, false);
  assert.equal(old.radioFirstSound.declared, 120);
});
