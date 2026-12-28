import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { posix } from "node:path";
import { test } from "node:test";
import {
  CODE_JOBS,
  changedPaths,
  codeGate,
  compareContexts,
  DOCS_JOBS,
  docsGate,
  select,
  selectsCompilerCache,
  validateSelection,
  workflowContext,
} from "./ci-policy.mjs";
import { assertWorkerAuthorization } from "./qualification-workflow-assertions.mjs";

const base = "a".repeat(40);
const head = "b".repeat(40);
test("compiler cache checks follow the action, its callers and its test inputs", () => {
  const product = "desktop/src/App.tsx";
  assert.equal(selectsCompilerCache([product]), false);
  for (const input of [
    ".github/actions/setup-rust-cache/action.yml",
    ".github/workflows/audits.yml",
    ".github/workflows/ci.yml",
    "scripts/compiler-cache.test.mjs",
    "scripts/observe-linker.mjs",
    "scripts/observe-linker.rs",
    "scripts/ci-policy.mjs",
    "scripts/ci-policy.test.mjs",
    "package.json",
  ]) {
    assert.equal(selectsCompilerCache([product, input]), true, input);
  }
});

function needsFor(paths) {
  const selection = select(paths, base, head);
  return {
    select: {
      result: "success",
      outputs: { selection: JSON.stringify(selection) },
    },
    ...Object.fromEntries(
      CODE_JOBS.map((job) => [
        job,
        { result: selection.lanes[job].selected ? "success" : "skipped" },
      ]),
    ),
  };
}

test("docs-only explicit skips succeed; mixed, unknown and shared inputs select every current lane", () => {
  assert.equal(
    codeGate(needsFor(["docs/ci/README.md", "README.md"]), head),
    true,
  );
  const embeddedEvidence = "docs/knowledge/f14-gauge-evidence.json";
  assert.ok(
    Object.values(select([embeddedEvidence], base, head).lanes).every(
      (entry) => entry.selected,
    ),
  );
  for (const path of [
    embeddedEvidence,
    "unknown-input",
    "Cargo.lock",
    "contracts/a.json",
    ".github/workflows/docs.yml",
    "scripts/ci-policy.mjs",
    ".cargo/config.toml",
    "crates/a/build.rs",
  ]) {
    const selected = select(["docs/a.md", path], base, head);
    assert.ok(Object.values(selected.lanes).every((v) => v.selected));
    assert.equal(codeGate(needsFor([path]), head), true);
  }
});

test("the intent validator and its tests each select contract validation", () => {
  for (const path of [
    "scripts/validate-intent-contracts.mjs",
    "scripts/validate-intent-contracts.test.mjs",
  ]) {
    const { lanes } = select([path], base, head);
    assert.equal(lanes["contract-validation"].selected, true, path);
  }
});

test("every required result fails closed for failures, cancellation, unknown, missing and unexpected skips", () => {
  for (const job of CODE_JOBS) {
    for (const result of [
      "failure",
      "cancelled",
      "skipped",
      "neutral",
      undefined,
    ]) {
      const needs = needsFor(["Cargo.lock"]);
      needs[job] = { result };
      assert.throws(() => codeGate(needs, head), new RegExp(job));
    }
    const needs = needsFor(["Cargo.lock"]);
    delete needs[job];
    assert.throws(() => codeGate(needs, head));
  }
  const unselected = needsFor(["README.md"]);
  unselected.rust.result = "success";
  assert.throws(() => codeGate(unselected, head), /explicit unselected skip/);
});

test("selector failures, stale revision, empty and malformed output cannot authorize skips", () => {
  for (const result of ["failure", "cancelled", "skipped", undefined]) {
    const needs = needsFor(["README.md"]);
    needs.select.result = result;
    assert.throws(() => codeGate(needs, head));
  }
  for (const output of ["", "{}", "null", "[]", "{"]) {
    const needs = needsFor(["README.md"]);
    needs.select.outputs.selection = output;
    assert.throws(() => codeGate(needs, head));
  }
  assert.throws(() => codeGate(needsFor(["README.md"]), base), /head differs/);
  for (const mutate of [
    (s) => {
      s.version = 2;
    },
    (s) => {
      s.lanes.rust.selected = "false";
    },
    (s) => {
      delete s.lanes.rust;
    },
    (s) => {
      s.lanes.new = s.lanes.rust;
    },
    (s) => {
      s.lanes.rust.reason = "";
    },
    (s) => {
      s.pathCount = 0;
    },
    (s) => {
      s.base = "0".repeat(40);
    },
  ]) {
    const selection = select(["README.md"], base, head);
    mutate(selection);
    assert.throws(() => validateSelection(selection));
  }
});

test("audit and documentation-advisory failures remain independent of correctness", () => {
  const needs = needsFor(["Cargo.lock"]);
  for (const surface of ["cargo", "root", "desktop"])
    needs[`audit-${surface}`] = { result: "failure" };
  assert.equal(codeGate(needs, head), true);
  const docs = Object.fromEntries(
    DOCS_JOBS.map((job) => [job, { result: "success" }]),
  );
  docs.advisory = { result: "failure" };
  assert.equal(docsGate(docs), true);
  for (const job of DOCS_JOBS) {
    for (const result of ["failure", "cancelled", "skipped", undefined])
      assert.throws(() => docsGate({ ...docs, [job]: { result } }));
  }
});

test("audit surfaces select independently on relevant changes", () => {
  // The root manifest owns the shared Node/npm baseline used by every audit.
  assert.ok(
    Object.values(select(["package.json"], base, head).audits).every(
      (entry) => entry.selected,
    ),
  );
  for (const [surface, path] of [
    ["cargo", "crates/core/Cargo.toml"],
    ["root", "package-lock.json"],
    ["desktop", "desktop/package.json"],
  ]) {
    const selection = select([path], base, head);
    assert.deepEqual(
      Object.entries(selection.audits)
        .filter(([, v]) => v.selected)
        .map(([name]) => name),
      [surface],
    );
  }
  assert.ok(
    Object.values(
      select([".github/workflows/audits.yml"], base, head).audits,
    ).every((v) => v.selected),
  );
  assert.ok(
    Object.values(select(["README.md"], base, head).audits).every(
      (v) => !v.selected,
    ),
  );
});

test("enumeration reads deleted paths and both rename endpoints from Git output", () => {
  const paths = ["Cargo.lock", "Cargo.toml", "docs/moved.md"];
  const replies = [
    { status: 0 },
    { status: 0 },
    { status: 0, stdout: `${paths.join("\0")}\0` },
  ];
  const calls = [];
  const result = changedPaths(base, head, (command, args) => {
    calls.push([command, ...args]);
    return replies[calls.length - 1];
  });
  assert.deepEqual(calls, [
    ["git", "cat-file", "-e", `${base}^{commit}`],
    ["git", "cat-file", "-e", `${head}^{commit}`],
    ["git", "diff", "--name-only", "--no-renames", "-z", base, head, "--"],
  ]);
  assert.deepEqual(result, paths);
  assert.equal(select(result, base, head).lanes.rust.selected, true);
});

test("desktop CSS selection narrows checks only for regular allowlisted modifications", () => {
  const css = [
    "desktop/src/App.css",
    "desktop/src/components/ClientView.css",
    "desktop/src/components/ErrorBoundary.css",
    "desktop/src/components/StateViewerModal.css",
    "desktop/src/components/intents/IntentTestingTab.css",
    "desktop/src/components/toast/Toast.css",
    "desktop/src/styles/overlay.css",
  ];
  const retained = ["style", "desktop-tests", "desktop-ipc-boundary"];
  const treeRecord = (path, mode) =>
    `${mode} blob ${"c".repeat(40)}\t${path}\0`;
  const selected = (paths, modes = {}) => {
    const selection = select(paths, base, head, (command, args) => {
      const ref = args[3];
      assert.equal(command, "git");
      assert.deepEqual(args.slice(0, 5), ["ls-tree", "-r", "-z", ref, "--"]);
      assert.ok(ref === base || ref === head);
      const records = args.slice(5).map((path) => {
        const mode = Object.hasOwn(modes[ref] ?? {}, path)
          ? modes[ref][path]
          : "100644";
        return mode ? treeRecord(path, mode) : "";
      });
      return { status: 0, stdout: records.join("") };
    });
    return CODE_JOBS.filter((job) => selection.lanes[job].selected);
  };

  for (const path of css) {
    assert.deepEqual(selected([path]), retained, path);
  }
  assert.deepEqual(selected([...css, "README.md"]), retained);

  for (const path of [
    "Cargo.lock",
    "crates/core/src/lib.rs",
    "desktop/src/new.css",
    "desktop/src/App.tsx",
    "desktop/package-lock.json",
    "rust-toolchain.toml",
    "scripts/a.mjs",
    ".github/workflows/ci.yml",
    "unknown",
    "docs/knowledge/f14-gauge-evidence.json",
  ]) {
    assert.deepEqual(selected([css[0], path]), CODE_JOBS, path);
  }

  const [first, second] = css;
  const renamed = "desktop/src/new-name.css";
  for (const [scenario, paths, modes] of [
    ["added", [first], { [base]: { [first]: null } }],
    ["deleted", [first], { [head]: { [first]: null } }],
    ["renamed out", [first, renamed], { [head]: { [first]: null } }],
    ["renamed in", [renamed, first], { [base]: { [first]: null } }],
    [
      "renamed within allowlist",
      [first, second],
      { [base]: { [second]: null }, [head]: { [first]: null } },
    ],
    ["symlink", [first], { [head]: { [first]: "120000" } }],
  ]) {
    assert.deepEqual(selected(paths, modes), CODE_JOBS, scenario);
  }
  for (const unavailable of [base, head]) {
    assert.throws(
      () =>
        select([first], base, head, (_command, args) =>
          args[3] === unavailable
            ? { status: 1 }
            : { status: 0, stdout: treeRecord(first, "100644") },
        ),
      /tree lookup failed/,
    );
  }
});

test("enumeration refuses unavailable, truncated, excessive or failed output", () => {
  assert.throws(() => changedPaths("", head));
  assert.throws(() => changedPaths("0".repeat(40), head));
  for (const unavailable of [base, head]) {
    assert.throws(
      () =>
        changedPaths(base, head, (_command, args) => ({
          status: args[2] === `${unavailable}^{commit}` ? 1 : 0,
        })),
      /Unavailable commit/,
    );
  }
  for (const diff of [
    { status: 1, stdout: "" },
    { status: 0, stdout: "README.md" },
    { status: 0, stdout: "" },
    { status: 0, stdout: "x\0".repeat(10001) },
    { status: 0, stdout: "../x\0" },
  ]) {
    assert.throws(() =>
      changedPaths(base, head, (_cmd, args) =>
        args[0] === "cat-file" ? { status: 0 } : diff,
      ),
    );
  }
});

test("Rio selects Go, voice contracts, Core fixtures and the Fallon lesson on main pushes and pull requests", () => {
  const file = ".github/workflows/kiki-rio.yml";
  const workflow = readFileSync(new URL(`../${file}`, import.meta.url), "utf8");
  const triggers = workflow.split("permissions:")[0];
  assert.match(triggers, /^ {2}push:\s+branches: \[main\]\s+paths:/m);
  assert.match(triggers, /^ {2}pull_request:\s+paths:/m);
  for (const event of ["push", "pull_request"]) {
    const block = triggers.split(`  ${event}:`)[1].split(/\n {2}\w/)[0];
    const paths = [...block.matchAll(/^ {6}- "(.+)"$/gm)].map((m) => m[1]);
    const selects = (path) =>
      paths.some((glob) => posix.matchesGlob(path, glob));
    const unrelated = "test-data/unrelated.json";
    for (const fixture of [
      "test-data/core-query-clock.json",
      "test-data/core-clock-replay.json",
      "test-data/core-relay-tools.json",
    ]) {
      // Additions, edits and deletions each expose just the fixture path.
      // Renames expose both endpoints; only the fixture should select Rio.
      for (const [change, changed] of [
        ["added", [fixture]],
        ["edited", [fixture]],
        ["deleted", [fixture]],
        ["renamed in", [unrelated, fixture]],
        ["renamed out", [fixture, unrelated]],
      ]) {
        assert.deepEqual(
          changed.filter(selects),
          [fixture],
          `${event}: ${change} ${fixture}`,
        );
      }
    }
    for (const path of [
      file,
      "kiki-rio/internal/voice/server.go",
      "contracts/rio-voice-v4.json",
      "contracts/rio-voice-v4.schema.json",
      "contracts/fixtures/rio-voice-v4.json",
      "contracts/rio-shared-conversation-voice-v4.schema.json",
      "contracts/rio-shared-conversation-v1.schema.json",
      "contracts/fixtures/rio-shared-conversation-v1.json",
      "docs/specs/radio-training-fallon-departure.md",
    ]) {
      assert.ok(selects(path), `${event}: ${path}`);
    }
    for (const path of [
      "README.md",
      unrelated,
      "docs/specs/radio-training.md",
      "contracts/unified-state.schema.json",
      "contracts/rio-voice-v3.json",
      "contracts/fixtures/rio-voice-v3.json",
    ]) {
      assert.ok(!selects(path), `${event}: ${path}`);
    }
  }
});

test("workflow wiring directly covers all obligations and isolates audits/advisories", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const docs = readFileSync(
    new URL("../.github/workflows/docs.yml", import.meta.url),
    "utf8",
  );
  const audits = readFileSync(
    new URL("../.github/workflows/audits.yml", import.meta.url),
    "utf8",
  );
  assert.doesNotMatch(ci, /paths-ignore|cargo audit|npm audit/);
  for (const job of CODE_JOBS)
    assert.match(ci.slice(ci.indexOf("  code-gate:")), new RegExp(job));
  assert.match(ci, /name: Code Gate/);
  const documentationGateJob = docs
    .split("\n  docs-gate:")[1]
    ?.split(/\n {2}[A-Za-z_][A-Za-z0-9_-]*:/)[0];
  assert.match(documentationGateJob ?? "", /^ {4}name: Documentation Gate$/m);
  assert.equal((docs.match(/continue-on-error: true/g) || []).length, 2);
  for (const surface of ["cargo", "root", "desktop"])
    assert.match(audits, new RegExp(`  audit-${surface}:`));
  assert.doesNotMatch(audits, /continue-on-error/);
  assert.doesNotMatch(audits, /--omit=dev/);
  assert.match(audits, /schedule:/);
  assert.match(audits, /workflow_dispatch:/);
  // Missing/mismatched fixture errors remain required consumer failures; no fallback
  // generation is added by this change. Current-run provenance expands in #385.
  assert.equal(codeGate(needsFor(["contracts/fixture.json"]), head), true);
  for (const consumer of ["typescript-tests", "contract-validation"]) {
    const needs = needsFor(["contracts/fixture.json"]);
    needs[consumer].result = "failure";
    assert.throws(() => codeGate(needs, head));
  }
});

test("ordinary native coverage stays required while heavy qualification is separate", () => {
  assert(!CODE_JOBS.includes("apple"));
  assert(CODE_JOBS.includes("rust"));
  for (const path of [
    "crates/kiki-desktop/ios/DeviceMedia.swift",
    "crates/kiki-runtime/src/lib.rs",
    "scripts/native-build.ts",
    "Cargo.toml",
    "Cargo.lock",
    "package-lock.json",
    "desktop/package-lock.json",
    "rust-toolchain.toml",
    "crates/kiki-desktop/build.rs",
    "contracts/unified-state.schema.json",
    "scripts/codegen/generate-enums.js",
    ".github/actions/setup-node/action.yml",
    ".github/workflows/apple-qualification.yml",
    "scripts/ci-lanes.json",
    ".lfs-assets-id",
    "unknown-input",
  ]) {
    assert.equal(
      select(["README.md", path], base, head).lanes.rust.selected,
      true,
    );
  }
  const docs = needsFor(["docs/ci/README.md"]);
  assert.equal(docs.style.result, "skipped");
  assert.equal(codeGate(docs, head), true);
  docs.style.result = "success";
  assert.throws(() => codeGate(docs, head), /style/);
  for (const version of [1, 2, 4]) {
    const selection = select(["Cargo.lock"], base, head);
    selection.version = version;
    assert.throws(() => validateSelection(selection), /version/);
  }
  const missing = select(["Cargo.lock"], base, head);
  delete missing.lanes.rust;
  assert.throws(() => validateSelection(missing));
});

const source = "c".repeat(40),
  merge = "d".repeat(40);
const repository = { full_name: "owner/kiki", default_branch: "main" };
function dispatchContext() {
  return {
    eventName: "workflow_dispatch",
    actor: "owner",
    owner: "owner",
    runAttempt: "1",
    repository: repository.full_name,
    sha: source,
    checkout: merge,
    ref: "refs/heads/topic",
    event: {
      repository,
      inputs: {
        base_sha: base,
        source_head: source,
        checkout_sha: merge,
        pull_request: "7",
      },
    },
  };
}
function contextProof(patch = {}) {
  return {
    parents: () => [base, source],
    ancestor: () => true,
    workflowsMatch: () => true,
    pullRequest: async () => ({
      state: "open",
      base: { sha: base, repo: repository },
      head: { sha: source, ref: "topic", repo: repository },
      merge_commit_sha: merge,
    }),
    ...patch,
  };
}

test("checkout context keeps dispatch, push and default-branch identities distinct", async () => {
  const dispatched = await workflowContext(dispatchContext(), contextProof());
  assert.equal(dispatched.sourceHead, source);
  assert.equal(dispatched.head, merge);
  const push = {
    eventName: "push",
    repository: repository.full_name,
    sha: head,
    checkout: head,
    ref: "refs/heads/main",
    event: { repository, before: base, after: head, ref: "refs/heads/main" },
  };
  assert.equal((await workflowContext(push, contextProof())).sourceHead, head);
  const main = dispatchContext();
  main.ref = "refs/heads/main";
  main.checkout = source;
  main.event.inputs = {
    ...main.event.inputs,
    checkout_sha: source,
    pull_request: "",
  };
  assert.equal((await workflowContext(main, contextProof())).head, source);
  assert.deepEqual(compareContexts(dispatched, { ...dispatched }), dispatched);
  for (const key of Object.keys(dispatched))
    assert.throws(() =>
      compareContexts(dispatched, { ...dispatched, [key]: "different" }),
    );
  assert.throws(() =>
    compareContexts(dispatched, { ...dispatched, extra: true }),
  );
});

for (const [name, mutate, proof] of [
  [
    "nonowner",
    (v) => {
      v.actor = "other";
    },
  ],
  [
    "rerun",
    (v) => {
      v.runAttempt = "2";
    },
  ],
  [
    "wrong source branch",
    (v) => {
      v.sha = head;
    },
  ],
  [
    "wrong checkout",
    (v) => {
      v.checkout = head;
    },
  ],
  [
    "wrong base",
    (v) => {
      v.event.inputs.base_sha = head;
    },
  ],
  [
    "wrong merge",
    (v) => {
      v.event.inputs.checkout_sha = head;
    },
  ],
  [
    "zero source",
    (v) => {
      v.event.inputs.source_head = "0".repeat(40);
    },
  ],
  [
    "wrong repo",
    (v) => {
      v.event.repository = { full_name: "other/repo" };
    },
  ],
  [
    "wrong PR ref",
    (v) => {
      v.ref = "refs/heads/main";
    },
  ],
  [
    "invalid PR number",
    (v) => {
      v.event.inputs.pull_request = "../7";
    },
  ],
  [
    "nondefault without PR",
    (v) => {
      v.event.inputs.pull_request = "";
      v.event.inputs.checkout_sha = source;
      v.checkout = source;
    },
  ],
  ["workflow drift", () => {}, { workflowsMatch: () => false }],
  ["wrong parents", () => {}, { parents: () => [source, base] }],
  ["not a merge", () => {}, { parents: () => [source] }],
  ["closed PR", () => {}, { pullRequest: async () => ({ state: "closed" }) }],
  [
    "missing PR",
    () => {},
    {
      pullRequest: async () => {
        throw new Error("missing");
      },
    },
  ],
  [
    "unavailable metadata",
    () => {},
    {
      pullRequest: async () => {
        throw new Error("lookup failed");
      },
    },
  ],
]) {
  test(`dispatch context rejects ${name} before native allocation`, async () => {
    const value = dispatchContext();
    mutate(value);
    await assert.rejects(workflowContext(value, contextProof(proof)));
  });
}

test("PR selection and Code Gate use the same tested merge revision", async () => {
  const pr = {
    eventName: "pull_request",
    repository: repository.full_name,
    sha: merge,
    checkout: merge,
    ref: "refs/pull/7/merge",
    event: {
      repository,
      number: 7,
      pull_request: { base: { sha: base }, head: { sha: source } },
    },
  };
  const proof = contextProof({
    parents: (revision) => {
      assert.equal(revision, merge);
      return [base, source];
    },
  });
  const selectedContext = await workflowContext(pr, proof);
  assert.deepEqual(selectedContext, {
    event: "pull_request",
    repository: repository.full_name,
    base,
    head: merge,
    sourceHead: source,
    pullRequest: "7",
    ref: pr.ref,
  });
  await assert.rejects(
    workflowContext({ ...pr, checkout: source }, proof),
    /Actual checkout differs/,
  );
  await assert.rejects(
    workflowContext(pr, contextProof({ parents: () => [head, source] })),
    /Test merge parents differ/,
  );

  const selection = select(
    ["Cargo.lock"],
    selectedContext.base,
    selectedContext.head,
  );
  const actualContext = await workflowContext(pr, proof);
  const tested = compareContexts(selectedContext, actualContext);
  const needs = {
    select: {
      result: "success",
      outputs: { selection: JSON.stringify(selection) },
    },
    ...Object.fromEntries(CODE_JOBS.map((job) => [job, { result: "success" }])),
  };
  assert.equal(codeGate(needs, tested.head), true);
  assert.throws(() => codeGate(needs, source), /head differs/);
  assert.throws(
    () =>
      compareContexts({ ...selectedContext, sourceHead: merge }, actualContext),
    /Checkout context differs: sourceHead/,
  );
});

test("manual platforms cannot be selected or invoked by ordinary CI", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  assert.doesNotMatch(
    ci,
    /apple-qualification|windows-qualification|^ {2}(apple|e2e):/m,
  );
  const gateNeeds = /code-gate:[\s\S]*?needs: \[([^\]]+)\]/
    .exec(ci)[1]
    .split(",")
    .map((value) => value.trim());
  assert.deepEqual(gateNeeds, ["select", ...CODE_JOBS]);
  assert.equal(CODE_JOBS.length, 9);
  assert.match(
    ci,
    /cargo test --timings --locked --workspace --exclude kiki-api --exclude kiki-dcs --exclude kiki-test-util --exclude kiki-core --verbose/,
  );
  const beforeCheckout = ci
    .split("  rust:\n")[1]
    .split("uses: actions/checkout@")[0];
  assert.match(
    beforeCheckout,
    /Get-ChildItem -LiteralPath \$env:GITHUB_WORKSPACE -Force -ErrorAction Stop \| Where-Object Name -eq '\.kiki-dev'/,
  );
  const route = ci.split("  rust:\n")[1].split("    timeout-minutes:")[0];
  for (const condition of [
    "github.event.repository.private",
    "github.repository == 'ryumiel/kiki'",
    "vars.KIKI_WINDOWS_HOSTED_ONLY != 'true'",
    "github.event_name == 'push' && github.ref == 'refs/heads/main'",
    "github.event_name == 'pull_request' &&",
    "github.event.pull_request.head.repo.full_name == github.repository",
    '\'["self-hosted","Windows","X64","kiki-torrentnano"]\' || \'["windows-2022"]\'',
  ])
    assert.ok(route.includes(condition), condition);
  assert.doesNotMatch(
    route,
    /KIKI_WINDOWS_REVIEWED_PAIR|pull_request\.base\.ref/,
  );
  for (const platform of ["apple", "windows"]) {
    const workflow = readFileSync(
      new URL(
        `../.github/workflows/${platform}-qualification.yml`,
        import.meta.url,
      ),
      "utf8",
    );
    assert.match(workflow, /^ {2}workflow_dispatch:/m);
    assert.doesNotMatch(
      workflow,
      /^ {2}(push|pull_request|schedule|workflow_run|pull_request_target):/m,
    );
    assertWorkerAuthorization(workflow, platform);
    assert.doesNotMatch(workflow, /continue-on-error/);
  }
  const windows = readFileSync(
    new URL("../.github/workflows/windows-qualification.yml", import.meta.url),
    "utf8",
  );
  assert.match(windows, /node scripts\/windows-hosted-controls.mjs/);
  assert.match(windows, /submodules: recursive/);
  assert.doesNotMatch(windows, /needs:.*rust/);
});

test("fixture consumers imply the independent serialization producer and its result fails closed", () => {
  const selection = select(["Cargo.lock"], base, head);
  assert.equal(selection.version, 3);
  assert.equal(selection.lanes["unified-state-fixture"].selected, true);
  selection.lanes["unified-state-fixture"].selected = false;
  assert.throws(
    () => validateSelection(selection),
    /require the serialization producer/,
  );
  const docs = select(["README.md"], base, head);
  assert.equal(docs.lanes["unified-state-fixture"].selected, false);
  for (const result of ["failure", "cancelled", "skipped", undefined]) {
    const needs = needsFor(["Cargo.lock"]);
    needs["unified-state-fixture"] = { result };
    assert.throws(() => codeGate(needs, head), /unified-state-fixture/);
  }
  assert.throws(() =>
    validateSelection({ ...select(["Cargo.lock"], base, head), version: 2 }),
  );
});

test("fixture custody and peer prebuild are independent of Windows and precede consumers", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const section = (name) =>
    ci.split(`\n  ${name}:`)[1].split(/\n {2}[a-z][a-z-]*:/)[0];
  const producer = section("unified-state-fixture");
  assert.match(producer, /needs: \[select, hydrate-lfs\]/);
  const hydration = producer.indexOf(
    "uses: ./.github/actions/restore-lfs-cache",
  );
  assert(hydration > producer.indexOf("uses: actions/checkout@"));
  assert(hydration < producer.indexOf("unified-state-artifact.cjs produce"));
  const regression = producer.indexOf(
    "node --test scripts/unified-state-fixture-workflow.test.mjs",
  );
  assert(regression > hydration);
  assert(regression < producer.indexOf("unified-state-artifact.cjs produce"));
  assert.match(producer, /unified-state-artifact.cjs produce/);
  assert.match(producer, /unified-state-artifact.cjs verify/);
  assert.match(producer, /if-no-files-found: error/);
  assert.doesNotMatch(section("rust"), /name: Upload unified-state fixture/);
  for (const name of ["typescript-tests", "contract-validation"]) {
    const consumer = section(name);
    assert.match(
      consumer,
      /needs: \[select, hydrate-lfs, unified-state-fixture\]/,
    );
    assert.match(
      consumer,
      /artifact-ids: \$\{\{ needs.unified-state-fixture.outputs.artifact_id \}\}/,
    );
    assert.match(
      consumer,
      /test "\$FIXTURE_ARTIFACT_NAME" = "\$EXPECTED_FIXTURE_ARTIFACT_NAME"/,
    );
    assert.match(consumer, /KIKI_FIXTURE_EXPECTED_CHECKOUT:/);
    assert.match(consumer, /unified-state-artifact.cjs verify/);
  }
  const typescript = section("typescript-tests");
  assert.doesNotMatch(typescript, /working-directory: rio/);
  assert.match(typescript, /run: npm run test:shared-fixtures\n/);
  assert.match(typescript, /KIKI_UNIFIED_STATE_FIXTURE_MODE: artifact/);
  assert.match(typescript, /KIKI_RIO_E2E_PEER_MANIFEST:/);
  assert(
    typescript.indexOf("prepare-core-peer.cjs") <
      typescript.indexOf("run: npm run test:shared-fixtures"),
  );
  const local = readFileSync(
    new URL("./validate-local.mjs", import.meta.url),
    "utf8",
  );
  assert.match(local, /npm\("run", "test:shared-fixtures"\)/);
  assert.match(section("code-gate"), /needs: \[[^\]]*unified-state-fixture/);
  assert.doesNotMatch(
    ci,
    /^ {2}linux-portable:/m,
    "Unqualified collector must not become a passing ordinary lane",
  );
});

test("unrequested heavy qualification is outside ordinary Code Gate", () => {
  assert(!CODE_JOBS.includes("apple"));
  assert(!CODE_JOBS.includes("e2e"));
  const needs = needsFor(["Cargo.lock"]);
  assert(
    !Object.hasOwn(JSON.parse(needs.select.outputs.selection).lanes, "apple"),
  );
  for (const result of ["skipped", "failure", "cancelled", undefined]) {
    needs.apple = { result };
    needs.e2e = { result };
    assert.equal(codeGate(needs, head), true);
  }
});

test("heavy manual/call entrypoints cannot be activated by ordinary CI", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  assert.doesNotMatch(
    ci,
    /workflow_dispatch:|apple-qualification|windows-qualification| {2}e2e:/,
  );
  for (const platform of ["apple", "windows"]) {
    const workflow = readFileSync(
      new URL(
        `../.github/workflows/${platform}-qualification.yml`,
        import.meta.url,
      ),
      "utf8",
    );
    assert.match(workflow, /^ {2}workflow_dispatch:/m);
    assert.match(workflow, /^ {2}workflow_call:/m);
    assert.doesNotMatch(
      workflow,
      /^ {2}(pull_request|push|schedule|workflow_run|pull_request_target):/m,
    );
    assertWorkerAuthorization(workflow, platform);
    assert.match(
      workflow,
      new RegExp(`platform-qualification.mjs authorize ${platform}`),
    );
    assert.match(workflow, /if-no-files-found: error/);
    assert.doesNotMatch(workflow, /continue-on-error/);
  }
  const windows = readFileSync(
    new URL("../.github/workflows/windows-qualification.yml", import.meta.url),
    "utf8",
  );
  assert.doesNotMatch(
    windows,
    /cargo install tauri-cli|self-hosted|clean: false/,
  );
  assert.match(windows, /runs-on: windows-2022/);
  assert.match(windows, /uses: \.\/.github\/actions\/setup-windows-native/);
  const rc = readFileSync(
    new URL("../.github/workflows/release-qualification.yml", import.meta.url),
    "utf8",
  );
  assert.match(rc, /needs: \[authorize, apple, windows, linux\]/);
  assert.match(rc, /platform-qualification.mjs gate qualification/);
  assert.doesNotMatch(rc, /^ {2}(push|pull_request|schedule):/m);
});

test("required contract lane runs coverage ownership and negative guard regressions", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const contract = ci
    .split("\n  contract-validation:")[1]
    .split(/\n {2}[a-z][a-z-]*:/)[0];
  assert.match(
    contract,
    /name: Prepare locked dependencies for the offline Linux feature check\n {8}working-directory: \.\n {8}run: cargo fetch --locked\n\n {6}- name: Validate active platform coverage policy/,
  );
  assert.match(
    contract,
    /name: Validate active platform coverage policy\n {8}working-directory: \.\n {8}run: \|\n {10}node scripts\/ci-coverage\.mjs policy\n {10}node --test scripts\/ci-coverage\.test\.mjs/,
  );
  assert(CODE_JOBS.includes("contract-validation"));
  const needs = needsFor(["scripts/ci-coverage.mjs"]);
  needs["contract-validation"].result = "failure";
  assert.throws(() => codeGate(needs, head), /contract-validation/);
});

test("hydration is selected exactly for real LFS consumers, not asset-free checks", () => {
  const empty = select(["README.md"], base, head);
  for (const consumer of [
    "rust",
    "unified-state-fixture",
    "typescript-tests",
    "contract-validation",
  ]) {
    const value = structuredClone(empty);
    value.lanes[consumer].selected = true;
    if (["typescript-tests", "contract-validation"].includes(consumer))
      value.lanes["unified-state-fixture"].selected = true;
    assert.throws(() => validateSelection(value), /Hydration selection/);
    value.lanes["hydrate-lfs"].selected = true;
    assert.doesNotThrow(() => validateSelection(value));
  }
  for (const job of ["style", "desktop-tests", "desktop-ipc-boundary"]) {
    const value = structuredClone(empty);
    value.lanes[job].selected = true;
    assert.doesNotThrow(() => validateSelection(value));
    value.lanes["hydrate-lfs"].selected = true;
    assert.throws(() => validateSelection(value), /Hydration selection/);
  }
});

test("browser harness qualification is manual while real scenarios stay routine", () => {
  const workflow = readFileSync(
    new URL("../.github/workflows/desktop-browser.yml", import.meta.url),
    "utf8",
  );
  const [routine, qualification] = workflow.split(
    "      - name: Qualify failure propagation and owned endpoint lifecycle\n",
  );
  assert.match(routine, / {2}workflow_dispatch:/);
  assert.match(routine, / {4}continue-on-error: true/);
  assert.match(routine, /run: node scripts\/check-desktop-e2e-inventory.mjs/);
  assert.match(routine, /playwright install --with-deps --no-shell chromium /);
  const config = readFileSync(
    new URL("../desktop/e2e/browser.config.ts", import.meta.url),
    "utf8",
  );
  assert.match(config, /^\s*channel: "chromium",/m);
  assert.match(routine, / {8}shell: bash/);
  assert.match(
    routine,
    /npm --prefix desktop run test:e2e:browser 2>&1 \| tee desktop\/test-results\/browser-run.log/,
  );
  assert.doesNotMatch(routine, /\bif:|--repeat-each/);
  assert.match(
    qualification,
    /^ {8}if: \$\{\{ success\(\) && github.event_name == 'workflow_dispatch' \}\}\n {8}run: node scripts\/qualify-desktop-browser.mjs/m,
  );
  assert.match(qualification, / {8}if: always\(\)/);
});

test("macOS preparation checks desktop types once through the production build", () => {
  const { scripts } = JSON.parse(
    readFileSync(new URL("../package.json", import.meta.url), "utf8"),
  );
  assert.match(scripts["typecheck:desktop"], /\btsc --noEmit\b/);
  const preparation = scripts["validate:macos-preparation"];
  assert.deepEqual(
    preparation
      .split(" && ")
      .filter((step) =>
        /--prefix desktop|typecheck:desktop|\btsc\b/.test(step),
      ),
    ["npm --prefix desktop test", "npm --prefix desktop run build"],
  );
});

test("desktop build owns type checking and failures block Code Gate", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const desktop = ci
    .split("  desktop-tests:\n")[1]
    .split("  contract-validation:\n")[0];
  assert.match(desktop, /name: Run tests\n\s+run: npm test\n/);
  assert.match(
    desktop,
    /name: Install dependencies\n\s+id: desktop-dependencies\n\s+run: npm ci/,
  );
  assert.match(
    desktop,
    /name: Build frontend\n\s+if: \$\{\{ !cancelled\(\) && steps.desktop-dependencies.outcome == 'success' \}\}\n\s+run: npm run build\n/,
  );
  assert.doesNotMatch(desktop, /run:.*\btsc\b|continue-on-error/);
  const local = readFileSync(
    new URL("./validate-local.mjs", import.meta.url),
    "utf8",
  );
  assert.match(local, /npm\("--prefix", "desktop", "test"\)/);
  assert.match(
    local,
    /\["desktop-build", buildDesktop\][\s\S]*"cargo-clippy"[\s\S]*"cargo-workspace-test"/,
  );
  const localBundle = readFileSync(
    new URL("./build-desktop-validation.mjs", import.meta.url),
    "utf8",
  );
  assert.match(
    localBundle,
    /\[npm, "run", "build", "--", "--outDir", staged\]/,
  );
  assert.doesNotMatch(local, /typecheck:desktop|build:bundle/);
  const { scripts } = JSON.parse(
    readFileSync(new URL("../desktop/package.json", import.meta.url), "utf8"),
  );
  assert.equal(scripts.build, "tsc && vite build");
  const needs = needsFor(["desktop/src/App.tsx"]);
  assert.equal(codeGate(needs, head), true);
  needs["desktop-tests"].result = "failure";
  assert.throws(() => codeGate(needs, head), /desktop-tests: required success/);
});

test("ordinary Rust migration preserves full local Windows validation", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const linux = ci.split("  linux-rust:\n")[1].split("  rust:\n")[0];
  assert.match(linux, /runs-on: ubuntu-latest/);
  assert.match(
    linux,
    /cargo test --timings --locked -p kiki-api -p kiki-dcs -p kiki-test-util -p kiki-core --verbose --message-format=json/,
  );
  assert.doesNotMatch(linux, /--no-default-features|--lib\b/);
  assert.match(
    linux,
    /node scripts\/ci-coverage.mjs ordinary-linux target\/ci\/linux-rust.log/,
  );
  const windows = ci
    .split("  rust:\n")[1]
    .split("  unified-state-fixture:\n")[0];
  assert.match(
    windows,
    /^ {8}run: cargo test --timings --locked -p kiki-core --verbose$/m,
  );
  assert.doesNotMatch(
    windows,
    /ordinary-windows-core|windows-core-(?:paths|token)\.log|--lib paths::|--lib ipc_token::/,
  );
  const scripts = JSON.parse(
    readFileSync(new URL("../package.json", import.meta.url), "utf8"),
  ).scripts;
  assert.equal(scripts["validate:local"], "node scripts/validate-local.mjs");
  const local = readFileSync(
    new URL("./validate-local.mjs", import.meta.url),
    "utf8",
  );
  assert.match(local, /\["cargo", "test", "--locked", "--workspace"\]/);
  assert.match(
    local,
    /"clippy",\s*"--locked",\s*"--workspace",\s*"--all-targets",\s*"--",\s*"-D",\s*"warnings"/,
  );
  assert.equal(
    scripts["lint:rust"],
    "cargo clippy --locked --workspace --all-targets -- -D warnings",
  );
  assert.doesNotMatch(local, /--exclude/);
});

test("ordinary Windows and Linux Rust jobs scope line tables and proc-macro caching", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  for (const id of ["linux-rust", "rust"]) {
    const job = ci.split(`\n  ${id}:\n`)[1].split(/\n {2}[a-z][a-z-]*:\n/)[0];
    const beforeSetup = job.split("    steps:\n")[0];
    assert.match(beforeSetup, / {6}SCCACHE_MAX_FRAME_LENGTH: '134217728'/, id);
  }
  const jobs = [
    "rust",
    "linux-rust",
    "unified-state-fixture",
    "typescript-tests",
  ];
  for (const [key, value] of Object.entries({
    CARGO_PROFILE_DEV_DEBUG: "line-tables-only",
    CARGO_PROFILE_TEST_DEBUG: "line-tables-only",
    SCCACHE_CACHE_PROC_MACROS: "'1'",
  })) {
    for (const id of jobs) {
      const job = ci.split(`\n  ${id}:\n`)[1].split("    steps:\n")[0];
      assert.ok(job.includes(`      ${key}: ${value}\n`), id);
    }
    assert.equal(ci.split(`${key}:`).length - 1, jobs.length);
  }
  for (const path of [
    ".github/actions/setup-windows-native/action.yml",
    ".github/actions/setup-rust-cache/action.yml",
    ".github/workflows/audits.yml",
    ".github/workflows/windows-qualification.yml",
  ]) {
    assert.doesNotMatch(
      readFileSync(new URL(`../${path}`, import.meta.url), "utf8"),
      /CARGO_PROFILE_(?:DEV|TEST)_DEBUG|SCCACHE_CACHE_PROC_MACROS/,
    );
  }
  assert.equal(ci.split("SCCACHE_MAX_FRAME_LENGTH:").length - 1, 2);
  const cargo = readFileSync(new URL("../Cargo.toml", import.meta.url), "utf8");
  assert.match(cargo, /\[profile\.dev\]\s+debug = 1\s+opt-level = 0/);
  assert.doesNotMatch(cargo, /\[profile\.test\]/);
  const linux = ci.split("\n  linux-rust:\n")[1].split("\n  rust:\n")[0];
  assert.doesNotMatch(linux, /CARGO_TARGET_DIR|--target-dir/);
});

test("ordinary OpenXR smoke keeps the per-binary witness and diagnostics", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const smoke = ci
    .split("      - name: OpenXR shared-memory smoke test\n")[1]
    .split("      - name: Upload OpenXR smoke logs\n")[0];
  assert.match(smoke, /& \.\/scripts\/run-openxr-smoke.ps1\n/);
  assert.match(
    smoke,
    /powershell.exe -NoProfile -NonInteractive -File scripts\/openxr-smoke.windows.test.ps1 -BinaryOnly\n/,
  );
  assert.match(smoke, /if \(\$LASTEXITCODE -ne 0\) \{ throw/);
  assert.doesNotMatch(smoke, /\n {8}if:/);
  const upload = ci
    .split("      - name: Upload OpenXR smoke logs\n")[1]
    .split(/\n {6}- /)[0];
  assert.match(upload, /if: always\(\)/);
  assert.match(upload, /logs\/openxr-qualification-\*\//);
});

test("only Windows Checks install just the binding and IPC tools", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const root = JSON.parse(
    readFileSync(new URL("../package.json", import.meta.url), "utf8"),
  );
  assert.deepEqual(Object.keys(root.dependencies).sort(), [
    "@biomejs/biome",
    "ws",
  ]);
  const windows = ci.split("\n  rust:\n")[1].split(/\n  [\w-]+:\n/)[0];
  assert.match(windows, /^ +run: npm ci --omit=dev$/m);
  assert.doesNotMatch(ci.replace(windows, ""), /--omit=dev/);
});

test("Windows Rust builds and native checks agree on the shared output", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const windows = ci
    .split("\n  rust:\n")[1]
    .split("\n  unified-state-fixture:\n")[0];
  const steps = windows.split(/\n {6}- /);
  const cargoSteps = steps.filter((step) =>
    /(?:run: |\n {10})cargo (?:clippy|test|build)\b/.test(step),
  );
  assert.equal(cargoSteps.length, 5);
  for (const step of cargoSteps)
    assert.match(step, /CARGO_TARGET_DIR: target\/shared\n/);
  const desktopLink = steps.findIndex((step) =>
    step.startsWith("name: Link standalone Desktop products\n"),
  );
  assert.ok(desktopLink >= 0);
  assert.match(
    steps[desktopLink],
    /run: cargo build --timings --locked -p kiki-desktop --bins\n/,
  );
  const roles = steps[desktopLink + 1];
  assert.match(roles, /^name: Check Desktop binary roles\n/);
  assert.match(
    roles,
    /run: \.\/scripts\/check-desktop-binary-roles\.ps1 -BinaryDirectory "target\/shared\/debug"\n/,
  );
  const drift = steps[desktopLink + 2];
  assert.match(drift, /^name: Check ts-rs binding drift\n/);
  assert.match(drift, /CARGO_TARGET_DIR: target\/shared\n/);
  assert.match(drift, /run: npm run validate:tsrs\n/);
  assert.match(
    windows,
    /run: \.\/scripts\/run-ipc-smoke\.ps1 -BinaryPath "target\/shared\/debug\/kiki-headless\.exe"/,
  );
  assert.doesNotMatch(windows, /target\/(?:dev|clippy)\b/);
});
