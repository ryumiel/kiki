import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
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
import { join } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

test("Desktop bundle publication preserves identical files and recovers after process death", (t) => {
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
  const run = (bundle, { fail = false, stopAt } = {}) =>
    spawnSync(
      process.execPath,
      [...(stopAt ? ["--import", pathToFileURL(interrupt).href] : []), script],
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
});
