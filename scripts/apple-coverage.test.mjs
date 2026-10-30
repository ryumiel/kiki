import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  desktopTestBuildArgs,
  validateDesktopCoverage,
} from "./apple-coverage.mjs";
import { loadOwnership } from "./ci-coverage.mjs";

const context = loadOwnership();
// Frozen producer input is retained unchanged on disk, independent of manifest.
const fixture = JSON.parse(
  readFileSync(
    new URL("./fixtures/apple-desktop-coverage.json", import.meta.url),
    "utf8",
  ),
);
// Explicit synthetic variant for the approved tools feature forwarding. Keep
// the historical source fixture bytes unchanged; this models new feature labels
// and never relabels historical native evidence as a current compilation.
for (const a of fixture.compilerArtifacts) {
  if (a.package === "kiki-tools")
    a.features = [
      "audio-hardware",
      "default",
      "gamepad",
      "scenario-yaml",
      "vosk-recognition",
    ];
}

const checkout = "a".repeat(40); // Synthetic variant, not the historical checkout.
// Explicit synthetic current-source membership; historical fixture stays at223.
const mediaAddition =
  "native_media::tests::raw_packet_queue_reports_loss_when_worker_is_held";
fixture.inventory.push(mediaAddition);
fixture.outcomes[mediaAddition] = "ok";
function evidence() {
  return {
    args: [...desktopTestBuildArgs],
    checkout,
    compilerMessages: fixture.compilerArtifacts
      .map((a) =>
        JSON.stringify({
          ...a,
          reason: "compiler-artifact",
          package_id: context.metadata.packages.find(
            (p) => p.name === a.package,
          ).id,
          executable: a.executable ? "/fixture/kiki-desktop-test" : null,
        }),
      )
      .join("\n"),
    inventory: [...fixture.inventory],
    outcomes: { ...fixture.outcomes },
  };
}
function check(actual = evidence(), expected = checkout, ownership = context) {
  return validateDesktopCoverage(ownership, actual, expected);
}

test("real guard accepts explicit synthetic forwarding variant only as partial desktop-test evidence", () => {
  const result = check();
  assert.deepEqual(result.guard, {
    configuration: "apple-macos-desktop-tests",
    execution: "valid",
    laneQualified: false,
  });
  assert.equal(result.actual.defaultFeatures, false);
  assert(
    result.actual.resolvedWorkspaceFeatures
      .find((r) => r.package === "kiki-runtime")
      .features.includes("audio-hardware"),
  );
});

test("removing a test from both discovery and outcomes still fails fixed expectations", () => {
  const actual = evidence();
  const name = actual.inventory.find((n) =>
    n.startsWith("native_media::tests::"),
  );
  actual.inventory = actual.inventory.filter((n) => n !== name);
  delete actual.outcomes[name];
  assert.throws(() => check(actual), /expected test member/);
});

test("actual compiler features, outcomes, source and invocation cannot borrow expected claims", () => {
  for (const mutate of [
    (a) => {
      a.checkout = "b".repeat(40);
    },
    (a) => {
      a.args[a.args.indexOf("--target") + 1] = "aarch64-apple-ios-sim";
    },
    (a) => {
      a.args = a.args.filter((arg) => arg !== "--no-default-features");
    },
    (a) => {
      a.outcomes[a.inventory[0]] = "ignored";
    },
    (a) => {
      a.inventory.push(a.inventory[0]);
    },
    (a) => {
      a.compilerMessages = a.compilerMessages
        .split("\n")
        .map((line) => {
          const r = JSON.parse(line);
          if (r.package === "kiki-runtime") r.features = [];
          return JSON.stringify(r);
        })
        .join("\n");
    },
    (a) => {
      a.compilerMessages = a.compilerMessages
        .split("\n")
        .filter((line) => !JSON.parse(line).executable)
        .join("\n");
    },
  ]) {
    const actual = evidence();
    mutate(actual);
    assert.throws(() => check(actual));
  }
  assert.throws(
    () => validateDesktopCoverage(context, evidence(), undefined),
    /expected checkout/,
  );
});

test("changed ownership exclusions and actual target policy fail through the shared API", () => {
  const ownership = structuredClone(context);
  ownership.manifest.exclusions.pop();
  assert.throws(() => check(evidence(), checkout, ownership));
  const targets = structuredClone(context);
  targets.metadata.packages
    .find((p) => p.name === "kiki-desktop")
    .targets.find((t) => t.kind.includes("bin")).doctest = true;
  assert.throws(() => check(evidence(), checkout, targets));
});

test("pre-forwarding historical feature labels cannot qualify the changed tools configuration", () => {
  const actual = evidence();
  actual.compilerMessages = actual.compilerMessages
    .split("\n")
    .map((line) => {
      const record = JSON.parse(line);
      if (
        record.package_id ===
        context.metadata.packages.find((p) => p.name === "kiki-tools").id
      )
        record.features = ["default", "scenario-yaml"];
      return JSON.stringify(record);
    })
    .join("\n");
  assert.throws(() => check(actual), /resolved workspace features/);
});
