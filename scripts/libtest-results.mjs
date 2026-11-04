import assert from "node:assert/strict";

export const LIBTEST_LIST_ARGS = Object.freeze([
  "--list",
  "--format",
  "pretty",
]);

export function parseInventory(stdout) {
  const names = stdout.split(/\r?\n/).flatMap((line) => {
    const match = line.match(/^(.+): test$/);
    return match ? [match[1]] : [];
  });
  assert.equal(
    new Set(names).size,
    names.length,
    "Duplicate harness test identity",
  );
  const summaries = [...stdout.matchAll(/^(\d+) tests?, (\d+) benchmarks?$/gm)];
  assert.equal(
    summaries.length,
    1,
    "Missing/mixed harness inventory completion",
  );
  assert.equal(
    Number(summaries[0][1]),
    names.length,
    "Truncated harness inventory",
  );
  assert.equal(
    Number(summaries[0][2]),
    0,
    "Benchmark execution is not collected",
  );
  return names.sort();
}
export function parseOutcomes(stdout, inventory) {
  const outcomes = Object.create(null);
  for (const line of stdout.split(/\r?\n/)) {
    const match = line.match(/^test (.+) \.\.\. (ok|ignored(?:, .*)?|FAILED)$/);
    if (!match) continue;
    let name = match[1];
    // Pretty libtest adds this display annotation to should_panic tests.
    // Preserve an exact listed identity before removing one optional suffix.
    const panicSuffix = " - should panic";
    if (!inventory.includes(name) && name.endsWith(panicSuffix))
      name = name.slice(0, -panicSuffix.length);
    assert(!Object.hasOwn(outcomes, name), "Duplicate harness outcome");
    outcomes[name] = match[2].startsWith("ignored") ? "ignored" : match[2];
  }
  assert.deepEqual(
    Object.keys(outcomes).sort(),
    [...inventory].sort(),
    "Missing/unknown harness outcome",
  );
  assert(
    Object.values(outcomes).every((o) => o === "ok" || o === "ignored"),
    "Failed harness outcome",
  );
  const summaries = [
    ...stdout.matchAll(
      /^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;.*$/gm,
    ),
  ];
  assert.equal(summaries.length, 1, "Missing/mixed harness completion");
  const [passed, failed, ignored] = summaries[0].slice(1).map(Number);
  assert.equal(failed, 0);
  assert.equal(
    passed,
    Object.values(outcomes).filter((v) => v === "ok").length,
  );
  assert.equal(
    ignored,
    Object.values(outcomes).filter((v) => v === "ignored").length,
  );
  return outcomes;
}
