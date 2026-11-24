import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  closeSync,
  cpSync,
  lstatSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:net";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { allocateJobData } from "./ci-native-workspace.mjs";
import {
  cacheObservation,
  diskObservation,
  saveObservation,
} from "./windows-hosted-observations.mjs";
import { assertHostedWindows } from "./windows-native-setup.mjs";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const desktop = join(root, "desktop");
const results = join(desktop, "test-results");
export const CONTROL_CASES = [
  {
    id: "occupied-cdp",
    marker: "Qualification requires an unoccupied endpoint",
    cleanup: false,
  },
  {
    id: "startup",
    marker: "Intentional native startup failure",
    cleanup: true,
  },
  {
    id: "assertion",
    marker: "Intentional native scenario failure",
    cleanup: true,
  },
  {
    id: "teardown",
    marker: "Intentional native fixture teardown failure",
    cleanup: true,
  },
  { id: "positive", marker: null, cleanup: true },
];

function absent(path) {
  try {
    lstatSync(path);
    return false;
  } catch (error) {
    if (error.code === "ENOENT") return true;
    throw error;
  }
}

export function archiveResults(source, directory, positive) {
  if (absent(source)) return;
  const destination = join(directory, "desktop-results");
  assert(
    absent(destination),
    "Existing case diagnostics must not be overwritten",
  );
  if (positive)
    cpSync(source, destination, {
      recursive: true,
      errorOnExist: true,
      force: false,
    });
  else renameSync(source, destination);
}

export function classifyCase(definition, value) {
  assert(
    !value.error && !value.signal && Number.isInteger(value.status),
    "Control command did not return a normal exit",
  );
  assert(
    value.dataAbsent && value.profilesAbsent,
    "Owned native data/profile was retained",
  );
  assert(
    value.sentinelPreserved,
    "Unrelated listener was stopped or contacted",
  );
  if (definition.marker) {
    assert.notEqual(value.status, 0, "Expected negative unexpectedly passed");
    assert(
      value.output.includes(definition.marker),
      "Expected negative marker missing; infrastructure failure is not proof",
    );
  } else {
    assert.equal(value.status, 0, "Native suite failed");
    assert(value.stats?.expected > 0, "Native suite executed no scenarios");
    for (const key of ["unexpected", "flaky", "skipped"])
      assert.equal(value.stats[key], 0, `Native suite ${key}`);
  }
  if (definition.cleanup) {
    assert(value.evidence.length > 0, "Owned native cleanup evidence missing");
    for (const evidence of value.evidence) {
      assert.equal(evidence.format, "kiki-native-process-evidence/v1");
      assert.equal(
        evidence.cleanup,
        "completed",
        "Native cleanup did not complete",
      );
    }
    assert(
      value.noOwnedProcesses,
      "Independent process observation did not confirm shutdown",
    );
  } else
    assert.equal(
      value.evidence.length,
      0,
      "CDP refusal unexpectedly launched a native root",
    );
  return definition.marker ? "expected-negative" : "positive";
}

async function sentinel(port) {
  let traffic = 0;
  const server = createServer((socket) => {
    traffic++;
    socket.destroy();
  });
  await new Promise((yes, no) => {
    server.once("error", no);
    server.listen(port, "127.0.0.1", yes);
  });
  return {
    port: server.address().port,
    preserved: () => server.listening && traffic === 0,
    close: () =>
      new Promise((yes, no) =>
        server.close((error) => (error ? no(error) : yes())),
      ),
  };
}

async function command(
  args,
  directory,
  env,
  executable = process.execPath,
  cwd = desktop,
) {
  const stdout = openSync(join(directory, "stdout.log"), "wx");
  const stderr = openSync(join(directory, "stderr.log"), "wx");
  try {
    const child = spawn(executable, args, {
      cwd,
      env,
      stdio: ["ignore", stdout, stderr],
    });
    return await new Promise((yes) => {
      let error = null;
      child.once("error", (value) => {
        error = value.code ?? "SPAWN_ERROR";
      });
      child.once("close", (status, signal) => yes({ status, signal, error }));
    });
  } finally {
    closeSync(stdout);
    closeSync(stderr);
  }
}

export async function runListenerIntegration(run, directory, env) {
  const result = await run(
    [
      join(desktop, "node_modules/vitest/vitest.mjs"),
      "run",
      "--config",
      "e2e/windows-listeners.config.ts",
    ],
    directory,
    env,
  );
  assert(
    !result.error && !result.signal && result.status === 0,
    "Windows listener integration failed",
  );
}

export function prebuildEvidence(stdout, target) {
  const messages = stdout
    .trim()
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const binaries = messages.filter(
    (row) =>
      row.reason === "compiler-artifact" &&
      row.target?.name === "kiki-desktop" &&
      row.target.kind.includes("bin"),
  );
  assert.equal(
    binaries.length,
    1,
    "Missing/ambiguous desktop prebuild compiler artifact",
  );
  const artifact = binaries[0];
  assert(
    typeof artifact.executable === "string",
    "Prebuild executable path missing",
  );
  const suffix = relative(resolve(target), resolve(artifact.executable));
  assert(
    suffix && !isAbsolute(suffix) && !suffix.split(/[\\/]/).includes(".."),
    "Prebuild output escaped checkout target",
  );
  assert.equal(
    artifact.profile?.test,
    false,
    "Prebuild unexpectedly selected a test artifact",
  );
  assert(Array.isArray(artifact.features), "Prebuild feature evidence missing");
  return {
    package: artifact.package_id,
    executable: artifact.executable,
    profile: artifact.profile,
    features: artifact.features,
    fresh: artifact.fresh,
    meaning:
      "Default Cargo dependency preparation only; Tauri dev configuration/features may rebuild this output",
  };
}

function noOwnedProcesses(evidence) {
  const identities = evidence.flatMap((row) =>
    row.cuts.flatMap((cut) => cut.identities),
  );
  assert(
    identities.length > 0,
    "No process identities for independent shutdown observation",
  );
  const result = spawnSync(
    "powershell.exe",
    [
      "-NoProfile",
      "-NonInteractive",
      "-Command",
      "$ErrorActionPreference='Stop'; $ids=ConvertFrom-Json $env:KIKI_OBSERVED_IDENTITIES; $rows=@(Get-CimInstance Win32_Process -ErrorAction Stop); foreach($id in $ids){foreach($row in $rows){if($row.ProcessId -eq $id.pid -and $row.CreationDate.ToUniversalTime().ToString('o') -eq $id.creationDate){throw 'Owned native process remains'}}}",
    ],
    {
      env: {
        ...process.env,
        KIKI_OBSERVED_IDENTITIES: JSON.stringify(identities),
      },
      encoding: "utf8",
      timeout: 15_000,
      windowsHide: true,
    },
  );
  return !result.error && !result.signal && result.status === 0;
}

export async function hostedControls(output) {
  assert(isAbsolute(output), "Absolute fresh control output required");
  assert(
    absent(results),
    "Existing desktop results must be preserved before controls",
  );
  mkdirSync(dirname(output), { recursive: true });
  mkdirSync(output); // Exclusive run ownership; no prior case/report adoption.
  const report = {
    completed: false,
    checkout: execFileSync("git", ["rev-parse", "HEAD"], {
      cwd: root,
      encoding: "utf8",
    }).trim(),
    cases: [],
    limitation:
      "No real console Ctrl+C experiment. Windows regression fixtures and simulated lifecycle assertions are distinct from real Tauri interruption proof.",
  };
  const save = () =>
    writeFileSync(
      join(output, "report.json"),
      `${JSON.stringify(report, null, 2)}\n`,
    );
  save();
  try {
    saveObservation(output, "disk-before-controls.json", diskObservation(root));
    const regressions = join(output, "windows-regressions");
    mkdirSync(regressions);
    const childEnvironment = Object.fromEntries(
      Object.entries(process.env).filter(
        ([name]) =>
          !/SECRET|PASSWORD|API_KEY|NODE_OPTIONS/i.test(name) &&
          (!/TOKEN/i.test(name) || name === "ACTIONS_RUNTIME_TOKEN"),
      ),
    );
    const prebuild = join(output, "desktop-prebuild");
    mkdirSync(prebuild);
    const target = join(root, "target");
    const prebuildArgs = [
      "build",
      "--locked",
      "-p",
      "kiki-desktop",
      "--bin",
      "kiki-desktop",
      "--message-format=json",
    ];
    report.prebuild = {
      completed: false,
      command: ["cargo", ...prebuildArgs],
      cwd: root,
      target,
      targetExistedBefore: !absent(target),
      requestedProfile: "dev (default cargo build)",
      checkout: report.checkout,
      node: process.version,
      rust: execFileSync("rustc", ["-vV"], {
        encoding: "utf8",
        timeout: 15_000,
      }),
      cargo: execFileSync("cargo", ["--version"], {
        encoding: "utf8",
        timeout: 15_000,
      }),
      linker: childEnvironment.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER,
      startedAt: new Date().toISOString(),
    };
    save();
    try {
      const result = await command(
        prebuildArgs,
        prebuild,
        { ...childEnvironment, CARGO_TARGET_DIR: target },
        "cargo",
        root,
      );
      report.prebuild.exitCode = result.status;
      assert(
        !result.error && !result.signal && result.status === 0,
        "Desktop dependency prebuild failed before controls",
      );
      report.prebuild.artifact = prebuildEvidence(
        readFileSync(join(prebuild, "stdout.log"), "utf8"),
        target,
      );
      const metadata = lstatSync(report.prebuild.artifact.executable);
      assert(
        metadata.isFile() && metadata.size > 0,
        "Desktop prebuild executable is missing/empty",
      );
      report.prebuild.completed = true;
    } finally {
      report.prebuild.finishedAt = new Date().toISOString();
      saveObservation(
        output,
        "disk-after-prebuild.json",
        diskObservation(root),
      );
      save();
    }
    const regression = await command(
      [
        join(desktop, "node_modules/vitest/vitest.mjs"),
        "run",
        "e2e/global-setup.test.ts",
      ],
      regressions,
      childEnvironment,
    );
    assert(
      !regression.error && !regression.signal && regression.status === 0,
      "Windows process/wrapper regressions failed",
    );
    const listeners = join(regressions, "listeners");
    mkdirSync(listeners);
    await runListenerIntegration(command, listeners, childEnvironment);
    assert(
      absent(results),
      "Regression suite left results requiring explicit preservation",
    );
    report.cases.push({
      id: "windows-regressions",
      outcome: "passed",
      scope:
        "Windows OS process and listener fixtures plus labeled lifecycle simulations",
    });
    save();
    for (const definition of CONTROL_CASES) {
      const directory = join(output, definition.id);
      mkdirSync(directory);
      const allocation = allocateJobData(root, "e2e");
      const env = {
        ...childEnvironment,
        KIKI_DATA_DIR: allocation.dataPath,
        KIKI_E2E_BROWSER: "0",
        CI: "true",
      };
      for (const key of [
        "KIKI_E2E_INJECT_FAILURE",
        "KIKI_E2E_TEST_CDP_PORT",
        "CDP_ENDPOINT_URL",
        "KIKI_E2E_DATA_DIR",
        "KIKI_E2E_FRONTEND_URL",
      ])
        delete env[key];
      let listener;
      const record = {
        id: definition.id,
        dataPath: allocation.dataPath,
        outcome: "failed",
      };
      report.cases.push(record);
      save();
      try {
        if (definition.id === "occupied-cdp") {
          listener = await sentinel(0);
          env.KIKI_E2E_TEST_CDP_PORT = String(listener.port);
        } else if (definition.id === "positive")
          listener = await sentinel(1420);
        else env.KIKI_E2E_INJECT_FAILURE = definition.id;
        const args = [
          join(desktop, "node_modules/playwright/cli.js"),
          "test",
          "--config",
          "e2e/playwright.config.ts",
        ];
        if (definition.marker)
          args.push(
            "e2e/specs/navigation.spec.ts",
            "--grep",
            "should navigate to Launch Readiness tab",
          );
        const result = await command(args, directory, env);
        const files = absent(results) ? [] : readdirSync(results);
        const evidence = files
          .filter((file) => /^native-process-evidence-.*\.json$/.test(file))
          .map((file) => JSON.parse(readFileSync(join(results, file), "utf8")));
        const endpointsPath = join(results, "native-endpoints.json");
        const endpoints = absent(endpointsPath)
          ? null
          : JSON.parse(readFileSync(endpointsPath, "utf8"));
        if (definition.cleanup)
          assert(endpoints, "Native endpoint/profile evidence missing");
        if (endpoints)
          assert.equal(
            resolve(endpoints.dataDir),
            resolve(allocation.dataPath),
            "Native data identity differs",
          );
        const statsPath = join(results, "results.json");
        const stats = absent(statsPath)
          ? null
          : JSON.parse(readFileSync(statsPath, "utf8")).stats;
        record.exitCode = result.status;
        record.outcome = classifyCase(definition, {
          ...result,
          output:
            readFileSync(join(directory, "stdout.log"), "utf8") +
            readFileSync(join(directory, "stderr.log"), "utf8"),
          dataAbsent: absent(allocation.dataPath),
          profilesAbsent:
            !endpoints ||
            (isAbsolute(endpoints.profileDir) && absent(endpoints.profileDir)),
          sentinelPreserved: !listener || listener.preserved(),
          evidence,
          stats,
          noOwnedProcesses: !definition.cleanup || noOwnedProcesses(evidence),
        });
        record.cleanup = definition.cleanup
          ? "completed; independently observed process exit and absent data/profile"
          : "refused before native root; absent data";
      } finally {
        archiveResults(results, directory, definition.id === "positive");
        await listener?.close();
        save();
      }
    }
    report.completed = true;
  } catch (error) {
    report.error = error.message;
    throw error;
  } finally {
    saveObservation(output, "disk-after-controls.json", diskObservation(root));
    saveObservation(output, "windows-sccache.json", cacheObservation());
    save();
  }
  return report;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  assertHostedWindows(process.env, process.platform, process.arch);
  assert.equal(
    process.env.SCCACHE_GHA_RW_MODE,
    "READ_ONLY",
    "Hosted controls require read-only cache",
  );
  const [output, extra] = process.argv.slice(2);
  assert(
    output && !extra && isAbsolute(output),
    "Expected absolute fresh control output directory",
  );
  await hostedControls(output);
}
