import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  LIBTEST_LIST_ARGS,
  parseInventory,
  parseOutcomes,
} from "./libtest-results.mjs";

test("production listings share one canonical libtest argument declaration", () => {
  assert.deepEqual(LIBTEST_LIST_ARGS, ["--list", "--format", "pretty"]);
  assert(Object.isFrozen(LIBTEST_LIST_ARGS));
  for (const name of [
    "collect-linux-portable.mjs",
    "windows-native-comparison.mjs",
  ]) {
    const source = readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
    assert.equal(
      [...source.matchAll(/["']--list["']/g)].length,
      0,
      `${name} must use LIBTEST_LIST_ARGS; a separate literal can silently retain an incompatible format`,
    );
  }
});

test("inventory rejects truncation, duplicates, benchmarks and mixed completion", () => {
  assert.deepEqual(
    parseInventory("b: test\na: test\n\n2 tests, 0 benchmarks\n"),
    ["a", "b"],
  );
  assert.deepEqual(parseInventory("0 tests, 0 benchmarks\n"), []);
  for (const output of [
    "a: test",
    "a: test\nb: test\n",
    "a: test\n2 tests, 0 benchmarks",
    "a: test\na: test\n2 tests, 0 benchmarks",
    "0 tests, 1 benchmark",
    "0 tests, 0 benchmarks\n0 tests, 0 benchmarks",
  ])
    assert.throws(() => parseInventory(output));
});

test("pretty panic annotation maps the existing headless identity without weakening rejection", () => {
  const name = "tests::same_startup_inside_async_context_is_invalid";
  const summary =
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 7 filtered out; finished in 0.00s\n";
  const output = `test ${name} - should panic ... ok\n${summary}`;
  assert.deepEqual({ ...parseOutcomes(output, [name]) }, { [name]: "ok" });
  // An exact listed identity wins over display normalization.
  assert.deepEqual(
    { ...parseOutcomes(output, [`${name} - should panic`]) },
    { [`${name} - should panic`]: "ok" },
  );
  for (const bad of [
    output.replace(name, "unexpected"),
    output.replace(" - should panic", " - should panic - should panic"),
    output.replace("... ok", "... FAILED"),
    output.replace("1 passed", "2 passed"),
    output.replace(`test ${name}`, `test missing`),
    output.replace(summary, `test ${name} ... ok\n${summary}`),
  ])
    assert.throws(() => parseOutcomes(bad, [name]));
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
