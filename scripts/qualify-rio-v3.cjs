"use strict";

const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const path = require("node:path");
const { builtBinary } = require("./native-build.ts");

assert.equal(
  process.argv.length,
  3,
  "Expected exactly one qualification route",
);
const route = process.argv[2];
assert.ok(
  ["local", "protected"].includes(route),
  "Expected local or protected",
);
assert.equal(
  process.platform,
  "darwin",
  "Requires the native macOS Frontend worker",
);
const worker = builtBinary(
  [
    "test",
    "-p",
    "kiki-desktop",
    "--bin",
    "kiki-desktop",
    "--no-default-features",
    "--no-run",
  ],
  "kiki-desktop",
);
const core = builtBinary(
  ["build", "-p", "kiki-headless", "--no-default-features"],
  "kiki-headless",
);

function verify(packageName, tests) {
  const result = spawnSync(
    "go",
    [
      "test",
      "-mod=readonly",
      "-count=1",
      "-json",
      "-timeout=2m",
      "-run",
      "^(" + tests.join("|") + ")$",
      packageName,
    ],
    {
      cwd: path.resolve(__dirname, "../kiki-rio"),
      env: {
        ...process.env,
        KIKI_APPLE_FRONTEND_WORKER: worker,
        KIKI_APPLE_VOICE_ROUTE: route,
        KIKI_RIO_TEST_CORE: core,
      },
      encoding: "utf8",
      timeout: 180_000,
      killSignal: "SIGKILL",
      maxBuffer: 12 * 1024 * 1024,
    },
  );
  if (result.error) throw result.error;
  const passed = new Set();
  for (const line of result.stdout.split(/\r?\n/).filter(Boolean)) {
    const event = JSON.parse(line);
    if (event.Action === "output") process.stdout.write(event.Output);
    if (event.Test && event.Action === "skip")
      throw new Error("Skipped qualification test " + event.Test);
    if (event.Action === "pass" && tests.includes(event.Test))
      passed.add(event.Test);
  }
  assert.equal(result.status, 0, result.stderr || "Go qualification failed");
  assert.deepEqual(
    [...passed].sort(),
    [...tests].sort(),
    "Missing executed test",
  );
}

verify("./internal/pairing", ["TestAppleFrontendVoiceJourney"]);
console.log(
  "PASS native Frontend and Go Rio: PTT capture, digital playback, End and fresh Start",
);
verify("./internal/voice", [
  "TestDCSNativeFixture",
  // Rio now hosts the Fallon lesson. Exercise its spoken briefing and
  // playback in both paired and standalone sessions, plus retirement.
  "TestTrainingProduct",
  "TestRioTrainingEnd",
  "TestRioTrainingDispatchRetirement",
  "TestRioTrainingCanceledBrief",
  "TestRioTrainingLateSynthesisFailure",
  "TestRioTrainingDeadline",
  "TestRealtimeNullEndDisposesPendingSetup",
  "TestRealtimeProviderLossAbortsWhileFinalIsQueued",
]);
// Keep the phase identifier consumed by the Apple qualification report.
console.log(
  "PASS authenticated simulated Core outcomes, hosted Fallon briefing and voice retirement",
);
