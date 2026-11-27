import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

test("ordinary graph gates LFS consumers behind one central publisher and keeps asset-free checks independent", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const section = (name) =>
    ci.split(`\n  ${name}:`)[1].split(/\n  [a-z][a-z-]*:/)[0];
  assert(ci.includes("hydrate-lfs"));
  for (const name of [
    "style",
    "desktop-tests",
    "desktop-ipc-boundary",
    "select",
    "code-gate",
  ]) {
    const job = section(name);
    assert(!job.includes("restore-lfs-cache"), name);
    assert(job.includes("persist-credentials: false"), name);
    if (name !== "code-gate")
      assert(!job.includes("needs: [select, hydrate-lfs"), name);
  }
  for (const name of [
    "rust",
    "linux-rust",
    "unified-state-fixture",
    "typescript-tests",
    "contract-validation",
  ]) {
    const job = section(name);
    const assets = job.indexOf("uses: ./.github/actions/restore-lfs-cache");
    const setup = job.indexOf("uses: ./.github/actions/setup-node");
    assert(assets > 0 && setup > assets, name);
    assert(job.includes("persist-credentials: false"), name);
    assert.match(
      job,
      /needs: \[select, hydrate-lfs(?:, unified-state-fixture)?\]/,
    );
    assert.match(
      job,
      /ref: \$\{\{ needs\.select\.outputs\.checkout_sha(?: \|\| github\.sha)? \}\}/,
    );
  }
  assert(!section("select").includes("prepare-lfs-assets.test.mjs"));
  const producer = section("unified-state-fixture");
  assert(producer.includes("prepare-lfs-assets.test.mjs"));
  assert(producer.includes("ci-lfs-preparation.test.mjs"));
  assert(!producer.includes("actions/cache/save"));
  const central = section("hydrate-lfs");
  assert.match(central, /needs: \[select\]/);
  assert.match(central, /lanes\['hydrate-lfs'\]\.selected/);
  assert.match(
    central,
    /ref: \$\{\{ needs\.select\.outputs\.checkout_sha \}\}/,
  );
  assert(central.includes("persist-credentials: false"));
  assert(
    central.indexOf("restore-lfs-cache") <
      central.indexOf("actions/cache/save"),
  );
  assert.match(
    central,
    /name: Save prepared LFS objects\n        if: \$\{\{ success\(\) && steps\.lfs\.outputs\.cache-hit != 'true' \}\}\n        continue-on-error: true/,
  );
  assert.match(central, /path: \.git\/lfs\/objects/);
  assert.match(
    central,
    /key: lfs-objects-v2-\$\{\{ hashFiles\('\.lfs-assets-id'\) \}\}/,
  );
  assert.equal((ci.match(/uses: actions\/cache\/save@/g) ?? []).length, 1);
});

test("manual workers retain native authenticated pinned hydration without persistent credentials before candidate setup", () => {
  for (const [file, worker] of [
    ["windows-qualification.yml", "windows"],
    ["apple-qualification.yml", "apple"],
    ["release-qualification.yml", "linux"],
    ["linux-portable-collection.yml", "linux-portable-collection"],
  ]) {
    const text = readFileSync(
      new URL(`../.github/workflows/${file}`, import.meta.url),
      "utf8",
    );
    const job = text.split(`\n  ${worker}:`)[1].split(/\n  [a-z][a-z-]*:/)[0];
    const hydration = job.indexOf("lfs: true");
    const credentials = job.indexOf("persist-credentials: false");
    const setup = job.indexOf("uses: ./.github/actions/setup-node");
    assert(
      hydration > 0 && credentials > hydration && setup > credentials,
      file,
    );
    assert(!job.includes("restore-lfs-cache"), file);
    assert(!job.includes("prepare-lfs-assets.sh"), file);
  }
});
