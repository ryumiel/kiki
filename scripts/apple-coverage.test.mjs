import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  desktopTestBuildArgs,
  validateDesktopCoverage,
} from "./apple-coverage.mjs";
import { loadCoverage } from "./ci-coverage.mjs";

const context = loadCoverage();
// Synthetic compiler and independent list/outcome data; no native claim.
const fixture = JSON.parse(
  readFileSync(
    new URL("./fixtures/apple-desktop-coverage.json", import.meta.url),
    "utf8",
  ),
);
const checkout = "a".repeat(40);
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
    listing: fixture.listing,
    output: fixture.output,
  };
}
function check(actual = evidence(), expected = checkout, ownership = context) {
  return validateDesktopCoverage(ownership, actual, expected);
}

test("real guard accepts synthetic current membership and forwarding only as partial desktop-test evidence", () => {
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

test("current new discovery is accepted without editing the policy; missing outcome is rejected", () => {
  const actual = evidence();
  actual.inventory.push("native_media::tests::new_current_case");
  actual.inventory.sort();
  actual.outcomes["native_media::tests::new_current_case"] = "ok";
  actual.listing =
    actual.inventory.map((n) => `${n}: test`).join("\n") +
    `\n${actual.inventory.length} tests, 0 benchmarks\n`;
  actual.output =
    Object.entries(actual.outcomes)
      .map(([n, o]) => `test ${n} ... ${o}`)
      .join("\n") +
    "\ntest result: ok. 5 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out;\n";
  assert.equal(check(actual).guard.execution, "valid");
  delete actual.outcomes[actual.inventory[0]];
  assert.throws(() => check(actual));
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
      a.outcomes["native_media::tests::synthetic_case"] = "ignored";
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

test("unowned ignored tests and changed actual target policy fail through the shared API", () => {
  const actual = evidence();
  const name = "native_media::tests::synthetic_case";
  actual.outcomes[name] = "ignored";
  actual.output = actual.output.replace(
    `test ${name} ... ok`,
    `test ${name} ... ignored`,
  );
  assert.throws(() => check(actual), /Unowned ignored/);
  const targets = structuredClone(context);
  targets.metadata.packages
    .find((p) => p.name === "kiki-desktop")
    .targets.find((t) => t.kind.includes("bin")).doctest = true;
  assert.throws(() => check(evidence(), checkout, targets));
});

test("pre-split runtime feature labels cannot qualify the current tools configuration", () => {
  const actual = evidence();
  actual.compilerMessages = actual.compilerMessages
    .split("\n")
    .map((line) => {
      const record = JSON.parse(line);
      if (
        record.package_id ===
        context.metadata.packages.find((p) => p.name === "kiki-tools").id
      )
        record.features = [
          "audio-hardware",
          "default",
          "gamepad",
          "scenario-yaml",
          "vosk-recognition",
        ];
      return JSON.stringify(record);
    })
    .join("\n");
  assert.throws(() => check(actual), /compiler features/);
});
