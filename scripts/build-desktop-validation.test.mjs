import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { test } from "node:test";
import { setTimeout as wait } from "node:timers/promises";
import { pathToFileURL } from "node:url";

test("Desktop bundle publication preserves identical files, recovers after process death, and serializes writers", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-desktop-validation-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const desktop = join(root, "desktop");
  const dist = join(desktop, "dist");
  const backup = join(desktop, ".ephemeral", "validation-bundle-previous");
  const script = join(root, "scripts", "build-desktop-validation.mjs");
  const npm = join(root, "fake-npm.cjs");
  const interrupt = join(root, "interrupt.mjs");
  mkdirSync(join(root, "scripts"));
  mkdirSync(desktop);
  copyFileSync(
    new URL("./build-desktop-validation.mjs", import.meta.url),
    script,
  );
  writeFileSync(
    npm,
    `
const fs = require("node:fs");
const path = require("node:path");
if (process.argv.includes("rio") && process.argv.some(arg => ["validate", "validate:contracts"].includes(arg))) {
  const fixture = process.env.KIKI_LOCAL_UNIFIED_STATE_FIXTURE;
  const digest = process.env.KIKI_LOCAL_UNIFIED_STATE_FIXTURE_SHA256;
  if (process.env.KIKI_UNIFIED_STATE_FIXTURE_MODE !== "local-validation" ||
      fs.readFileSync(fixture, "utf8") !== "{}" || !/^[a-f0-9]{64}$/.test(digest)) {
    process.exit(24);
  }
  fs.appendFileSync(path.join(__dirname, "fixture-consumers.jsonl"), JSON.stringify({ fixture, digest }) + "\\n");
}
if (process.argv.at(-2) !== "--outDir") process.exit(0);
const out = process.argv.at(-1);
if (process.env.KIKI_TEST_BUNDLE === "fail") process.exit(23);
fs.mkdirSync(out, { recursive: true });
for (const [name, contents] of Object.entries(JSON.parse(process.env.KIKI_TEST_BUNDLE))) {
  fs.writeFileSync(path.join(out, name), contents);
}
`,
  );
  writeFileSync(
    interrupt,
    `
import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { basename } from "node:path";
const rename = fs.renameSync;
fs.renameSync = (from, to) => {
  rename(from, to);
  if (basename(to) === process.env.KIKI_TEST_INTERRUPT_DESTINATION) {
    process.kill(process.pid, "SIGKILL");
  }
};
syncBuiltinESMExports();
`,
  );
  const run = (bundle, { fail = false, stopAt, entry = script } = {}) =>
    spawnSync(
      process.execPath,
      [...(stopAt ? ["--import", pathToFileURL(interrupt).href] : []), entry],
      {
        encoding: "utf8",
        timeout: 15_000,
        env: {
          ...process.env,
          npm_execpath: npm,
          KIKI_TEST_BUNDLE: fail ? "fail" : JSON.stringify(bundle),
          KIKI_TEST_INTERRUPT_DESTINATION: stopAt,
        },
      },
    );
  const index = join(dist, "index.html");
  const original = { "index.html": "first", "old.js": "obsolete" };
  const next = { "index.html": "second", "new.js": "new" };
  const first = run(original);
  assert.equal(first.status, 0, first.stderr);
  const originalMtime = statSync(index).mtimeMs;
  const identical = run(original);
  assert.equal(identical.status, 0, identical.stderr);
  assert.match(identical.stdout, /Desktop dist reused/);
  assert.equal(statSync(index).mtimeMs, originalMtime);

  const beforeInstall = run(next, { stopAt: "validation-bundle-previous" });
  assert.ifError(beforeInstall.error);
  assert.notEqual(beforeInstall.status, 0, beforeInstall.stderr);
  assert.equal(existsSync(dist), false);
  assert.equal(readFileSync(join(backup, "index.html"), "utf8"), "first");
  const failed = run(null, { fail: true });
  assert.equal(failed.status, 23, failed.stderr);
  assert.equal(readFileSync(index, "utf8"), "first");
  assert.equal(statSync(index).mtimeMs, originalMtime);
  assert.equal(existsSync(backup), false);

  const afterInstall = run(next, { stopAt: "dist" });
  assert.ifError(afterInstall.error);
  assert.notEqual(afterInstall.status, 0, afterInstall.stderr);
  assert.equal(readFileSync(index, "utf8"), "second");
  assert.equal(existsSync(backup), true);
  const recovered = run(next);
  assert.equal(recovered.status, 0, recovered.stderr);
  assert.match(recovered.stdout, /Desktop dist reused/);
  assert.equal(existsSync(join(dist, "old.js")), false);
  assert.equal(readFileSync(join(dist, "new.js"), "utf8"), "new");
  assert.equal(existsSync(backup), false);

  const ready = join(root, "ready");
  const release = join(root, "release");
  const validate = join(root, "scripts", "validate-local.mjs");
  const cargoStub = join(root, "fake-validation-tools.mjs");
  copyFileSync(new URL("./validate-local.mjs", import.meta.url), validate);
  writeFileSync(
    join(root, "scripts", "cargo-timings.cjs"),
    "module.exports = (args) => args;",
  );
  writeFileSync(
    join(root, "scripts", "observe-linker.mjs"),
    "export const linkerEnvironment = () => null, linkerSnapshot = () => null;",
  );
  writeFileSync(
    cargoStub,
    `
import childProcess from "node:child_process";
import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
const spawn = childProcess.spawnSync;
childProcess.spawnSync = (command, args, options) => {
  if (command === "cargo") {
    if (args[0] === "clippy") {
      fs.writeFileSync(process.env.KIKI_TEST_READY, "");
      const deadline = Date.now() + 10000;
      const pause = new Int32Array(new SharedArrayBuffer(4));
      while (!fs.existsSync(process.env.KIKI_TEST_RELEASE)) {
        if (Date.now() > deadline) throw new Error("Timed out waiting for Rust consumer");
        Atomics.wait(pause, 0, 0, 10);
      }
    }
    if (args[0] === "test" && args.includes("--workspace")) {
      fs.writeFileSync(options.env.KIKI_UNIFIED_STATE_FIXTURE_OUTPUT, "{}");
    }
    return { status: 0 };
  }
  if (["scripts/check-desktop-ipc-boundary.mjs", "scripts/validate-intent-contracts.mjs"].includes(args[0])) {
    return { status: 0 };
  }
  return spawn(command, args, options);
};
syncBuiltinESMExports();
`,
  );
  const owner = spawn(
    process.execPath,
    ["--import", pathToFileURL(cargoStub).href, validate],
    {
      cwd: root,
      stdio: ["ignore", "ignore", "pipe"],
      env: {
        ...process.env,
        npm_execpath: npm,
        KIKI_VALIDATION_TIMINGS: "0",
        KIKI_UNIFIED_STATE_FIXTURE_MODE: "generate",
        KIKI_TEST_BUNDLE: JSON.stringify(next),
        KIKI_TEST_READY: ready,
        KIKI_TEST_RELEASE: release,
      },
    },
  );
  let ownerErrors = "";
  owner.stderr.setEncoding("utf8").on("data", (text) => {
    ownerErrors += text;
  });
  const exited = once(owner, "exit");
  try {
    const deadline = Date.now() + 5000;
    while (!existsSync(ready) && Date.now() < deadline) await wait(10);
    assert.ok(
      existsSync(ready),
      "the first validation must reach its Rust consumer",
    );
    const alias = join(
      dirname(root),
      basename(root).toUpperCase(),
      "scripts",
      basename(script),
    );
    const contender = run(original, {
      entry: existsSync(alias) ? alias : script,
    });
    assert.ifError(contender.error);
    assert.notEqual(contender.status, 0, contender.stderr);
    assert.match(contender.stderr, /EADDRINUSE/);
    assert.equal(readFileSync(index, "utf8"), "second");
  } finally {
    writeFileSync(release, "");
    const [status] = await exited;
    assert.equal(status, 0, ownerErrors);
  }
  const consumers = readFileSync(join(root, "fixture-consumers.jsonl"), "utf8")
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  assert.equal(consumers.length, 2);
  assert.deepEqual(consumers[0], consumers[1]);
  assert.equal(existsSync(consumers[0].fixture), false);
});
