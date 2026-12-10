import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { isAbsolute, join } from "node:path";
import test from "node:test";

const accepted = "refs/heads/main";
const tracking = "refs/remotes/origin/main";
const memory = "preference.md";
const workerEmail = "worker@example.invalid";
const lettaCli = process.env.KIKI_LETTA_CLI;

function isolatedGitEnvironment(cwd) {
  // A Git hook or shell may set repository paths, config, or an index.
  const environment = Object.fromEntries(
    Object.entries(process.env).filter(([name]) => !/^GIT_/i.test(name)),
  );
  return {
    ...environment,
    LC_ALL: "C",
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: join(cwd, ".fixture-no-global-config"),
  };
}

function git(cwd, args, { input, env, allowFailure = false } = {}) {
  const result = spawnSync("git", args, {
    cwd,
    input,
    encoding: "utf8",
    env: { ...isolatedGitEnvironment(cwd), ...env },
  });
  if (!allowFailure || result.status === null) {
    assert.equal(result.status, 0, result.error?.message ?? result.stderr);
  }
  return result;
}

function output(cwd, args, options) {
  return git(cwd, args, options).stdout.trim();
}

function markdown(value) {
  return (
    "---\nname: preference\ndescription: Synthetic reading preference\n---\n\n" +
    value +
    "\n"
  );
}

function commit(cwd, file, contents, message) {
  writeFileSync(join(cwd, file), contents);
  git(cwd, ["add", file]);
  git(cwd, ["commit", "-m", message]);
  return output(cwd, ["rev-parse", "HEAD"]);
}

function clone(root, origin, name, email) {
  git(root, ["clone", "--quiet", "--no-local", origin, name]);
  const cwd = join(root, name);
  git(cwd, ["config", "user.name", name]);
  git(cwd, ["config", "user.email", email]);
  return cwd;
}

function refresh(cwd) {
  git(cwd, ["fetch", "origin"]);
  return output(cwd, ["rev-parse", tracking]);
}

function version(cwd, revision, file = memory) {
  return output(cwd, ["show", `${revision}:${file}`]);
}

// This fixture worker can propose replacement text for one Markdown file.
// Its caller supplies an authorized source event and the revision it observed.
function publish(cwd, candidate, { racingCheckout, loseAck = false } = {}) {
  assert.match(candidate.id, /^[a-z0-9-]+$/);
  assert.ok(candidate.source, "candidate source is required");
  assert.equal(candidate.path, memory);
  const fingerprint = createHash("sha256")
    .update(
      JSON.stringify([
        candidate.base,
        candidate.path,
        candidate.source,
        candidate.body,
      ]),
    )
    .digest("hex");
  const receipt = `${candidate.id} ${fingerprint}`;
  const head = refresh(cwd);
  const history = output(cwd, [
    "log",
    "--format=%H %(trailers:key=Memory-Candidate,valueonly,separator=%x2C)",
    head,
  ]).split("\n");
  const matching = history.filter(
    (line) => line.split(" ")[1] === candidate.id,
  );
  assert.ok(matching.length <= 1, "duplicate candidate ID in accepted history");
  if (matching.length === 1) {
    const [revision, ...recorded] = matching[0].split(" ");
    assert.equal(
      recorded.join(" "),
      receipt,
      "candidate ID reused with different input",
    );
    return { status: "published", revision };
  }
  if (head !== candidate.base) return { status: "stale", head };

  // A private index leaves the worker's checkout and normal index untouched.
  const env = { GIT_INDEX_FILE: join(cwd, ".git", "candidate-index") };
  git(cwd, ["read-tree", head], { env });
  const blob = output(cwd, ["hash-object", "-w", "--stdin"], {
    input: candidate.body,
  });
  git(cwd, ["update-index", "--cacheinfo", "100644", blob, candidate.path], {
    env,
  });
  const tree = output(cwd, ["write-tree"], { env });
  const revision = output(cwd, [
    "commit-tree",
    tree,
    "-p",
    head,
    "-m",
    `Apply synthetic memory edit\n\nMemory-Candidate: ${receipt}`,
  ]);
  const pushed = git(
    cwd,
    [
      "push",
      `--force-with-lease=${accepted}:${head}`,
      "origin",
      `${revision}:${accepted}`,
    ],
    {
      allowFailure: true,
      env: {
        KIKI_MEMORY_RACING_CHECKOUT: racingCheckout ?? "",
        KIKI_MEMORY_RACING_BASE: head,
      },
    },
  );
  // Once a push was attempted, both errors and a missing response require a
  // fresh read of accepted history before settling or retrying.
  if (pushed.status !== 0)
    return { status: "unknown", diagnostic: pushed.stderr };
  if (loseAck) return { status: "unknown" };
  return { status: "published", revision };
}

function configureOrigin(root, origin) {
  git(root, [
    "init",
    "--bare",
    "--initial-branch=main",
    "--object-format=sha1",
    origin,
  ]);
  git(origin, ["config", "receive.denyNonFastForwards", "true"]);
  git(origin, ["config", "receive.denyDeletes", "true"]);
  // The fixture owns this local remote. This models a scoped receive identity
  // via commit metadata; a production remote must authenticate the publisher.
  writeFileSync(
    join(origin, "hooks", "pre-receive"),
    [
      "#!/bin/sh",
      "set -eu",
      "while read -r old new ref; do",
      '  test "$ref" = refs/heads/main || exit 1',
      '  for sha in $(git rev-list "$new" --not --all); do',
      '    if test "$(git show -s --format=%ae "$sha")" = ' +
        workerEmail +
        "; then",
      '      test "$(git diff-tree --no-commit-id --name-only -r "$sha")" = ' +
        memory +
        " || exit 1",
      "    fi",
      "  done",
      "done",
      "",
    ].join("\n"),
    { mode: 0o755 },
  );
}

function startLetta(root, origin, human, initial) {
  assert.ok(isAbsolute(lettaCli), "KIKI_LETTA_CLI must be an absolute path");
  const backend = join(root, "letta-backend");
  const run = (...args) =>
    execFileSync(process.execPath, [lettaCli, ...args], {
      cwd: root,
      encoding: "utf8",
      timeout: 30_000,
      env: {
        ...isolatedGitEnvironment(root),
        LETTA_LOCAL_BACKEND_DIR: backend,
        LETTA_CONFIG_DIR: join(root, "letta-config"),
        LETTA_DISABLE_MODS: "1",
      },
    });
  assert.match(run("--version"), /^0\.34\.98\b/);
  const agent = JSON.parse(
    run(
      "--backend",
      "local",
      "agents",
      "create",
      "--name",
      "external-memory-fixture",
      "--personality",
      "blank",
      "--model",
      "openai/gpt-4.1-mini",
    ),
  );
  const memfs = join(backend, "memfs", agent.id, "memory");
  git(memfs, ["config", "letta.memoryRepository.url", origin]);
  git(memfs, ["remote", "add", "external", origin]);
  // Seed the same accepted bytes through an explicit one-time import.
  const imported = commit(
    memfs,
    memory,
    `${version(human, initial, memory)}\n`,
    `Import ${initial}`,
  );
  const exportSnapshot = (name) => {
    const projection = join(root, name);
    run(
      "--backend",
      "local",
      "memory",
      "export",
      "--agent",
      agent.id,
      "--out",
      projection,
    );
    return readFileSync(join(projection, memory), "utf8").trim();
  };
  assert.equal(exportSnapshot("initial-export"), version(human, initial));
  function assertStale(name, acceptedContents) {
    const pull = JSON.parse(
      run("--backend", "local", "memory", "pull", "--agent", agent.id),
    );
    assert.equal(pull.updated, false);
    assert.match(pull.summary, /stored locally/);
    assert.equal(output(memfs, ["rev-parse", "HEAD"]), imported);
    const exported = exportSnapshot(name);
    assert.equal(exported, version(human, initial));
    assert.notEqual(exported, acceptedContents);
    return pull.summary;
  }
  return { imported, assertStale };
}

test("external Markdown memory reconciliation", (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-external-memory-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const origin = join(root, "accepted.git");
  configureOrigin(root, origin);
  const human = clone(root, origin, "human", "human@example.invalid");
  const initial = commit(
    human,
    memory,
    markdown("Use large print."),
    "Seed preferences",
  );
  git(human, ["push", "-u", "origin", `HEAD:${accepted}`]);
  const worker = clone(root, origin, "worker", workerEmail);
  const letta = lettaCli ? startLetta(root, origin, human, initial) : undefined;
  const propose = (id, base, value, source = id) => ({
    id,
    base,
    path: memory,
    body: markdown(value),
    source,
  });

  const humanEdit = commit(
    human,
    memory,
    markdown("Use large print and dark mode."),
    "Add dark mode",
  );
  git(human, ["push"]);
  assert.equal(refresh(worker), humanEdit);
  assert.match(version(worker, humanEdit), /large print and dark mode/);
  assert.equal(version(worker, initial), markdown("Use large print.").trim());

  if (letta) {
    const result = letta.assertStale(
      "after-human-edit",
      version(human, humanEdit),
    );
    t.diagnostic(`Letta local MemFS pull after direct edit: ${result}`);
  }

  const correction = propose(
    "user-correction",
    humanEdit,
    "Use medium print and dark mode.",
    "user-message-3",
  );
  const competing = propose(
    "same-base",
    humanEdit,
    "Use small print and dark mode.",
  );
  const lost = publish(worker, correction, { loseAck: true });
  assert.deepEqual(lost, { status: "unknown" });
  const acceptedCorrection = refresh(human);
  assert.equal(
    output(human, ["rev-parse", `${acceptedCorrection}^`]),
    humanEdit,
  );
  assert.equal(version(human, acceptedCorrection), correction.body.trim());
  letta?.assertStale("after-correction", version(human, acceptedCorrection));

  // Reconnect with an empty process-level receipt cache and a fresh clone.
  const recovered = clone(root, origin, "reconnected-worker", workerEmail);
  assert.deepEqual(publish(recovered, correction), {
    status: "published",
    revision: acceptedCorrection,
  });
  assert.throws(
    () => publish(recovered, { ...correction, source: "other" }),
    /ID reused/,
  );
  assert.equal(refresh(recovered), acceptedCorrection);
  assert.deepEqual(publish(recovered, competing), {
    status: "stale",
    head: acceptedCorrection,
  });
  assert.equal(
    output(recovered, [
      "rev-list",
      "--count",
      `${humanEdit}..${acceptedCorrection}`,
    ]),
    "1",
  );

  git(human, ["merge", "--ff-only", tracking]);
  const afterCorrection = propose(
    "before-push",
    acceptedCorrection,
    "Use medium print and light mode.",
  );
  const concurrentEdit = commit(
    human,
    memory,
    markdown("Use medium print, dark mode, and wide spacing."),
    "Direct edit during publish",
  );
  // Git supplies the advertised remote ref to pre-push before sending the
  // update. Publish the human commit in that window and let the receiver reject
  // the worker's now-stale expected revision.
  writeFileSync(
    join(recovered, ".git", "hooks", "pre-push"),
    [
      "#!/bin/sh",
      "set -eu",
      'test -n "$KIKI_MEMORY_RACING_CHECKOUT" || exit 0',
      "read -r local_ref local_oid remote_ref remote_oid",
      'test "$remote_ref" = refs/heads/main',
      'test "$remote_oid" = "$KIKI_MEMORY_RACING_BASE"',
      'git -C "$KIKI_MEMORY_RACING_CHECKOUT" push --quiet',
      "",
    ].join("\n"),
    { mode: 0o755 },
  );
  const raced = publish(recovered, afterCorrection, { racingCheckout: human });
  assert.equal(raced.status, "unknown");
  assert.match(
    raced.diagnostic,
    /\[remote rejected\].*\(failed to update ref\)/,
  );
  assert.ok(
    raced.diagnostic.includes(
      `is at ${concurrentEdit} but expected ${acceptedCorrection}`,
    ),
  );
  assert.deepEqual(publish(recovered, afterCorrection), {
    status: "stale",
    head: concurrentEdit,
  });
  assert.match(
    version(recovered, concurrentEdit),
    /dark mode, and wide spacing/,
  );

  const forbidden = clone(root, origin, "scope-probe", workerEmail);
  commit(forbidden, "unrelated.md", "# Unrelated\n", "Probe receive scope");
  const denied = git(forbidden, ["push"], { allowFailure: true });
  assert.notEqual(denied.status, 0);
  assert.match(denied.stderr, /pre-receive hook declined/);
  assert.equal(refresh(recovered), concurrentEdit);

  git(recovered, [
    "remote",
    "set-url",
    "origin",
    join(root, "unavailable.git"),
  ]);
  assert.throws(() => publish(recovered, afterCorrection));
  assert.equal(
    version(recovered, concurrentEdit),
    version(human, concurrentEdit),
  );
  git(recovered, ["remote", "set-url", "origin", origin]);
  assert.equal(refresh(recovered), concurrentEdit);
  assert.deepEqual(publish(recovered, correction), {
    status: "published",
    revision: acceptedCorrection,
  });
  letta?.assertStale("after-reconnect", version(human, concurrentEdit));
  t.diagnostic(
    JSON.stringify({
      initial,
      humanEdit,
      correction: { id: correction.id, revision: acceptedCorrection },
      stale: [competing.id, afterCorrection.id],
      concurrentEdit,
      lettaRevision: letta?.imported,
    }),
  );
});
