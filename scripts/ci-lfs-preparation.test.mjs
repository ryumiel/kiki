import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const scripts = fileURLToPath(new URL("./", import.meta.url));
function fixture(t) {
  const top = realpathSync(mkdtempSync(join(tmpdir(), "kiki-source-cache-")));
  t.after(() => rmSync(top, { recursive: true, force: true }));
  const root = join(top, "checkout");
  const temp = join(top, "runner temp");
  mkdirSync(root);
  mkdirSync(temp);
  const env = {
    ...process.env,
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: "/dev/null",
    GITHUB_ACTIONS: "true",
    GITHUB_WORKSPACE: root,
    RUNNER_TEMP: temp,
    GITHUB_EVENT_NAME: "push",
    GITHUB_REF: "refs/heads/main",
    GITHUB_OUTPUT: join(top, "output"),
  };
  const run = (command, args, options = {}) =>
    spawnSync(command, args, { cwd: root, env, encoding: "utf8", ...options });
  const git = (...args) => {
    const r = run("git", args);
    assert.equal(r.status, 0, r.stderr);
    return r.stdout.trim();
  };
  git("init");
  git("config", "user.name", "CI preparation tests");
  git("config", "user.email", "tests@example.invalid");
  writeFileSync(join(root, "source"), "source\n");
  git("add", ".");
  git("commit", "-m", "fixture");
  env.GITHUB_SHA = git("rev-parse", "HEAD");
  const helper = (name) => run("bash", [join(scripts, name)]);
  return { top, root, temp, env, git, helper };
}

test("source credentials remain available until preparation ends, then v6 host/container includes and files are removed", (t) => {
  const f = fixture(t);
  const file = join(f.temp, "git-credentials-abcd-1234.config");
  writeFileSync(
    file,
    '[http "https://github.com/"]\n extraheader = AUTHORIZATION: fixture-only\n',
  );
  const key = `includeIf.gitdir:${f.root.replaceAll("\\", "/")}/.git.path`;
  f.git("config", key, file);
  f.git(
    "config",
    "includeIf.gitdir:/github/workspace/.git.path",
    `/github/runner_temp/${basename(file)}`,
  );
  assert.equal(
    f.git(
      "config",
      "--includes",
      "--get",
      "http.https://github.com/.extraheader",
    ),
    "AUTHORIZATION: fixture-only",
  );
  const r = f.helper("finish-ci-source.sh");
  assert.equal(r.status, 0, r.stderr);
  assert(!existsSync(file));
  assert.equal(
    f.git("config", "--local", "--list").includes("git-credentials-"),
    false,
  );
  assert(!r.stdout.includes("AUTHORIZATION"));
});

test("source cleanup also handles legacy headers and an already credential-free checkout", (t) => {
  const f = fixture(t);
  f.git("config", "http.https://github.com/.extraheader", "fixture-only");
  assert.equal(f.helper("finish-ci-source.sh").status, 0);
  assert.equal(f.helper("finish-ci-source.sh").status, 0);
});

test("an unreadable authentication check cannot claim successful credential removal", (t) => {
  const f = fixture(t);
  const file = join(f.temp, "unrelated-config");
  writeFileSync(file, "invalid git configuration\n");
  f.git("config", "include.path", file);
  assert.notEqual(f.helper("finish-ci-source.sh").status, 0);
  assert.equal(readFileSync(file, "utf8"), "invalid git configuration\n");
});

test("source cleanup does not delete credential-shaped files outside runner temp or follow links", (t) => {
  for (const linked of [false, true]) {
    const f = fixture(t);
    const outside = join(f.top, "git-credentials-abcd.config");
    writeFileSync(outside, "sentinel");
    const file = linked ? join(f.temp, "git-credentials-abcd.config") : outside;
    if (linked) symlinkSync(outside, file);
    f.git(
      "config",
      `includeIf.gitdir:${f.root.replaceAll("\\", "/")}/.git.path`,
      file,
    );
    assert.notEqual(f.helper("finish-ci-source.sh").status, 0);
    assert.equal(readFileSync(outside, "utf8"), "sentinel");
  }
});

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
    if (name !== "desktop-tests")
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
    const cleanup = job.indexOf("bash scripts/finish-ci-source.sh");
    const setup = job.indexOf("uses: ./.github/actions/setup-node");
    assert(assets > 0 && cleanup > assets && setup > cleanup, name);
    assert.match(
      job,
      /needs: \[select, hydrate-lfs(?:, unified-state-fixture)?\]/,
    );
    assert.match(
      job,
      /ref: \$\{\{ needs\.select\.outputs\.checkout_sha(?: \|\| github\.sha)? \}\}/,
    );
    assert.match(
      job,
      /name: End authenticated source preparation\n(?:        id: source-preparation\n)?        if: \$\{\{ always\(\) \}\}/,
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
  assert(
    central.indexOf("finish-ci-source.sh") >
      central.indexOf("restore-lfs-cache"),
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

test("Desktop diagnostics require credential cleanup without asset preparation", () => {
  const workflow = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const desktop = workflow
    .split("\n  desktop-tests:")[1]
    .split("\n  contract-validation:")[0];
  const steps = desktop.split("\n      - ").slice(1);
  const field = (step, name) =>
    new RegExp(`^        ${name}: (.*)$`, "m").exec(step)?.[1];
  const cleanup = steps.find((s) =>
    s.includes("run: bash scripts/finish-ci-source.sh"),
  );
  const cleanupId = field(cleanup, "id") || "source-preparation";
  function eligible(condition, outcomes, cancelled, laterFailure) {
    assert(condition, "Explicit diagnostic continuation condition required");
    return condition
      .replace(/^\$\{\{\s*|\s*\}\}$/g, "")
      .split(/\s*&&\s*/)
      .every((clause) => {
        if (clause === "!cancelled()") return !cancelled;
        if (clause === "success()")
          return (
            !laterFailure &&
            Object.values(outcomes).every((v) => v === "success")
          );
        const match = /^steps\.([a-zA-Z0-9_-]+)\.outcome == 'success'$/.exec(
          clause,
        );
        assert(match, `Unmodeled GitHub condition: ${clause}`);
        return outcomes[match[1]] === "success";
      });
  }
  for (const name of ["Run tests", "Build frontend"]) {
    const command = steps.find((s) => s.startsWith(`name: ${name}\n`));
    assert(command, `Missing Desktop ${name}`);
    const condition = field(command, "if");
    for (const cleanupResult of ["failure", "skipped", undefined]) {
      assert.equal(
        eligible(condition, { [cleanupId]: cleanupResult }, false, true),
        false,
        `${name} must not execute after failed or absent preparation`,
      );
    }
    const prepared = { [cleanupId]: "success" };
    assert.equal(eligible(condition, prepared, false, false), true);
    assert.equal(
      eligible(condition, prepared, false, true),
      true,
      "Preserve diagnostics after a later check failure",
    );
    assert.equal(eligible(condition, prepared, true, false), false);
  }
  assert(
    field(cleanup, "id"),
    "Prerequisite outcomes must refer to actual identified steps",
  );
});
