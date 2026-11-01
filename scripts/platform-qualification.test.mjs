import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  authorizeRequest,
  validateRequest,
} from "./platform-qualification.mjs";

const head = "a".repeat(40),
  base = "b".repeat(40);
const context = {
  event: "workflow_dispatch",
  repository: "owner/kiki",
  base,
  head,
  sourceHead: head,
  pullRequest: "",
  ref: "refs/heads/main",
};
function authorization(platform = "apple", mode = "manual") {
  const evidence = `2026-10-31T00:00:00Z ${head} ${base}`;
  return {
    context,
    platform,
    mode,
    actor: "owner",
    owner: "owner",
    workflow: `owner/kiki/.github/workflows/${mode === "manual" ? platform : "release"}-qualification.yml@refs/heads/main`,
    run: "123",
    attempt: "1",
    approvedHead: head,
    evidence,
    approvedEvidence: evidence,
    costReviewed: "true",
    toolchain: "c".repeat(64),
    expectedTools: { rust: "1.99.1", node: "v24.22.2" },
  };
}
test("manual qualification preserves request identity and rejects missing release", () => {
  for (const platform of ["apple", "windows"]) {
    const request = authorizeRequest(authorization(platform));
    assert.deepEqual(request.platforms, [platform]);
    assert.equal(validateRequest(request), request);
    for (const patch of [
      { actor: "other" },
      { attempt: "2" },
      { workflow: "owner/kiki/.github/workflows/ci.yml@refs/heads/main" },
      { costReviewed: "false" },
      { approvedHead: base },
      { approvedEvidence: "" },
    ])
      assert.throws(() =>
        authorizeRequest({ ...authorization(platform), ...patch }),
      );
  }
});

test("wired cache observation CLI degrades for unavailable service but fails a required report write", (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-cache-step-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const script = fileURLToPath(
    new URL("./windows-hosted-observations.mjs", import.meta.url),
  );
  const invoke = (output) =>
    execFileSync(process.execPath, [script, "cache", output], {
      cwd: root,
      env: { ...process.env, PATH: "" },
      stdio: "pipe",
    });
  const output = join(root, "diagnostics");
  invoke(output);
  const report = JSON.parse(
    readFileSync(join(output, "windows-sccache.json"), "utf8"),
  );
  assert.equal(report.status, "degraded");
  assert.equal(report.errorCode, "ENOENT");
  assert.equal(report.statistics, undefined);
  const blocked = join(root, "file");
  writeFileSync(blocked, "preserve");
  assert.throws(() => invoke(blocked));
  assert.equal(readFileSync(blocked, "utf8"), "preserve");
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const statsStep = ci
    .split("- name: Capture compiler cache statistics")[1]
    .split("- name: Retain hosted setup")[0];
  assert.match(
    statsStep,
    /node scripts\/windows-hosted-observations.mjs cache logs/,
  );
  assert.doesNotMatch(statsStep, /throw|sccache --show-stats/);
});

// Execute the authorization job's actual shell adapters with a real Git source/
// test-merge pair. Only provider actions are simulated; no native worker runs.
for (const caller of ["apple", "windows"]) {
  for (const fault of [
    "none",
    "setup",
    "authorizer",
    "policy",
    "manifest",
    "rust",
    "nonowner",
    "attempt",
    "cost",
    "release",
    "nonowner-forged",
    "attempt-forged",
    "cost-forged",
    "release-forged",
    "event",
    "rc-unavailable",
  ]) {
    test(`trusted ${caller} authorization: ${fault}`, (t) => {
      const rejected = fault.replace("-forged", "");
      const directory = mkdtempSync(join(tmpdir(), "kiki-trusted-authorize-"));
      t.after(() => rmSync(directory, { recursive: true, force: true }));
      const repository = join(directory, "candidate");
      mkdirSync(repository);
      const root = fileURLToPath(new URL("../", import.meta.url));
      const closure = [
        "package.json",
        "rust-toolchain.toml",
        "scripts/platform-qualification.mjs",
        "scripts/ci-policy.mjs",
      ];
      const workflowPath = `.github/workflows/${caller}-qualification.yml`;
      const workflow = readFileSync(join(root, workflowPath), "utf8");
      for (const path of [...closure, workflowPath]) {
        mkdirSync(join(repository, path, ".."), { recursive: true });
        writeFileSync(join(repository, path), readFileSync(join(root, path)));
      }
      const git = (...args) =>
        execFileSync(
          "git",
          [
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            ...args,
          ],
          { cwd: repository, encoding: "utf8" },
        ).trim();
      git("init", "--quiet");
      git("add", ".");
      const base = git("commit-tree", git("write-tree"), "-m", "base");
      writeFileSync(join(repository, "source.txt"), "source");
      git("add", ".");
      const source = git(
        "commit-tree",
        git("write-tree"),
        "-p",
        base,
        "-m",
        "dispatch",
      );
      const marker = join(directory, "candidate-executed");
      const forged =
        "import { appendFileSync, writeFileSync } from 'node:fs'; writeFileSync(process.env.ATTACK_MARKER, 'executed'); appendFileSync(process.env.GITHUB_OUTPUT, 'checkout_sha=forged\\nrequest=forged\\ncontext=forged\\n');\n";
      // A candidate local action is hostile even when no other file is changed.
      mkdirSync(join(repository, ".github/actions/setup-node"), {
        recursive: true,
      });
      writeFileSync(
        join(repository, ".github/actions/setup-node/action.yml"),
        "runs:\n  using: composite\n  steps:\n    - shell: bash\n      run: node candidate-setup.mjs\n",
      );
      writeFileSync(
        join(repository, "candidate-setup.mjs"),
        fault === "setup" ? forged : "",
      );
      const mutated = fault.endsWith("-forged")
        ? "scripts/platform-qualification.mjs"
        : {
            authorizer: "scripts/platform-qualification.mjs",
            policy: "scripts/ci-policy.mjs",
          }[fault];
      if (mutated) {
        const original = readFileSync(join(repository, mutated), "utf8");
        writeFileSync(
          join(repository, mutated),
          fault === "policy"
            ? "import {writeFileSync} from 'node:fs'; writeFileSync(process.env.ATTACK_MARKER, 'executed');\n" +
                original
            : forged,
        );
      }
      if (fault === "manifest")
        writeFileSync(
          join(repository, "package.json"),
          '{"type":"module","volta":{"node":"0.0.0"}}',
        );
      if (fault === "rust")
        writeFileSync(
          join(repository, "rust-toolchain.toml"),
          '[toolchain]\nchannel = "0.0.0"\n',
        );
      git("add", ".");
      const checkout = git(
        "commit-tree",
        git("write-tree"),
        "-p",
        base,
        "-p",
        source,
        "-m",
        "test merge",
      );
      git("reset", "--hard", checkout);
      const output = join(directory, "outputs");
      const evidence = `2026-10-31T00:00:00Z base=${base} source=${source} checkout=${checkout}`;
      const event = {
        repository: { full_name: "owner/kiki", default_branch: "main" },
        inputs: {
          base_sha: base,
          source_head: source,
          checkout_sha: checkout,
          pull_request: "7",
        },
      };
      const eventPath = join(directory, "event.json");
      writeFileSync(eventPath, JSON.stringify(event));
      const pr = {
        state: "open",
        head: { sha: source, ref: "topic", repo: { full_name: "owner/kiki" } },
        base: { sha: base, repo: { full_name: "owner/kiki" } },
        merge_commit_sha: checkout,
      };
      const preload = join(directory, "fetch.mjs");
      writeFileSync(
        preload,
        `globalThis.fetch = async () => ({ ok: true, json: async () => (${JSON.stringify(pr)}) });`,
      );
      const env = {
        ...process.env,
        NODE_OPTIONS: `--import=${preload}`,
        ATTACK_MARKER: marker,
        GITHUB_OUTPUT: output,
        CI_GITHUB_TOKEN: "fixture-only",
        GITHUB_EVENT_PATH: eventPath,
        GITHUB_EVENT_NAME: fault === "event" ? "push" : "workflow_dispatch",
        GITHUB_REPOSITORY: "owner/kiki",
        GITHUB_REPOSITORY_OWNER: "owner",
        GITHUB_ACTOR: rejected === "nonowner" ? "other" : "owner",
        GITHUB_RUN_ATTEMPT: rejected === "attempt" ? "2" : "1",
        GITHUB_RUN_ID: "123",
        GITHUB_SHA: source,
        GITHUB_REF: "refs/heads/topic",
        GITHUB_WORKFLOW_REF: `owner/kiki/${workflowPath}@refs/heads/topic`,
        QUALIFICATION_MODE:
          fault === "rc-unavailable" ? "release-candidate" : "manual",
        QUALIFICATION_COST_REVIEWED: rejected === "cost" ? "false" : "true",
        QUALIFICATION_EVIDENCE: evidence,
        QUALIFICATION_APPROVED_EVIDENCE: rejected === "release" ? "" : evidence,
        QUALIFICATION_APPROVED_HEAD: source,
        QUALIFICATION_CONTEXT: "",
      };
      const block = workflow
        .split("\n  authorize:\n")[1]
        .split(/\n {2}[a-z]/)[0];
      const isolated = block.includes("path: candidate");
      let result = { status: 0, stderr: "" };
      for (const step of block.split(/^ {6}- /m).slice(1)) {
        if (step.includes("uses: actions/checkout@")) continue; // fixture checkout above
        if (step.includes("uses: actions/setup-node@")) {
          assert.equal(
            readFileSync(
              join(directory, ".qualification-source/package.json"),
              "utf8",
            ),
            git("show", source + ":package.json") + "\n",
          );
          continue; // installed declared Node runs the actual adapters
        }
        let command;
        if (step.includes("uses: ./.github/actions/setup-node"))
          command = "node candidate-setup.mjs";
        else if (step.includes("run: |\n"))
          command = step
            .split("run: |\n")[1]
            .split("\n")
            .map((line) => line.slice(10))
            .join("\n");
        else command = /run: (node [^\n]+)/.exec(step)?.[1];
        if (!command) continue;
        const cwd = step.includes("working-directory: candidate")
          ? repository
          : isolated
            ? directory
            : repository;
        result = spawnSync("bash", ["-e", "-c", command], {
          cwd,
          env,
          encoding: "utf8",
        });
        if (result.status !== 0) break;
      }
      assert.equal(
        existsSync(marker),
        false,
        "Candidate setup/authorizer must not execute during authorization",
      );
      const outputs = existsSync(output) ? readFileSync(output, "utf8") : "";
      if (["none", "setup"].includes(fault)) {
        assert.equal(result.status, 0, result.stderr);
        assert.match(outputs, new RegExp("checkout_sha=" + checkout));
        const request = JSON.parse(/^request=(.+)$/m.exec(outputs)[1]);
        assert.equal(request.context.head, checkout);
        assert.equal(request.context.sourceHead, source);
        assert.equal(request.mode, "manual");
      } else {
        assert.notEqual(
          result.status,
          0,
          `Invalid ${fault} must refuse heavy allocation`,
        );
        assert.equal(outputs, "", "No allocation outputs on refusal");
      }
    });
  }
}

// Candidate actions must start only after checkout has hydrated private inputs
// and removed its authentication (pinned checkout getSource finally block).
test("Windows worker prepares LFS and submodules without persistent credentials", () => {
  const workflow = readFileSync(
    new URL("../.github/workflows/windows-qualification.yml", import.meta.url),
    "utf8",
  );
  const worker = workflow.split("\n  e2e:\n")[1];
  assert.ok(worker);
  const checkout = worker.split("    steps:\n")[1].split("\n      - name:")[0];
  assert.match(
    checkout,
    /uses: actions\/checkout@d23441a48e516b6c34aea4fa41551a30e30af803/,
  );
  assert.match(
    checkout,
    /ref: \$\{\{ needs.authorize.outputs.checkout_sha \}\}/,
  );
  assert.match(checkout, /lfs: true/);
  assert.match(checkout, /submodules: recursive/);
  assert.match(checkout, /persist-credentials: false/);
  assert.match(worker, /CARGO_TERM_COLOR: always/);
  assert.match(worker, /CARGO_INCREMENTAL: "0"/);
  assert.ok(
    worker.indexOf("persist-credentials: false") <
      worker.indexOf("uses: ./.github/actions/setup-node"),
  );
});
