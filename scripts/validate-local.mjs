import { spawnSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { constants, tmpdir } from "node:os";
import { join } from "node:path";
import { openDesktopValidationBundle } from "./build-desktop-validation.mjs";
import cargoTimings from "./cargo-timings.cjs";
import { linkerEnvironment, linkerSnapshot } from "./observe-linker.mjs";

const npm = (...args) => [process.execPath, process.env.npm_execpath, ...args];
const script = (file) => [process.execPath, file];
let desktopBundle;

async function buildDesktop(env) {
  desktopBundle = await openDesktopValidationBundle();
  return desktopBundle.build(env);
}

async function releaseDesktopBundle() {
  if (!desktopBundle) return;
  await desktopBundle.close();
  desktopBundle = undefined;
}

const stages = [
  ["node-toolchain", npm("run", "validate:toolchain")],
  ["intent-contract-tests", npm("run", "test:intent-contracts")],
  ["intent-contract-drift", script("scripts/validate-intent-contracts.mjs")],
  ["qualification-policy", npm("run", "test:qualification")],
  ["docs-validation", npm("run", "validate:docs")],
  ["format-check", npm("run", "format:check")],
  ["web-lint", npm("run", "lint:web")],
  ["desktop-build", buildDesktop],
  [
    "cargo-clippy",
    [
      "cargo",
      "clippy",
      "--locked",
      "--workspace",
      "--all-targets",
      "--",
      "-D",
      "warnings",
    ],
  ],
  ["cargo-workspace-test", ["cargo", "test", "--locked", "--workspace"]],
  ["tsrs-drift", npm("run", "validate:tsrs")],
  ["codegen-tests", npm("run", "test:codegen")],
  ["desktop-ipc-boundary", script("scripts/check-desktop-ipc-boundary.mjs")],
  ["desktop-tests", npm("--prefix", "desktop", "test")],
  ["shared-fixtures", npm("run", "test:shared-fixtures")],
  ["rio-codegen-drift", npm("run", "generate:contracts", "--", "--check")],
  ["rio-contract-validation", npm("run", "validate:contracts")],
];

function inspect(command, args) {
  const result = spawnSync(command, args, {
    encoding: "utf8",
    windowsHide: true,
  });
  if (result.status !== 0)
    throw new Error(
      result.error?.message ||
        result.stderr?.trim() ||
        `${command} exited ${result.status}`,
    );
  return result.stdout.trim();
}

function tryRecord(operation, fallback) {
  try {
    return operation();
  } catch (error) {
    console.warn(`Validation timing: ${error.message}`);
    return fallback;
  }
}

function timingFiles(directory) {
  if (!existsSync(directory)) return new Map();
  return new Map(
    readdirSync(directory)
      .filter((name) => /^cargo-timing-.*\.html$/.test(name))
      .map((name) => [name, statSync(join(directory, name)).mtimeMs]),
  );
}

function openReport(startedAt, start, env) {
  const metadata = JSON.parse(
    inspect("cargo", [
      "metadata",
      "--locked",
      "--no-deps",
      "--format-version",
      "1",
    ]),
  );
  if (!metadata.target_directory)
    throw new Error("Cargo metadata did not include a target directory");
  const target = metadata.target_directory;
  const preexistingOutput =
    existsSync(target) &&
    readdirSync(target).some(
      (name) => name !== "validation-timings" && name !== "cargo-timings",
    );
  const directory = join(
    target,
    "validation-timings",
    `${startedAt.replaceAll(":", "-")}-${randomUUID()}`,
  );
  const timings = join(target, "cargo-timings");
  mkdirSync(directory, { recursive: true });
  const report = {
    schemaVersion: 1,
    startedAt,
    gitSha: tryRecord(() => inspect("git", ["rev-parse", "HEAD"]), null),
    worktreeDirty: tryRecord(
      () => Boolean(inspect("git", ["status", "--porcelain", "-uno"])),
      null,
    ),
    runner: {
      type: "local",
      platform: process.platform,
      architecture: process.arch,
    },
    cargo: {
      targetDirectory: target,
      preexistingOutput,
      profiles: {
        clippy: "dev/test targets",
        tests: "test",
        devDebug: env.CARGO_PROFILE_DEV_DEBUG ?? null,
        testDebug: env.CARGO_PROFILE_TEST_DEBUG ?? null,
      },
      incremental: env.CARGO_INCREMENTAL ?? null,
      cache: {
        wrapper: env.RUSTC_WRAPPER
          ? "configured in environment"
          : "not observed in environment",
        sccacheBackend:
          env.SCCACHE_GHA_ENABLED === "true"
            ? "github-actions"
            : env.SCCACHE_DIR
              ? "local-directory"
              : null,
      },
    },
    stages: [],
  };
  const linker = tryRecord(() => linkerEnvironment(directory, env));
  if (linker) Object.assign(env, linker);
  report.linker = linker
    ? {
        status: "ready",
        scope: linker.KIKI_LINKER_KIND,
        program: linker.KIKI_LINKER_REAL,
      }
    : { status: "unavailable" };
  function save(exitCode) {
    const file = join(directory, "report.json");
    writeFileSync(
      file,
      `${JSON.stringify({ ...report, elapsedMs: performance.now() - start, exitCode }, null, 2)}\n`,
    );
    return file;
  }
  save(null);
  return {
    snapshot: () => ({
      cargo: timingFiles(timings),
      linker: linkerSnapshot(directory),
    }),
    stage(id, stageStart, started, result, exitCode, prior) {
      const stage = {
        id,
        startedAt: started,
        elapsedMs: performance.now() - stageStart,
        exitCode,
        signal: result.signal ?? null,
        cargoReports: [],
        linkerRecords: null,
      };
      report.stages.push(stage);
      if (prior?.linker) {
        const records = linkerSnapshot(directory);
        stage.linkerRecords =
          records
            ?.filter((name) => !prior.linker.includes(name))
            .map((name) => `linker-invocations/${name}`) ?? null;
      }
      tryRecord(() => {
        if (!prior) return;
        for (const [name, mtime] of timingFiles(timings)) {
          if (prior.cargo.get(name) === mtime) continue;
          const dest = `${id}-${name}`;
          copyFileSync(join(timings, name), join(directory, dest));
          stage.cargoReports.push(dest);
        }
      });
      save(null);
    },
    finish: save,
  };
}

if (!process.env.npm_execpath)
  throw new Error("Run via npm run validate:local");
const start = performance.now();
const startedAt = new Date().toISOString();
const enabled = process.env.KIKI_VALIDATION_TIMINGS !== "0";
const env = { ...process.env, KIKI_CARGO_TIMINGS: enabled ? "1" : "0" };
const report = enabled
  ? tryRecord(() => openReport(startedAt, start, env))
  : null;
let exitCode = 0;
let fixtureDirectory;
try {
  for (const [id, action] of stages) {
    const prior = report ? tryRecord(report.snapshot) : null;
    const stageStart = performance.now();
    const stageStartedAt = new Date().toISOString();
    let result;
    try {
      if (typeof action === "function") {
        result = await action(env);
      } else {
        const [command, ...args] = action;
        let stageEnv = env;
        let fixture;
        if (
          id === "cargo-workspace-test" &&
          [undefined, "generate", "local-validation"].includes(
            env.KIKI_UNIFIED_STATE_FIXTURE_MODE,
          )
        ) {
          fixtureDirectory = mkdtempSync(
            join(tmpdir(), "kiki-validation-fixture-"),
          );
          fixture = join(fixtureDirectory, "unified-state-full.json");
          stageEnv = { ...env, KIKI_UNIFIED_STATE_FIXTURE_OUTPUT: fixture };
        }
        result = spawnSync(
          command,
          command === "cargo" ? cargoTimings(args, env) : args,
          { stdio: "inherit", env: stageEnv },
        );
        if (fixture && result.status === 0) {
          // Contract validation reuses the fixture emitted by this workspace test run.
          const digest = createHash("sha256")
            .update(readFileSync(fixture))
            .digest("hex");
          Object.assign(env, {
            KIKI_UNIFIED_STATE_FIXTURE_MODE: "local-validation",
            KIKI_LOCAL_UNIFIED_STATE_FIXTURE: fixture,
            KIKI_LOCAL_UNIFIED_STATE_FIXTURE_SHA256: digest,
          });
        }
      }
    } catch (error) {
      result = { error };
    }
    exitCode =
      result.status ??
      (result.signal
        ? 128 + (constants.signals[result.signal] ?? 0)
        : result.error?.code === "ENOENT"
          ? 127
          : 1);
    if (result.error) console.error(`${id}: ${result.error.message}`);
    if (report)
      tryRecord(() =>
        report.stage(id, stageStart, stageStartedAt, result, exitCode, prior),
      );
    // Drift generation has no Desktop dependency. Keep the published bundle
    // locked until Cargo has finished the Clippy and workspace test stages.
    if (id === "cargo-workspace-test") await releaseDesktopBundle();
    if (exitCode !== 0) break;
  }
} finally {
  try {
    await releaseDesktopBundle();
  } finally {
    if (fixtureDirectory)
      rmSync(fixtureDirectory, { recursive: true, force: true });
  }
}
if (report) {
  const file = tryRecord(() => report.finish(exitCode));
  if (file) console.log(`Validation timing: ${file}`);
}
process.exitCode = exitCode;
