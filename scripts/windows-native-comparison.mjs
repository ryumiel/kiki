import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  closeSync,
  existsSync,
  lstatSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { collectWorkspaceFeatures } from "./ci-coverage.mjs";
import {
  LIBTEST_LIST_ARGS,
  parseInventory,
  parseOutcomes,
} from "./collect-linux-portable.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const digestFile = (path) => hash(readFileSync(path));
const key = (packageName, target) =>
  `${packageName}/${[...target.kind].sort().join("+")}/${target.name}`;
const normalized = (text) => text.replace(/\r\n/g, "\n");

export function completeOutcomes(stdout, inventory, doctest = false) {
  let text = normalized(stdout);
  const completions = [
    ...text.matchAll(
      /^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;.*$/gm,
    ),
  ];
  assert.equal(completions.length, 1, "Missing/mixed complete test result");
  assert.equal(Number(completions[0][4]), 0, "Unexpected benchmark execution");
  assert.equal(
    Number(completions[0][5]),
    0,
    "Filtered test execution is incomplete",
  );
  if (doctest) {
    text = text
      .split("\n")
      .map((line) => {
        const m = line.match(/^test (.+) - compile fail \.\.\. (ok|FAILED)$/);
        return m &&
          !inventory.includes(`${m[1]} - compile fail`) &&
          inventory.includes(m[1])
          ? `test ${m[1]} ... ${m[2]}`
          : line;
      })
      .join("\n");
  }
  return parseOutcomes(text, inventory);
}

function docGroups(stdout, pattern) {
  const text = normalized(stdout),
    groups = [];
  let cursor = 0;
  for (const match of text.matchAll(pattern)) {
    const end = match.index + match[0].length;
    groups.push(text.slice(cursor, end));
    cursor = end;
  }
  assert(groups.length > 0, "Missing doctest completion");
  assert(
    /^(?:\s|all doctests ran in [0-9.]+s; merged doctests compilation took [0-9.]+s)*$/.test(
      text.slice(cursor),
    ),
    "Unexpected/truncated doctest trailer",
  );
  return groups;
}

export function docInventory(stdout) {
  const groups = docGroups(stdout, /^\d+ tests?, \d+ benchmarks?$/gm).map(
    parseInventory,
  );
  const inventory = groups.flat();
  assert.equal(
    new Set(inventory).size,
    inventory.length,
    "Duplicate doctest identity across groups",
  );
  return { groups, inventory: inventory.sort() };
}

export function docOutcomes(stdout, listing) {
  const groups = docGroups(stdout, /^test result: ok\. .*$/gm);
  assert.equal(
    groups.length,
    listing.groups.length,
    "Missing/mixed doctest execution group",
  );
  const outcomes = Object.create(null);
  for (let i = 0; i < groups.length; i++)
    Object.assign(
      outcomes,
      completeOutcomes(groups[i], listing.groups[i], true),
    );
  assert.deepEqual(Object.keys(outcomes).sort(), listing.inventory);
  return outcomes;
}

export function compilerRecords(text) {
  const rows = normalized(text)
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const finished = rows.filter((r) => r.reason === "build-finished");
  assert(
    finished.length === 1 &&
      finished[0].success === true &&
      rows.at(-1) === finished[0],
    "Incomplete compiler output",
  );
  return rows;
}

export function selectHarnesses(text, metadata, selected) {
  const records = compilerRecords(text);
  const packages = metadata.packages.filter(
    (p) =>
      metadata.workspace_members.includes(p.id) && selected.includes(p.name),
  );
  assert.equal(
    packages.length,
    selected.length,
    "Missing/duplicate selected workspace package",
  );
  const expected = packages.flatMap((p) =>
    p.targets
      .filter(
        (t) =>
          t.test &&
          t.kind.some((k) =>
            ["lib", "rlib", "staticlib", "cdylib", "bin", "test"].includes(k),
          ),
      )
      .map((t) => ({ p, t })),
  );
  const actual = records.filter(
    (r) =>
      r.reason === "compiler-artifact" &&
      r.profile?.test &&
      packages.some((p) => p.id === r.package_id),
  );
  assert.equal(
    actual.length,
    expected.length,
    "Missing/unexpected compiler test target",
  );
  const seen = new Set();
  return expected.map(({ p, t }) => {
    const matches = actual.filter(
      (r) => r.package_id === p.id && key(p.name, r.target) === key(p.name, t),
    );
    assert.equal(matches.length, 1, "Missing/duplicate compiler harness");
    const r = matches[0];
    assert(
      r.executable && !seen.has(r.executable),
      "Missing/reused harness executable",
    );
    seen.add(r.executable);
    return {
      package: p.name,
      target: t,
      compiler: r,
      executable: r.executable,
      cwd: dirname(p.manifest_path),
    };
  });
}

export function validateFeatures(text, metadata, expected) {
  const rows = collectWorkspaceFeatures(text, metadata);
  for (const row of rows) {
    assert(
      Object.hasOwn(expected, row.package),
      `Unassigned compiler feature owner ${row.package}`,
    );
    assert.deepEqual(
      [...row.features].sort(),
      [...expected[row.package]].sort(),
      `Compiler features differ for ${row.package}/${row.name}/${row.context}`,
    );
  }
  for (const name of Object.keys(expected))
    assert(
      rows.some((r) => r.package === name),
      `Missing compiled feature owner ${name}`,
    );
  return rows;
}

export function validateWitnesses(phase, witnesses) {
  for (const suite of witnesses) {
    const h = phase.harnesses.find(
      (h) =>
        h.package === suite.package &&
        h.target.name === suite.target &&
        h.target.kind.includes(suite.kind),
    );
    assert(
      h?.inventory.length,
      `Missing/empty native target ${suite.package}/${suite.target}`,
    );
    for (const name of suite.expectedRequiredWitnesses)
      assert(
        h.outcomes[name] === "ok",
        `Missing/ignored/failed native witness ${name}`,
      );
  }
}

export function compareSelections(full, focused, selected) {
  assert.deepEqual(
    [...new Set(focused.harnesses.map((h) => h.package))].sort(),
    [...selected].sort(),
    "Focused package selection differs",
  );
  const ids = (phase) => [
    ...phase.harnesses.flatMap((h) =>
      h.inventory.map((name) => ({
        identity: `${key(h.package, h.target)}/${name}`,
        outcome: h.outcomes[name],
      })),
    ),
    ...phase.doctests.flatMap((h) =>
      h.inventory.map((name) => ({
        identity: `${h.package}/doctest/${name}`,
        outcome: h.outcomes[name],
      })),
    ),
  ];
  const all = ids(full),
    kept = ids(focused);
  assert.equal(
    new Set(all.map((r) => r.identity)).size,
    all.length,
    "Duplicate full test identity",
  );
  assert.equal(
    new Set(kept.map((r) => r.identity)).size,
    kept.length,
    "Duplicate focused test identity",
  );
  for (const h of focused.harnesses) {
    const old = full.harnesses.find(
      (f) => key(f.package, f.target) === key(h.package, h.target),
    );
    assert(old, "Focused target missing from full baseline");
    assert.deepEqual(
      h.inventory,
      old.inventory,
      "Retained target membership changed",
    );
    assert.deepEqual(
      h.compiler.features,
      old.compiler.features,
      "Retained target features changed",
    );
  }
  for (const h of focused.doctests) {
    const old = full.doctests.find((f) => f.package === h.package);
    assert(old, "Focused doctest target missing from baseline");
    assert.deepEqual(
      h.inventory,
      old.inventory,
      "Retained doctest membership changed",
    );
  }
  for (const row of kept) {
    const old = all.find((r) => r.identity === row.identity);
    assert(old && old.outcome === row.outcome, "Retained outcome differs");
  }
  const keptIds = new Set(kept.map((r) => r.identity));
  return all
    .filter((r) => !keptIds.has(r.identity))
    .map((r) => ({
      ...r,
      linuxMapping: "pending independently accepted #385 evidence",
    }));
}

function inside(parent, path) {
  const suffix = relative(realpathSync(parent), realpathSync(path));
  assert(
    !isAbsolute(suffix) && suffix !== ".." && !suffix.startsWith(`..${sep}`),
    "Compiler artifact escaped selected target",
  );
  assert(
    lstatSync(path).isFile() && !lstatSync(path).isSymbolicLink(),
    "Artifact is not a literal file",
  );
}

// All children inherit the enclosing run-windows-native-evidence.ps1 Job Object.
// File descriptors capture complete streams; wait for close, not only exit.
export async function recordCommand(
  executable,
  args,
  { cwd, env, output, label, timeoutMs },
) {
  const directory = join(output, label);
  mkdirSync(directory);
  const stdout = openSync(join(directory, "stdout.log"), "wx"),
    stderr = openSync(join(directory, "stderr.log"), "wx");
  const started = Date.now();
  let child;
  try {
    child = spawn(executable, args, {
      cwd,
      env,
      windowsHide: true,
      stdio: ["ignore", stdout, stderr],
    });
  } finally {
    closeSync(stdout);
    closeSync(stderr);
  }
  const result = await new Promise((done) => {
    let error,
      timedOut = false,
      interrupted = false;
    const interrupt = () => {
      interrupted = true;
      child.kill();
    };
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill();
    }, timeoutMs);
    process.once("SIGINT", interrupt);
    process.once("SIGTERM", interrupt);
    child.once("error", (e) => {
      error = e.message;
    });
    child.once("close", (code, signal) => {
      clearTimeout(timer);
      process.off("SIGINT", interrupt);
      process.off("SIGTERM", interrupt);
      done({
        executable,
        args,
        cwd,
        code,
        signal,
        error,
        timedOut,
        interrupted,
        elapsedMs: Date.now() - started,
      });
    });
  });
  writeFileSync(
    join(directory, "command.json"),
    `${JSON.stringify(result, null, 2)}\n`,
    { flag: "wx" },
  );
  assert(
    !result.error &&
      !result.timedOut &&
      !result.interrupted &&
      result.code === 0 &&
      result.signal === null,
    `Command failed: ${label}; retained ${directory}`,
  );
  return readFileSync(join(directory, "stdout.log"), "utf8");
}

export function selectProduct(text, metadata, recipe, targetRoot) {
  const rows = compilerRecords(text);
  const p = metadata.packages.find(
    (p) =>
      p.name === recipe.package && metadata.workspace_members.includes(p.id),
  );
  assert(p, "Product package missing");
  const products = rows.filter(
    (r) =>
      r.reason === "compiler-artifact" &&
      r.package_id === p.id &&
      r.target?.name === recipe.binary &&
      r.target.kind.includes("bin") &&
      r.profile?.test === false &&
      r.executable,
  );
  assert.equal(products.length, 1, "Missing/ambiguous non-test product");
  const product = products[0];
  assert.equal(product.profile.opt_level, "0", "Expected actual dev profile");
  assert.equal(
    product.profile.debug_assertions,
    true,
    "Expected dev assertions",
  );
  inside(targetRoot, product.executable);
  if (recipe.package === "kiki-desktop")
    assert(
      rows.some(
        (r) =>
          r.reason === "compiler-artifact" &&
          r.target?.name === "tauri" &&
          r.features?.includes("custom-protocol"),
      ),
      "Desktop did not embed frontend through custom-protocol",
    );
  return {
    compiler: product,
    executable: product.executable,
    sha256: digestFile(product.executable),
  };
}

function frontendFiles(directory) {
  const files = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    assert(!entry.isSymbolicLink(), "Linked frontend output refused");
    if (entry.isDirectory()) files.push(...frontendFiles(path));
    else {
      assert(entry.isFile(), "Unexpected frontend output");
      files.push({ path, sha256: digestFile(path) });
    }
  }
  return files.sort((a, b) => a.path.localeCompare(b.path));
}

export async function collectWindows(mode, output, expectedCheckout) {
  assert(
    ["compare", "products"].includes(mode),
    "Expected compare or products",
  );
  assert.equal(process.platform, "win32", "Actual Windows host required");
  assert(
    isAbsolute(output) && /^[a-f0-9]{40}$/.test(expectedCheckout),
    "Absolute fresh output and exact checkout required",
  );
  mkdirSync(output); // Never reuse earlier diagnostics or proof.
  const env = {
    ...process.env,
    CARGO_TARGET_DIR: join(root, "target/dev"),
    CARGO_TERM_COLOR: "never",
    RUST_TEST_THREADS: "1",
  };
  delete env.CARGO_BUILD_TARGET;
  delete env.TAURI_CONFIG;
  delete env.RUST_TEST_NOCAPTURE;
  delete env.RUST_TEST_TIME_UNIT;
  delete env.RUST_TEST_TIME_INTEGRATION;
  delete env.RUST_TEST_TIME_DOCTEST;
  const report = {
    version: 1,
    mode,
    expectedCheckout,
    checkout: null,
    profile: "dev/test",
    completed: false,
    linuxReplacementAccepted: false,
    retirementAccepted: false,
    nativeQualification: false,
    containment: "pending enclosing Windows Job Object receipt",
    phases: [],
    products: [],
  };
  const save = () =>
    writeFileSync(
      join(output, "report.json"),
      `${JSON.stringify(report, null, 2)}\n`,
    );
  const deadline = Date.now() + 45 * 60_000;
  let sequence = 0;
  const run = async (label, exe, args, timeout = 40 * 60_000, cwd = root) => {
    assert(Date.now() < deadline, "Windows collection deadline expired");
    return recordCommand(exe, args, {
      cwd,
      env,
      output,
      label: `${String(sequence++).padStart(3, "0")}-${label}`,
      timeoutMs: Math.min(timeout, deadline - Date.now()),
    });
  };
  try {
    save();
    for (const name of [
      "RUSTFLAGS",
      "CARGO_ENCODED_RUSTFLAGS",
      "RUSTDOCFLAGS",
      "CARGO_BUILD_RUSTFLAGS",
      "RUSTC",
      "RUSTDOC",
    ])
      assert(!env[name], `Undeclared compiler override ${name}`);
    const identity = (
      await run("checkout", "git", ["rev-parse", "HEAD"], 10_000)
    ).trim();
    report.checkout = identity;
    assert.equal(identity, expectedCheckout, "Unexpected checkout");
    assert.equal(
      (
        await run(
          "source-clean",
          "git",
          ["status", "--porcelain", "--untracked-files=no"],
          10_000,
        )
      ).trim(),
      "",
      "Dirty source refused",
    );
    const rust = await run("rustc", "rustc", ["-vV"], 10_000);
    report.rustc = rust;
    const declared = readFileSync(
      join(root, "rust-toolchain.toml"),
      "utf8",
    ).match(/^channel\s*=\s*"([0-9.]+)"/m)?.[1];
    assert(
      declared &&
        rust.includes(`release: ${declared}\n`) &&
        rust.includes("host: x86_64-pc-windows-msvc"),
      "Wrong declared Windows Rust host/toolchain",
    );
    const selectionBytes = readFileSync(
      join(root, "scripts/windows-native-selection.json"),
    );
    const selection = JSON.parse(selectionBytes);
    assert.equal(selection.version, 1);
    report.selectionSha256 = hash(selectionBytes);
    for (const witness of selection.witnesses)
      assert.equal(
        digestFile(join(root, witness.sourcePath)),
        witness.sourceSha256,
        `Native source changed: ${witness.sourcePath}`,
      );
    const metadata = JSON.parse(
      await run(
        "metadata",
        "cargo",
        ["metadata", "--locked", "--no-deps", "--format-version", "1"],
        30_000,
      ),
    );
    report.metadata = metadata;
    const allPackages = metadata.packages
      .filter((p) => metadata.workspace_members.includes(p.id))
      .map((p) => p.name)
      .sort();
    assert.deepEqual(
      allPackages,
      Object.keys(selection.testWorkspaceFeatures).sort(),
      "Unassigned workspace member",
    );
    if (mode === "compare") {
      for (const [phaseName, packages] of [
        ["full", allPackages],
        ["focused", selection.focusedPackages],
      ]) {
        const args =
          phaseName === "full"
            ? ["--workspace"]
            : packages.flatMap((p) => ["-p", p]);
        const compiled = await run(`${phaseName}-compile`, "cargo", [
          "test",
          "--locked",
          ...args,
          "--no-run",
          "--message-format=json",
        ]);
        const phase = {
          name: phaseName,
          resolvedFeatures: validateFeatures(
            compiled,
            metadata,
            selection.testWorkspaceFeatures,
          ),
          harnesses: [],
          doctests: [],
        };
        report.phases.push(phase);
        save();
        const harnesses = selectHarnesses(compiled, metadata, packages);
        for (let i = 0; i < harnesses.length; i++) {
          const h = harnesses[i];
          inside(env.CARGO_TARGET_DIR, h.executable);
          assert.equal(
            realpathSync(dirname(h.executable)),
            realpathSync(join(env.CARGO_TARGET_DIR, "debug/deps")),
            "Harness target/profile differs from Windows host test selection",
          );
          const digest = digestFile(h.executable);
          const inventory = parseInventory(
            normalized(
              await run(
                `${phaseName}-list-${i}`,
                h.executable,
                LIBTEST_LIST_ARGS,
                30_000,
                h.cwd,
              ),
            ),
          );
          const outcomes = completeOutcomes(
            await run(
              `${phaseName}-test-${i}`,
              h.executable,
              ["--format", "pretty"],
              40 * 60_000,
              h.cwd,
            ),
            inventory,
          );
          assert.equal(
            digestFile(h.executable),
            digest,
            "Harness changed during execution",
          );
          phase.harnesses.push({
            ...h,
            executableSha256: digest,
            inventory,
            outcomes,
          });
          save();
        }
        // Per-package doctests have separately recorded feature contexts. They
        // are not compiler-artifact libtests and must never disappear in --no-run.
        for (const name of packages) {
          const p = metadata.packages.find((p) => p.name === name);
          if (
            !p.targets.some(
              (t) =>
                t.doctest && t.kind.some((k) => ["lib", "rlib"].includes(k)),
            )
          )
            continue;
          const argv = ["test", "--locked", "-p", name, "--doc", "--verbose"];
          const listing = docInventory(
            await run(`${phaseName}-docs-list-${name}`, "cargo", [
              ...argv,
              "--",
              ...LIBTEST_LIST_ARGS,
            ]),
          );
          const outcomes = docOutcomes(
            await run(`${phaseName}-docs-test-${name}`, "cargo", [
              ...argv,
              "--",
              "--format",
              "pretty",
            ]),
            listing,
          );
          phase.doctests.push({
            package: name,
            command: ["cargo", ...argv],
            compilerContext:
              "actual rustdoc invocation retained in command stderr; separate per-package context",
            ...listing,
            outcomes,
          });
          save();
        }
        validateWitnesses(phase, selection.witnesses);
      }
      report.removedIdentities = compareSelections(
        report.phases[0],
        report.phases[1],
        selection.focusedPackages,
      );
      report.mappingStatus =
        "pending independently accepted #385 guard and Linux evidence; this report cannot accept retirement";
    } else {
      const npm = join(
        dirname(process.execPath),
        "node_modules/npm/bin/npm-cli.js",
      );
      assert(
        existsSync(npm),
        "Expected setup-node npm CLI beside selected node executable",
      );
      await run("desktop-npm-ci", process.execPath, [
        npm,
        "--prefix",
        "desktop",
        "ci",
      ]);
      await run("desktop-frontend", process.execPath, [
        npm,
        "--prefix",
        "desktop",
        "run",
        "build",
      ]);
      const index = join(root, "desktop/dist/index.html");
      assert(
        lstatSync(index).isFile() && readFileSync(index).length,
        "Fresh frontend entry missing",
      );
      report.frontend = frontendFiles(join(root, "desktop/dist"));
      save();
      for (const recipe of selection.products) {
        const args = [
          "build",
          "--locked",
          "-p",
          recipe.package,
          "--bin",
          recipe.binary,
          ...(recipe.enabledFeatures.length
            ? ["--features", recipe.enabledFeatures.join(",")]
            : []),
          "--message-format=json",
        ];
        const compiled = await run(`build-${recipe.binary}`, "cargo", args);
        const features = validateFeatures(
          compiled,
          metadata,
          recipe.expectedWorkspaceFeatures,
        );
        const product = {
          ...selectProduct(compiled, metadata, recipe, env.CARGO_TARGET_DIR),
          command: ["cargo", ...args],
          resolvedFeatures: features,
          actualProfile: "dev",
          readiness: "pending",
        };
        report.products.push(product);
        save();
        const diagnostics = join(output, `smoke-${recipe.binary}`);
        await run(
          `smoke-${recipe.binary}`,
          "powershell.exe",
          [
            "-NoProfile",
            "-NonInteractive",
            "-File",
            join(root, "scripts/windows-release-smoke.ps1"),
            "-Executable",
            product.executable,
            "-Diagnostics",
            diagnostics,
            "-TimeoutSeconds",
            "30",
          ],
          60_000,
        );
        assert.equal(
          digestFile(product.executable),
          product.sha256,
          "Default product changed before evidence finalized",
        );
        const smoke = JSON.parse(
          readFileSync(join(diagnostics, "report.json"), "utf8"),
        );
        assert(
          smoke.success === true &&
            smoke.executable === product.executable &&
            smoke.readiness ===
              "authenticated normal native runtime; no simulation" &&
            smoke.cleanup === "owned Job Object reached zero active processes",
          "Missing normal readiness/cleanup proof",
        );
        product.readiness = smoke;
        save();
      }
      assert.deepEqual(
        frontendFiles(join(root, "desktop/dist")),
        report.frontend,
        "Frontend changed during product evidence",
      );
    }
    assert.equal(
      (
        await run("final-checkout", "git", ["rev-parse", "HEAD"], 10_000)
      ).trim(),
      identity,
      "Source head changed",
    );
    assert.equal(
      (
        await run(
          "final-clean",
          "git",
          ["status", "--porcelain", "--untracked-files=no"],
          10_000,
        )
      ).trim(),
      "",
      "Source changed during execution",
    );
    report.completed = true;
  } catch (error) {
    report.failure = error.message;
    throw error;
  } finally {
    save();
  }
  return report;
}

if (
  process.argv[1] &&
  pathToFileURL(resolve(process.argv[1])).href === import.meta.url
) {
  assert.equal(
    process.argv.length,
    5,
    "Expected mode absolute-output expected-checkout; invoke through Windows Job wrapper",
  );
  await collectWindows(...process.argv.slice(2));
}
