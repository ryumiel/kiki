import assert from "node:assert/strict";
import { test } from "node:test";
import {
  PORTABLE_PACKAGES,
  parseInventory,
  parseOutcomes,
  selectHarnesses,
} from "./collect-linux-portable.mjs";

test("inventory rejects truncation, duplicates, benchmarks and mixed completion", () => {
  assert.deepEqual(
    parseInventory("b: test\na: test\n\n2 tests, 0 benchmarks\n"),
    ["a", "b"],
  );
  assert.deepEqual(parseInventory("0 tests, 0 benchmarks\n"), []);
  for (const output of [
    "a: test",
    "a: test\n2 tests, 0 benchmarks",
    "a: test\na: test\n2 tests, 0 benchmarks",
    "0 tests, 1 benchmark",
    "0 tests, 0 benchmarks\n0 tests, 0 benchmarks",
  ])
    assert.throws(() => parseInventory(output));
});

test("outcomes preserve ignored identities and fail missing, unknown or false completion", () => {
  const output =
    "test a ... ok\ntest b ... ignored, hardware\ntest result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
  assert.deepEqual(
    { ...parseOutcomes(output, ["b", "a"]) },
    { a: "ok", b: "ignored" },
  );
  for (const bad of [
    output.replace("test a ... ok\n", ""),
    output.replace("test a", "test unknown"),
    output.replace("1 passed", "2 passed"),
    output.replace("test a ... ok", "test a ... FAILED"),
    output + output,
  ])
    assert.throws(() => parseOutcomes(bad, ["a", "b"]));
  const special =
    "test __proto__ ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
  assert.equal(parseOutcomes(special, ["__proto__"]).__proto__, "ok");
});

function fixture() {
  const packages = PORTABLE_PACKAGES.map((name) => ({
    id: `path+file:///repo/crates/${name}#0.1.0`,
    name,
    targets: [
      {
        name: name.replaceAll("-", "_"),
        kind: ["lib"],
        test: true,
        doctest: true,
      },
    ],
  }));
  const metadata = { packages, workspace_members: packages.map((p) => p.id) };
  const records = packages.map((p) => ({
    reason: "compiler-artifact",
    package_id: p.id,
    target: p.targets[0],
    profile: { test: true, opt_level: "0" },
    features: [],
    executable: `/tmp/target/x86_64-unknown-linux-gnu/debug/deps/${p.name}-abc`,
  }));
  records.push({ reason: "build-finished", success: true });
  return { metadata, records };
}
const encode = (records) => records.map((r) => JSON.stringify(r)).join("\n");
test("harness selection requires every declared selected target and successful final Cargo completion", () => {
  const { metadata, records } = fixture();
  assert.equal(
    selectHarnesses(encode(records), metadata).length,
    PORTABLE_PACKAGES.length,
  );
  for (const mutate of [
    (r) => r.shift(),
    (r) => r.splice(0, 0, structuredClone(r[0])),
    (r) => {
      r[0].package_id = "foreign";
    },
    (r) => {
      r[0].target.kind = ["bin"];
    },
    (r) => {
      r[0].profile.opt_level = "3";
    },
    (r) => {
      r[0].features = ["audio-hardware"];
    },
    (r) => {
      r[0].executable = "relative";
    },
    (r) => {
      r.at(-1).success = false;
    },
    (r) => r.push({ reason: "compiler-artifact" }),
  ]) {
    const changed = structuredClone(records);
    mutate(changed);
    assert.throws(() => selectHarnesses(encode(changed), metadata));
  }
  const changed = structuredClone(metadata);
  changed.packages.pop();
  assert.throws(() => selectHarnesses(encode(records), changed));
});
