import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  allocateJobData,
  assertNativeWorkspaceAvailable,
  assertSelectedDataAvailable,
  cleanNativeWorkspace,
  prepareNativeWorkspace,
} from "./ci-native-workspace.mjs";

function workspace(t) {
  const parent = mkdtempSync(join(tmpdir(), "kiki-ci-guard-"));
  t.after(() => rmSync(parent, { recursive: true, force: true }));
  const root = join(parent, "workspace with spaces [literal] 한글");
  mkdirSync(root);
  execFileSync("git", ["init", "--quiet"], { cwd: root });
  return root;
}

const digest = (path) =>
  createHash("sha256").update(readFileSync(path)).digest("hex");

test("actual Git cleanup preserves native data hash and target in a literal path", (t) => {
  const root = workspace(t);
  mkdirSync(join(root, ".kiki-dev", "nested"), { recursive: true });
  const sentinel = join(root, ".kiki-dev", "nested", "sentinel [1].bin");
  writeFileSync(sentinel, Buffer.from([0, 1, 255, 10, 13]));
  const before = digest(sentinel);
  mkdirSync(join(root, "target"));
  writeFileSync(join(root, "target", "sentinel"), "retained build output");
  writeFileSync(join(root, "stale.txt"), "disposable test-owned file");
  cleanNativeWorkspace(root);
  assert.equal(digest(sentinel), before);
  assert.equal(existsSync(join(root, "target", "sentinel")), true);
  assert.equal(existsSync(join(root, "stale.txt")), false);
});

test("existing data refuses preparation before cleanup or a child process can spawn", (t) => {
  const root = workspace(t);
  mkdirSync(join(root, ".kiki-dev"));
  const sentinel = join(root, ".kiki-dev", "sentinel");
  writeFileSync(sentinel, "unknown data must stay byte-identical");
  const before = digest(sentinel);
  const stale = join(root, "not-cleaned.txt");
  writeFileSync(stale, "preflight precedes all cleanup");
  const launched = join(root, "child-launched.txt");
  const result = spawnSync(
    process.execPath,
    [
      "--input-type=module",
      "-e",
      `import { prepareNativeWorkspace } from ${JSON.stringify(new URL("./ci-native-workspace.mjs", import.meta.url).href)};
       import { execFileSync } from 'node:child_process';
       prepareNativeWorkspace(process.argv[1]);
       execFileSync(process.execPath, ['-e', 'require("node:fs").writeFileSync(process.argv[1], "launched")', process.argv[2]]);`,
      root,
      launched,
    ],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Native execution unavailable/);
  assert.equal(existsSync(launched), false);
  assert.equal(existsSync(stale), true);
  assert.equal(digest(sentinel), before);
});

test("files and dangling links also refuse without following or changing them", (t) => {
  const root = workspace(t);
  const data = join(root, ".kiki-dev");
  writeFileSync(data, "not a directory");
  assert.throws(() => assertNativeWorkspaceAvailable(root), /unavailable/);
  assert.equal(readFileSync(data, "utf8"), "not a directory");
  rmSync(data);
  symlinkSync(join(root, "absent target"), data, "junction");
  assert.throws(() => assertNativeWorkspaceAvailable(root), /unavailable/);
  assert.equal(lstatSync(data).isSymbolicLink(), true);
});

test("clean workspace proceeds; non-root cleanup and implicit CLI cleanup refuse", (t) => {
  const root = workspace(t);
  writeFileSync(join(root, "stale.txt"), "owned test scratch");
  prepareNativeWorkspace(root);
  assert.equal(existsSync(join(root, "stale.txt")), false);
  const child = join(root, "nested");
  mkdirSync(child);
  assert.throws(() => cleanNativeWorkspace(child), /exact Git workspace root/);
  const result = spawnSync(
    process.execPath,
    [fileURLToPath(new URL("./ci-native-workspace.mjs", import.meta.url))],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Expected --prepare or --check-only/);
});

test("CLI refusal also runs through a linked workspace path", (t) => {
  const root = workspace(t);
  mkdirSync(join(root, "scripts"));
  copyFileSync(
    fileURLToPath(new URL("./ci-native-workspace.mjs", import.meta.url)),
    join(root, "scripts", "ci-native-workspace.mjs"),
  );
  mkdirSync(join(root, ".kiki-dev"));
  const sentinel = join(root, ".kiki-dev", "sentinel");
  writeFileSync(sentinel, "linked workspace must refuse too");
  const before = digest(sentinel);
  const alias = `${root} linked alias`;
  t.after(() => rmSync(alias, { recursive: true, force: true }));
  symlinkSync(root, alias, "junction");
  const result = spawnSync(
    process.execPath,
    [join(alias, "scripts", "ci-native-workspace.mjs"), "--prepare"],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Native execution unavailable/);
  assert.equal(digest(sentinel), before);
});

test("explicit allocation owns Rust data and leaves an absent E2E child without adopting default data", (t) => {
  const root = workspace(t);
  mkdirSync(join(root, ".kiki-dev"));
  const old = join(root, ".kiki-dev", "sentinel");
  writeFileSync(old, "unknown default data");
  const before = digest(old);
  assert.throws(() => assertNativeWorkspaceAvailable(root), /unavailable/);
  const rust = allocateJobData(root, "rust", dirname(root));
  assert.equal(lstatSync(rust.dataPath).isDirectory(), true);
  writeFileSync(join(rust.dataPath, "owned.txt"), "job-owned write");
  const e2e = allocateJobData(root, "e2e", dirname(root));
  assert.equal(existsSync(e2e.dataPath), false);
  assertSelectedDataAvailable(root, e2e.dataPath);
  // Harness owns exclusive creation after the pre-allocation check.
  mkdirSync(e2e.dataPath);
  assert.throws(
    () => assertSelectedDataAvailable(root, e2e.dataPath),
    /unavailable/,
  );
  assert.notEqual(rust.allocationRoot, e2e.allocationRoot);
  assert.equal(digest(old), before);
});

test("selected data refuses existing, relative, checkout and linked default paths", (t) => {
  const root = workspace(t);
  assert.throws(
    () => assertSelectedDataAvailable(root, "relative"),
    /absolute/,
  );
  assert.throws(
    () => assertSelectedDataAvailable(root, join(root, "fresh")),
    /outside the checkout/,
  );
  const alias = join(dirname(root), "checkout alias");
  symlinkSync(root, alias, "junction");
  assert.throws(
    () => allocateJobData(root, "rust", alias),
    /outside the checkout/,
  );
  symlinkSync(dirname(root), join(root, ".kiki-dev"), "junction");
  assert.throws(
    () => allocateJobData(root, "rust", dirname(root)),
    /linked default data/,
  );
});

test("job data is not allocated under runner automatic-cleanup storage", (t) => {
  const root = workspace(t);
  const previous = process.env.RUNNER_TEMP;
  process.env.RUNNER_TEMP = dirname(root);
  t.after(() => {
    if (previous === undefined) delete process.env.RUNNER_TEMP;
    else process.env.RUNNER_TEMP = previous;
  });
  assert.throws(
    () => allocateJobData(root, "rust", dirname(root)),
    /survive runner temporary-directory cleanup/,
  );
});

test("Rust CLI exports only its fresh allocation and subprocesses use it while old sentinel survives", (t) => {
  const root = workspace(t);
  mkdirSync(join(root, "scripts"));
  const script = join(root, "scripts", "ci-native-workspace.mjs");
  copyFileSync(
    fileURLToPath(new URL("./ci-native-workspace.mjs", import.meta.url)),
    script,
  );
  execFileSync("git", ["add", "scripts/ci-native-workspace.mjs"], {
    cwd: root,
  });
  const oldData = join(root, ".kiki-dev");
  mkdirSync(oldData);
  const sentinel = join(oldData, "sentinel");
  writeFileSync(sentinel, "must not adopt this ambient path");
  const before = digest(sentinel);
  const environmentFile = join(dirname(root), "job.env");
  const outputFile = join(dirname(root), "job.output");
  const summaryFile = join(dirname(root), "job.summary");
  execFileSync(process.execPath, [script, "--prepare-rust"], {
    env: {
      ...process.env,
      KIKI_DATA_DIR: oldData,
      GITHUB_ENV: environmentFile,
      GITHUB_OUTPUT: outputFile,
      GITHUB_STEP_SUMMARY: summaryFile,
    },
  });
  const data = readFileSync(environmentFile, "utf8")
    .trim()
    .slice("KIKI_DATA_DIR=".length);
  t.after(() => rmSync(data, { recursive: true, force: true }));
  assert.notEqual(data, oldData);
  assert.equal(readFileSync(outputFile, "utf8"), `data_path=${data}\n`);
  assert.match(readFileSync(summaryFile, "utf8"), /No automatic deletion/);
  execFileSync(
    process.execPath,
    [
      "-e",
      'require("node:fs").writeFileSync(require("node:path").join(process.env.KIKI_DATA_DIR, "child.txt"), "owned")',
    ],
    { env: { ...process.env, KIKI_DATA_DIR: data } },
  );
  assert.equal(readFileSync(join(data, "child.txt"), "utf8"), "owned");
  assert.equal(digest(sentinel), before);
  assert.throws(() => assertNativeWorkspaceAvailable(root), /unavailable/);
});

test("both Windows jobs prepare before native work and E2E checks again before launch", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const windows = readFileSync(
    new URL("../.github/workflows/windows-qualification.yml", import.meta.url),
    "utf8",
  );
  for (const [workflow, job] of [
    [ci, "rust"],
    [windows, "windows"],
  ]) {
    const section = workflow
      .split(`\n  ${job}:`)[1]
      .split(/\n {2}[a-z][a-z-]*:/)[0];
    const prepare = section.indexOf(
      "node scripts/ci-native-workspace.mjs --prepare",
    );
    assert.ok(prepare > section.indexOf("uses: ./.github/actions/setup-node"));
    const setup = "setup-windows-native";
    assert.ok(prepare < section.indexOf(`uses: ./.github/actions/${setup}`));
    assert.doesNotMatch(section, /git clean/);
    assert.doesNotMatch(section, /clean: false/);
    if (job === "windows") assert.doesNotMatch(section, /self-hosted/);
  }
  const e2e = windows.split("\n  windows:")[1];
  assert.ok(
    e2e.indexOf("--check-only") <
      e2e.indexOf("run: node scripts/windows-hosted-controls.mjs"),
  );
  assert.match(
    ci.split("\n  rust:")[1].split("\n  typescript-tests:")[0],
    /--prepare-rust/,
  );
  assert.match(e2e, /--prepare-e2e/);
});

test("E2E workflow exports a fresh absent child and checks the exact selected path", (t) => {
  const root = workspace(t);
  mkdirSync(join(root, "scripts"));
  const script = join(root, "scripts", "ci-native-workspace.mjs");
  copyFileSync(
    fileURLToPath(new URL("./ci-native-workspace.mjs", import.meta.url)),
    script,
  );
  execFileSync("git", ["add", "scripts/ci-native-workspace.mjs"], {
    cwd: root,
  });
  const oldData = join(root, ".kiki-dev");
  mkdirSync(oldData);
  const sentinel = join(oldData, "sentinel");
  writeFileSync(
    sentinel,
    "existing default must survive selected-data execution",
  );
  const before = digest(sentinel);
  const section = readFileSync(
    new URL("../.github/workflows/windows-qualification.yml", import.meta.url),
    "utf8",
  )
    .split("\n  windows:")[1]
    .split(/\n {2}[a-z][a-z-]*:/)[0];
  const commands = [
    ...section.matchAll(
      /run: node scripts\/ci-native-workspace\.mjs ([^\r\n]+)/g,
    ),
  ].map((match) => match[1]);
  assert.equal(commands.length, 2);
  const environmentFile = join(dirname(root), "e2e.env");
  const outputFile = join(dirname(root), "e2e.output");
  const summaryFile = join(dirname(root), "e2e.summary");
  const env = {
    ...process.env,
    KIKI_DATA_DIR: oldData,
    GITHUB_ENV: environmentFile,
    GITHUB_OUTPUT: outputFile,
    GITHUB_STEP_SUMMARY: summaryFile,
  };
  const prepared = spawnSync(process.execPath, [script, commands[0]], {
    env,
    encoding: "utf8",
  });
  assert.equal(prepared.status, 0, prepared.stderr);
  const data = readFileSync(environmentFile, "utf8")
    .trim()
    .slice("KIKI_DATA_DIR=".length);
  assert.equal(isAbsolute(data), true);
  const allocationRoot = dirname(data);
  t.after(() => rmSync(allocationRoot, { recursive: true, force: true }));
  assert.notEqual(data, oldData);
  assert.equal(existsSync(data), false);
  assert.equal(readFileSync(outputFile, "utf8"), `data_path=${data}\n`);
  assert.match(readFileSync(summaryFile, "utf8"), /No automatic deletion/);
  // Execute the workflow's quoted PowerShell environment argument as the
  // corresponding literal subprocess argument, without running a native app.
  assert.equal(commands[1], '--check-only "$env:KIKI_DATA_DIR"');
  const selectedEnv = { ...env, KIKI_DATA_DIR: data };
  const check = () =>
    spawnSync(
      process.execPath,
      [script, "--check-only", selectedEnv.KIKI_DATA_DIR],
      { env: selectedEnv, encoding: "utf8" },
    );
  assert.equal(check().status, 0);
  execFileSync(
    process.execPath,
    [
      "-e",
      'require("node:fs").mkdirSync(process.env.KIKI_DATA_DIR);require("node:fs").writeFileSync(require("node:path").join(process.env.KIKI_DATA_DIR,"owned.txt"),"owned")',
    ],
    { env: selectedEnv },
  );
  assert.equal(readFileSync(join(data, "owned.txt"), "utf8"), "owned");
  const occupied = check();
  assert.equal(occupied.status, 1);
  assert.match(occupied.stderr, /Native execution unavailable/);
  assert.equal(digest(sentinel), before);
});
