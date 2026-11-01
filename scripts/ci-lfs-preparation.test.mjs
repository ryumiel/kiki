import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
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
import { dirname, join } from "node:path";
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
  const key = `includeIf.gitdir:${f.root}/.git.path`;
  f.git("config", key, file);
  f.git(
    "config",
    "includeIf.gitdir:/github/workspace/.git.path",
    `/github/runner_temp/${file.split("/").pop()}`,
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
    f.git("config", `includeIf.gitdir:${f.root}/.git.path`, file);
    assert.notEqual(f.helper("finish-ci-source.sh").status, 0);
    assert.equal(readFileSync(outside, "utf8"), "sentinel");
  }
});

function cacheObject(f) {
  const bytes = Buffer.from("verified cache object\0");
  const oid = createHash("sha256").update(bytes).digest("hex");
  const path = join(
    f.root,
    ".git/lfs/objects",
    oid.slice(0, 2),
    oid.slice(2, 4),
    oid,
  );
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, bytes);
  return path;
}
test("only exact main push with safe hash-verified objects authorizes an optional cache save", (t) => {
  const f = fixture(t);
  cacheObject(f);
  const r = f.helper("check-lfs-cache-save.sh");
  assert.equal(r.status, 0, r.stderr);
  assert.equal(readFileSync(f.env.GITHUB_OUTPUT, "utf8"), "allowed=true\n");
});

test("PR, manual, off-main, stale checkout, corrupt objects and cache links never authorize a save", (t) => {
  for (const scenario of [
    "pr",
    "manual",
    "branch",
    "stale",
    "corrupt",
    "link",
  ]) {
    const f = fixture(t);
    const path = cacheObject(f);
    if (scenario === "pr") f.env.GITHUB_EVENT_NAME = "pull_request";
    if (scenario === "manual") f.env.GITHUB_EVENT_NAME = "workflow_dispatch";
    if (scenario === "branch") f.env.GITHUB_REF = "refs/heads/topic";
    if (scenario === "stale") f.env.GITHUB_SHA = "a".repeat(40);
    if (scenario === "corrupt") writeFileSync(path, "corrupt");
    if (scenario === "link")
      symlinkSync(f.temp, join(f.root, ".git/lfs/objects/unsafe"));
    assert.notEqual(f.helper("check-lfs-cache-save.sh").status, 0, scenario);
    assert(!existsSync(f.env.GITHUB_OUTPUT), scenario);
  }
});

test("ordinary graph has independent consumers, asset-free checks and a nonfatal trusted cache publisher", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const section = (name) =>
    ci.split(`\n  ${name}:`)[1].split(/\n  [a-z][a-z-]*:/)[0];
  assert(!ci.includes("hydrate-lfs"));
  for (const name of ["style", "desktop-ipc-boundary", "select", "code-gate"]) {
    const job = section(name);
    assert(!job.includes("restore-lfs-cache"), name);
    assert(job.includes("persist-credentials: false"), name);
  }
  for (const name of [
    "rust",
    "unified-state-fixture",
    "typescript-tests",
    "desktop-tests",
    "contract-validation",
  ]) {
    const job = section(name);
    const assets = job.indexOf("uses: ./.github/actions/restore-lfs-cache");
    const cleanup = job.indexOf("bash scripts/finish-ci-source.sh");
    const setup = job.indexOf("uses: ./.github/actions/setup-node");
    assert(assets > 0 && cleanup > assets && setup > cleanup, name);
    assert.match(
      job,
      /name: End authenticated source preparation\n(?:        id: source-preparation\n)?        if: \$\{\{ always\(\) \}\}/,
    );
  }
  assert(!section("select").includes("prepare-lfs-assets.test.mjs"));
  const producer = section("unified-state-fixture");
  assert(producer.includes("prepare-lfs-assets.test.mjs"));
  assert(producer.includes("ci-lfs-preparation.test.mjs"));
  assert.match(
    producer,
    /github.event_name == 'push' && github.ref == 'refs\/heads\/main'/,
  );
  assert.match(
    producer,
    /name: Save verified LFS objects\n        if: [^\n]+\n        continue-on-error: true/,
  );
  assert.match(producer, /path: \.git\/lfs\/objects/);
  assert.equal((ci.match(/uses: actions\/cache\/save@/g) ?? []).length, 1);
});

test("manual workers retain authenticated pinned hydration without persistent credentials, then verify before candidate setup", () => {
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
    const verifier = job.indexOf("bash scripts/prepare-lfs-assets.sh");
    const setup = job.indexOf("uses: ./.github/actions/setup-node");
    assert(
      hydration > 0 &&
        credentials > hydration &&
        verifier > credentials &&
        setup > verifier,
      file,
    );
    assert(!job.includes("restore-lfs-cache"), file);
  }
});

test("Desktop commands require successful assets and credential cleanup even with diagnostic continuation", () => {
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
  const assets = steps.find((s) =>
    s.includes("uses: ./.github/actions/restore-lfs-cache"),
  );
  const cleanup = steps.find((s) =>
    s.includes("run: bash scripts/finish-ci-source.sh"),
  );
  const assetId = field(assets, "id") || "lfs";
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
    for (const [assetResult, cleanupResult] of [
      ["failure", "success"],
      ["success", "failure"],
      ["skipped", "success"],
      ["success", "skipped"],
      [undefined, "success"],
      ["success", undefined],
    ]) {
      assert.equal(
        eligible(
          condition,
          { [assetId]: assetResult, [cleanupId]: cleanupResult },
          false,
          true,
        ),
        false,
        `${name} must not execute after failed or absent preparation`,
      );
    }
    const prepared = { [assetId]: "success", [cleanupId]: "success" };
    assert.equal(eligible(condition, prepared, false, false), true);
    assert.equal(
      eligible(condition, prepared, false, true),
      true,
      "Preserve diagnostics after a later check failure",
    );
    assert.equal(eligible(condition, prepared, true, false), false);
  }
  assert(
    field(assets, "id") && field(cleanup, "id"),
    "Prerequisite outcomes must refer to actual identified steps",
  );
});
