import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  CODE_JOBS,
  changedPaths,
  codeGate,
  DOCS_JOBS,
  docsGate,
  select,
  validateSelection,
} from "./ci-policy.mjs";

const base = "a".repeat(40);
const head = "b".repeat(40);
function needsFor(paths) {
  const selection = select(paths, base, head);
  return {
    select: {
      result: "success",
      outputs: { selection: JSON.stringify(selection) },
    },
    ...Object.fromEntries(
      CODE_JOBS.map((job) => [
        job,
        { result: selection.lanes[job].selected ? "success" : "skipped" },
      ]),
    ),
  };
}

test("docs-only explicit skips succeed; mixed, unknown and shared inputs select every current lane", () => {
  assert.equal(
    codeGate(needsFor(["docs/ci/README.md", "README.md"]), head),
    true,
  );
  const embeddedEvidence = "docs/knowledge/f14-gauge-evidence.json";
  assert.ok(
    Object.values(select([embeddedEvidence], base, head).lanes).every(
      (entry) => entry.selected,
    ),
  );
  for (const path of [
    embeddedEvidence,
    "unknown-input",
    "Cargo.lock",
    "rio/package-lock.json",
    "contracts/a.json",
    ".github/workflows/docs.yml",
    "scripts/ci-policy.mjs",
    ".cargo/config.toml",
    "crates/a/build.rs",
  ]) {
    const selected = select(["docs/a.md", path], base, head);
    assert.ok(Object.values(selected.lanes).every((v) => v.selected));
    assert.equal(codeGate(needsFor([path]), head), true);
  }
});

test("every required result fails closed for failures, cancellation, unknown, missing and unexpected skips", () => {
  for (const job of CODE_JOBS) {
    for (const result of [
      "failure",
      "cancelled",
      "skipped",
      "neutral",
      undefined,
    ]) {
      const needs = needsFor(["Cargo.lock"]);
      needs[job] = { result };
      assert.throws(() => codeGate(needs, head), new RegExp(job));
    }
    const needs = needsFor(["Cargo.lock"]);
    delete needs[job];
    assert.throws(() => codeGate(needs, head));
  }
  const unselected = needsFor(["README.md"]);
  unselected.rust.result = "success";
  assert.throws(() => codeGate(unselected, head), /explicit unselected skip/);
});

test("selector failures, stale revision, empty and malformed output cannot authorize skips", () => {
  for (const result of ["failure", "cancelled", "skipped", undefined]) {
    const needs = needsFor(["README.md"]);
    needs.select.result = result;
    assert.throws(() => codeGate(needs, head));
  }
  for (const output of ["", "{}", "null", "[]", "{"]) {
    const needs = needsFor(["README.md"]);
    needs.select.outputs.selection = output;
    assert.throws(() => codeGate(needs, head));
  }
  assert.throws(() => codeGate(needsFor(["README.md"]), base), /head differs/);
  for (const mutate of [
    (s) => {
      s.version = 2;
    },
    (s) => {
      s.lanes.rust.selected = "false";
    },
    (s) => {
      delete s.lanes.rust;
    },
    (s) => {
      s.lanes.new = s.lanes.rust;
    },
    (s) => {
      s.lanes.rust.reason = "";
    },
    (s) => {
      s.pathCount = 0;
    },
    (s) => {
      s.base = "0".repeat(40);
    },
  ]) {
    const selection = select(["README.md"], base, head);
    mutate(selection);
    assert.throws(() => validateSelection(selection));
  }
});

test("audit and documentation-advisory failures remain independent of correctness", () => {
  const needs = needsFor(["Cargo.lock"]);
  for (const surface of ["cargo", "root", "rio", "desktop"])
    needs[`audit-${surface}`] = { result: "failure" };
  assert.equal(codeGate(needs, head), true);
  const docs = Object.fromEntries(
    DOCS_JOBS.map((job) => [job, { result: "success" }]),
  );
  docs.advisory = { result: "failure" };
  assert.equal(docsGate(docs), true);
  for (const job of DOCS_JOBS) {
    for (const result of ["failure", "cancelled", "skipped", undefined])
      assert.throws(() => docsGate({ ...docs, [job]: { result } }));
  }
});

test("audit surfaces select independently on relevant changes", () => {
  // The root manifest owns the shared Node/npm baseline used by every audit.
  assert.ok(
    Object.values(select(["package.json"], base, head).audits).every(
      (entry) => entry.selected,
    ),
  );
  for (const [surface, path] of [
    ["cargo", "crates/core/Cargo.toml"],
    ["root", "package-lock.json"],
    ["rio", "rio/package-lock.json"],
    ["desktop", "desktop/package.json"],
  ]) {
    const selection = select([path], base, head);
    assert.deepEqual(
      Object.entries(selection.audits)
        .filter(([, v]) => v.selected)
        .map(([name]) => name),
      [surface],
    );
  }
  assert.ok(
    Object.values(
      select([".github/workflows/audits.yml"], base, head).audits,
    ).every((v) => v.selected),
  );
  assert.ok(
    Object.values(select(["README.md"], base, head).audits).every(
      (v) => !v.selected,
    ),
  );
});

test("complete Git enumeration includes deleted and both renamed shared paths; missing base fails", () => {
  const dir = mkdtempSync(join(tmpdir(), "kiki-selector-"));
  const git = (...args) =>
    execFileSync("git", args, { cwd: dir, encoding: "utf8" }).trim();
  try {
    git("init", "-q");
    git("config", "user.email", "test@example.invalid");
    git("config", "user.name", "Test");
    mkdirSync(join(dir, "docs"));
    writeFileSync(join(dir, "Cargo.toml"), "shared input");
    writeFileSync(join(dir, "Cargo.lock"), "deleted shared input");
    git("add", ".");
    git("commit", "-qm", "base");
    const before = git("rev-parse", "HEAD");
    git("mv", "Cargo.toml", "docs/moved.md");
    git("rm", "-q", "Cargo.lock");
    git("commit", "-qm", "change");
    const after = git("rev-parse", "HEAD");
    const run = (cmd, args, options) => {
      try {
        return {
          status: 0,
          stdout: execFileSync(cmd, args, {
            ...options,
            cwd: dir,
            stdio: ["ignore", "pipe", "pipe"],
          }),
        };
      } catch (error) {
        return { status: error.status, error };
      }
    };
    const paths = changedPaths(before, after, run);
    assert.deepEqual(paths.sort(), [
      "Cargo.lock",
      "Cargo.toml",
      "docs/moved.md",
    ]);
    assert.ok(select(paths, before, after).lanes.rust.selected);
    assert.throws(() => changedPaths(base, after, run), /Unavailable/);
    assert.throws(() => changedPaths(before, before, run), /Empty/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("enumeration refuses unavailable, truncated, excessive or failed output", () => {
  assert.throws(() => changedPaths("", head));
  assert.throws(() => changedPaths("0".repeat(40), head));
  for (const diff of [
    { status: 1, stdout: "" },
    { status: 0, stdout: "README.md" },
    { status: 0, stdout: "" },
    { status: 0, stdout: "x\0".repeat(10001) },
    { status: 0, stdout: "../x\0" },
  ]) {
    assert.throws(() =>
      changedPaths(base, head, (_cmd, args) =>
        args[0] === "cat-file" ? { status: 0 } : diff,
      ),
    );
  }
});

test("workflow wiring directly covers all obligations and isolates audits/advisories", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const docs = readFileSync(
    new URL("../.github/workflows/docs.yml", import.meta.url),
    "utf8",
  );
  const audits = readFileSync(
    new URL("../.github/workflows/audits.yml", import.meta.url),
    "utf8",
  );
  assert.doesNotMatch(ci, /paths-ignore|cargo audit|npm audit/);
  for (const job of CODE_JOBS)
    assert.match(ci.slice(ci.indexOf("  code-gate:")), new RegExp(job));
  assert.match(ci, /name: Code Gate/);
  assert.match(docs, /name: Docs Gate/);
  assert.equal((docs.match(/continue-on-error: true/g) || []).length, 2);
  for (const surface of ["cargo", "root", "rio", "desktop"])
    assert.match(audits, new RegExp(`  audit-${surface}:`));
  assert.doesNotMatch(audits, /continue-on-error/);
  assert.match(audits, /schedule:/);
  assert.match(audits, /workflow_dispatch:/);
  // Missing/mismatched fixture errors remain required consumer failures; no fallback
  // generation is added by this change. Current-run provenance expands in #385.
  assert.equal(codeGate(needsFor(["contracts/fixture.json"]), head), true);
  for (const consumer of ["typescript-tests", "contract-validation"]) {
    const needs = needsFor(["contracts/fixture.json"]);
    needs[consumer].result = "failure";
    assert.throws(() => codeGate(needs, head));
  }
});
