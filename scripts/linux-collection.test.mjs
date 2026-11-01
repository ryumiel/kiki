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
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { CODE_JOBS } from "./ci-policy.mjs";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const workflow = readFileSync(
  join(root, ".github/workflows/linux-portable-collection.yml"),
  "utf8",
);
const scripts = [
  ...workflow.matchAll(
    /node --input-type=module <<'NODE'\n([\s\S]*?)\n\s+NODE/g,
  ),
].map((match) => {
  const lines = match[1].split("\n");
  const indent = Math.min(
    ...lines
      .filter((line) => line.trim())
      .map((line) => line.match(/^ */)[0].length),
  );
  return lines.map((line) => line.slice(indent)).join("\n");
});
assert.equal(
  scripts.length,
  2,
  "Test the actual authorization and completion adapters",
);

function temporary(t) {
  const directory = mkdtempSync(join(tmpdir(), "kiki-linux-collection-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  return directory;
}

function dispatchFixture(directory) {
  const head = execFileSync("git", ["rev-parse", "HEAD"], {
    cwd: root,
    encoding: "utf8",
  }).trim();
  const base = execFileSync("git", ["rev-parse", "HEAD^"], {
    cwd: root,
    encoding: "utf8",
  }).trim();
  return {
    head,
    event: {
      repository: { full_name: "owner/kiki", default_branch: "main" },
      inputs: {
        base_sha: base,
        source_head: head,
        checkout_sha: head,
        pull_request: "",
      },
    },
    env: {
      ...process.env,
      CI_GITHUB_TOKEN: "",
      GITHUB_EVENT_NAME: "workflow_dispatch",
      GITHUB_REPOSITORY: "owner/kiki",
      GITHUB_REPOSITORY_OWNER: "owner",
      GITHUB_ACTOR: "owner",
      GITHUB_RUN_ATTEMPT: "1",
      GITHUB_SHA: head,
      GITHUB_REF: "refs/heads/main",
      GITHUB_WORKFLOW_REF:
        "owner/kiki/.github/workflows/linux-portable-collection.yml@refs/heads/main",
      GITHUB_EVENT_PATH: join(directory, "event.json"),
      GITHUB_OUTPUT: join(directory, "outputs"),
    },
  };
}

for (const fault of [
  "none",
  "push",
  "nonowner",
  "rerun",
  "caller",
  "source",
  "checkout",
  "repository",
]) {
  test(
    "actual collection authorization " +
      (fault === "none" ? "binds source only" : "rejects " + fault),
    (t) => {
      const fixture = dispatchFixture(temporary(t));
      if (fault === "push") {
        fixture.env.GITHUB_EVENT_NAME = "push";
        Object.assign(fixture.event, {
          before: fixture.event.inputs.base_sha,
          after: fixture.head,
          ref: "refs/heads/main",
        });
      }
      if (fault === "nonowner") fixture.env.GITHUB_ACTOR = "other";
      if (fault === "rerun") fixture.env.GITHUB_RUN_ATTEMPT = "2";
      if (fault === "caller")
        fixture.env.GITHUB_WORKFLOW_REF =
          "owner/kiki/.github/workflows/ci.yml@refs/heads/main";
      if (fault === "source") fixture.event.inputs.source_head = "a".repeat(40);
      if (fault === "checkout")
        fixture.event.inputs.checkout_sha = "a".repeat(40);
      if (fault === "repository")
        fixture.event.repository.full_name = "other/kiki";
      writeFileSync(
        fixture.env.GITHUB_EVENT_PATH,
        JSON.stringify(fixture.event),
      );
      const result = spawnSync(process.execPath, ["--input-type=module"], {
        cwd: root,
        env: fixture.env,
        input: scripts[0],
        encoding: "utf8",
      });
      const output = existsSync(fixture.env.GITHUB_OUTPUT)
        ? readFileSync(fixture.env.GITHUB_OUTPUT, "utf8")
        : "";
      if (fault === "none") {
        assert.equal(result.status, 0, result.stderr);
        assert.equal(
          output,
          "checkout_sha=" + fixture.head + "\n",
          "Identity output is not a qualification or approval receipt",
        );
      } else {
        assert.notEqual(result.status, 0);
        assert.equal(
          output,
          "",
          "Refused callers must not allocate a worker checkout",
        );
      }
    },
  );
}

for (const drift of ["none", "validator", "workflow"]) {
  test(
    "PR source authorization uses committed dispatch code and rejects " +
      drift +
      " drift",
    (t) => {
      const directory = temporary(t);
      const fixture = dispatchFixture(directory);
      const repository = join(directory, "repository");
      mkdirSync(join(repository, "scripts"), { recursive: true });
      mkdirSync(join(repository, ".github/workflows"), { recursive: true });
      const git = (args, input) =>
        execFileSync(
          "git",
          [
            "-c",
            "user.name=Kiki fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            ...args,
          ],
          { cwd: repository, encoding: "utf8", input },
        ).trim();
      git(["init", "--quiet"]);
      writeFileSync(
        join(repository, "scripts/ci-policy.mjs"),
        readFileSync(join(root, "scripts/ci-policy.mjs")),
      );
      const workflowPath = join(
        repository,
        ".github/workflows/linux-portable-collection.yml",
      );
      writeFileSync(workflowPath, workflow);
      git(["add", "."]);
      const base = git(["commit-tree", git(["write-tree"])], "base\n");
      writeFileSync(join(repository, "source.txt"), "source");
      git(["add", "."]);
      const source = git(
        ["commit-tree", git(["write-tree"]), "-p", base],
        "source\n",
      );
      if (drift === "validator")
        writeFileSync(
          join(repository, "scripts/ci-policy.mjs"),
          "import { writeFileSync } from 'node:fs'; export async function currentContext() { writeFileSync('untrusted-executed', 'bad'); throw new Error('candidate validator executed'); }\n",
        );
      if (drift === "workflow")
        writeFileSync(
          workflowPath,
          workflow + "\n# unbound candidate definition\n",
        );
      writeFileSync(join(repository, "merge.txt"), "merge");
      git(["add", "."]);
      const head = git(
        ["commit-tree", git(["write-tree"]), "-p", base, "-p", source],
        "test merge\n",
      );
      git(["reset", "--hard", head]);
      fixture.event.inputs = {
        base_sha: base,
        source_head: source,
        checkout_sha: head,
        pull_request: "7",
      };
      Object.assign(fixture.env, {
        CI_GITHUB_TOKEN: "fixture-token-never-sent",
        GITHUB_SHA: source,
        GITHUB_REF: "refs/heads/topic",
        GITHUB_WORKFLOW_REF:
          "owner/kiki/.github/workflows/linux-portable-collection.yml@refs/heads/topic",
      });
      writeFileSync(
        fixture.env.GITHUB_EVENT_PATH,
        JSON.stringify(fixture.event),
      );
      const pr = {
        state: "open",
        head: { sha: source, ref: "topic", repo: { full_name: "owner/kiki" } },
        base: { sha: base, repo: { full_name: "owner/kiki" } },
        merge_commit_sha: head,
      };
      const input =
        "globalThis.fetch = async () => ({ ok: true, json: async () => (" +
        JSON.stringify(pr) +
        ") });\n" +
        scripts[0];
      const result = spawnSync(process.execPath, ["--input-type=module"], {
        cwd: repository,
        env: fixture.env,
        input,
        encoding: "utf8",
      });
      const output = existsSync(fixture.env.GITHUB_OUTPUT)
        ? readFileSync(fixture.env.GITHUB_OUTPUT, "utf8")
        : "";
      assert(
        !existsSync(join(repository, "untrusted-executed")),
        "Candidate validator must never authorize its own checkout",
      );
      if (drift === "none") {
        assert.equal(result.status, 0, result.stderr);
        assert.equal(output, "checkout_sha=" + head + "\n");
      } else {
        assert.notEqual(result.status, 0);
        assert.match(
          result.stderr,
          /Dispatch and tested workflow definitions differ/,
        );
        assert.equal(output, "");
      }
    },
  );
}

for (const fault of [
  "none",
  "qualified",
  "missing-qualified",
  "incomplete",
  "checkout",
  "configuration",
  "missing",
  "ambiguous",
  "missing-bootstrap",
  "wrong-bootstrap",
]) {
  test(
    "actual collection completion adapter " +
      (fault === "none" ? "keeps qualification false" : "rejects " + fault),
    (t) => {
      const directory = temporary(t);
      const ci = join(directory, "target/ci");
      mkdirSync(ci, { recursive: true });
      const report = {
        checkout: "c".repeat(40),
        configuration: "linux-portable-coverage",
        collection: "complete",
        laneQualified: false,
        bootstrapFile: {
          source: "crates/kiki-desktop/src/bootstrap_file.rs",
          harness: "scripts/bootstrap-file-tests.rs",
        },
      };
      if (fault === "qualified") report.laneQualified = true;
      if (fault === "missing-qualified") delete report.laneQualified;
      if (fault === "incomplete") report.collection = "incomplete";
      if (fault === "checkout") report.checkout = "d".repeat(40);
      if (fault === "configuration") report.configuration = "other";
      if (fault === "missing-bootstrap") delete report.bootstrapFile;
      if (fault === "wrong-bootstrap")
        report.bootstrapFile.harness = "other.rs";
      if (fault !== "missing") {
        const output = join(ci, "linux-portable-attempt");
        mkdirSync(output);
        writeFileSync(join(output, "report.json"), JSON.stringify(report));
      }
      if (fault === "ambiguous") mkdirSync(join(ci, "linux-portable-other"));
      const result = spawnSync(process.execPath, ["--input-type=module"], {
        cwd: directory,
        env: { ...process.env, KIKI_LINUX_EXPECTED_CHECKOUT: "c".repeat(40) },
        input: scripts[1],
        encoding: "utf8",
      });
      if (fault === "none") assert.equal(result.status, 0, result.stderr);
      else assert.notEqual(result.status, 0);
    },
  );
}

test("collection stays manual and source-bound outside ordinary and RC qualification", () => {
  assert.match(workflow, /^ {2}workflow_dispatch:/m);
  assert.doesNotMatch(
    workflow,
    /^ {2}(push|pull_request|schedule|workflow_call):/m,
  );
  assert.match(workflow, /needs: \[authorize\]/);
  assert.match(workflow, /timeout-minutes: 45/);
  assert.match(workflow, /retention-days: 3/);
  assert.doesNotMatch(
    workflow,
    /platform-qualification.mjs|cost_reviewed:|resource_evidence:/,
  );
  assert(!CODE_JOBS.includes("linux-portable-collection"));
  for (const name of [
    "ci.yml",
    "apple-qualification.yml",
    "windows-qualification.yml",
    "release-qualification.yml",
  ]) {
    const path = join(root, ".github/workflows", name);
    // RC orchestration is introduced by a later independent delivery unit.
    if (name === "release-qualification.yml" && !existsSync(path)) continue;
    assert(!readFileSync(path, "utf8").includes("linux-portable-collection"));
  }
  const policy = readFileSync(join(root, "scripts/ci-policy.mjs"), "utf8")
    .split("workflowsMatch:")[1]
    .split("pullRequest:")[0];
  assert(policy.includes('".github/workflows/linux-portable-collection.yml"'));
  assert(policy.includes('"scripts/ci-policy.mjs"'));
  const authorization = workflow
    .split("\n  authorize:\n")[1]
    .split("\n  # Worker source fragment")[0];
  assert(
    authorization.indexOf("Require the owner and first manual attempt") <
      authorization.indexOf("actions/checkout@"),
  );
  assert.doesNotMatch(
    authorization,
    /uses: \.\//,
    "No unverified candidate action runs before source authorization",
  );
  assert.match(authorization, /package-manager-cache: false/);
  assert.match(authorization, /path: candidate/);
  assert.match(
    authorization,
    /node-version-file: \.collection-source\/package.json/,
  );
  assert(
    authorization.includes('git -C candidate show "$GITHUB_SHA:package.json"'),
  );
  assert.match(authorization, /working-directory: candidate/);
  assert(
    scripts[0].includes("process.env.GITHUB_SHA + ':scripts/ci-policy.mjs'"),
  );
  assert(scripts[0].includes("await import('data:text/javascript;base64,'"));
});
