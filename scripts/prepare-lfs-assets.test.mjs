import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, test } from "node:test";
import { Worker } from "node:worker_threads";

const action = readFileSync(
  new URL("../.github/actions/restore-lfs-cache/action.yml", import.meta.url),
  "utf8",
);
const command = readFileSync(
  new URL(
    "../.github/actions/restore-lfs-cache/materialize.sh",
    import.meta.url,
  ),
  "utf8",
);
const base = mkdtempSync(join(tmpdir(), "kiki-lfs-tests-"));
after(() => rmSync(base, { recursive: true, force: true }));
const env = {
  ...process.env,
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_CONFIG_GLOBAL: process.platform === "win32" ? "NUL" : "/dev/null",
  GIT_LFS_SKIP_SMUDGE: "1",
  GIT_TERMINAL_PROMPT: "0",
};
const payload = Buffer.from("binary asset fixture\0".repeat(100));
const oid = createHash("sha256").update(payload).digest("hex");
const names = ["nested/asset with spaces.bin", "duplicate-한글.bin"];
const seed = join(base, "seed");
const origin = join(base, "origin.git");

function run(command, args, cwd, options = {}) {
  const result = spawnSync(command, args, {
    cwd,
    env,
    encoding: "utf8",
    ...options,
  });
  if (result.error) throw result.error;
  return result;
}
function git(cwd, ...args) {
  const result = run("git", args, cwd);
  assert.equal(result.status, 0, `${args.join(" ")}\n${result.stderr}`);
  return result.stdout;
}
git(base, "init", "--bare", origin);
git(base, "init", seed);
git(seed, "config", "user.name", "Isolated LFS Tests");
git(seed, "config", "user.email", "tests@example.invalid");
git(seed, "lfs", "install", "--local");
writeFileSync(
  join(seed, ".gitattributes"),
  "*.bin filter=lfs diff=lfs merge=lfs -text\n",
);
mkdirSync(join(seed, "nested"));
for (const name of names) writeFileSync(join(seed, name), payload);
git(seed, "add", ".");
git(seed, "commit", "-m", "Local LFS fixture");
git(seed, "remote", "add", "origin", origin);
git(seed, "push", "origin", "HEAD:main");

// A worker serves the fixture's source objects while synchronous Git children
// run in this test thread. This exercises the HTTP transfer boundary locally;
// no GitHub credentials, hosted runner or external service is involved.
const server = new Worker(
  `const { parentPort, workerData } = require('node:worker_threads');
const http = require('node:http');
const fs = require('node:fs');
const path = require('node:path');
const downloaded = [];
const server = http.createServer((req, res) => {
  if (req.method === 'POST' && req.url === '/objects/batch') {
    let body = '';
    req.on('data', chunk => { body += chunk; });
    req.on('end', () => {
      const input = JSON.parse(body);
      res.setHeader('Content-Type', 'application/vnd.git-lfs+json');
      res.end(JSON.stringify({ transfer: 'basic', objects: input.objects.map(object => ({
        ...object, actions: { download: { href: 'http://127.0.0.1:' + server.address().port + '/objects/' + object.oid } }
      })) }));
    });
  } else if (req.method === 'GET' && /^\\/objects\\/[a-f0-9]{64}$/.test(req.url)) {
    const oid = req.url.split('/').pop();
    downloaded.push(oid);
    const file = path.join(workerData, oid.slice(0, 2), oid.slice(2, 4), oid);
    if (!fs.existsSync(file)) { res.writeHead(404); res.end(); return; }
    res.setHeader('Content-Length', fs.statSync(file).size);
    fs.createReadStream(file).pipe(res);
  } else { res.writeHead(404); res.end(); }
});
parentPort.on('message', () => parentPort.postMessage(downloaded));
server.listen(0, '127.0.0.1', () => parentPort.postMessage(server.address().port));`,
  { eval: true, workerData: join(origin, "lfs/objects") },
);
const [port] = await once(server, "message");
after(() => server.terminate());

let next = 0;
function checkout() {
  const path = join(base, `consumer-${next++}`);
  git(base, "clone", "--branch", "main", origin, path);
  git(path, "lfs", "install", "--local");
  git(path, "config", "remote.origin.lfsurl", `http://127.0.0.1:${port}`);
  return path;
}
function objectPath(path) {
  return join(path, ".git/lfs/objects", oid.slice(0, 2), oid.slice(2, 4), oid);
}
function cache(path, bytes = payload) {
  const object = objectPath(path);
  mkdirSync(dirname(object), { recursive: true });
  // Replace the inode: local LFS transfers may hardlink source objects.
  writeFileSync(`${object}.replacement`, bytes);
  renameSync(`${object}.replacement`, object);
}
function prepare(path, overrides = {}) {
  return run("bash", ["-e", "-c", command], path, {
    env: {
      ...env,
      GIT_LFS_SKIP_SMUDGE: "0",
      LFS_CACHE_HIT: "true",
      GITHUB_ACTIONS: "false",
      GITHUB_WORKSPACE: path,
      ...overrides,
    },
  });
}
function succeeded(path, overrides) {
  const result = prepare(path, overrides);
  assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
  for (const name of names) {
    assert.deepEqual(readFileSync(join(path, name)), payload);
  }
  assert.equal(
    git(path, "config", "--local", "filter.lfs.smudge").trim(),
    "git-lfs smudge -- %f",
  );
  return result;
}
function offline(path) {
  git(path, "remote", "set-url", "origin", join(base, "unavailable.git"));
  git(path, "config", "remote.origin.lfsurl", join(base, "unavailable.git"));
}
async function downloadedObjects() {
  const response = once(server, "message");
  server.postMessage("downloads");
  const [objects] = await response;
  return objects;
}

test("warm object cache materializes every pointer without source access", () => {
  const path = checkout();
  cache(path);
  offline(path);
  succeeded(path);
});
test("partial cache downloads only the missing object", async () => {
  const path = checkout();
  const other = Buffer.from("different fixture object");
  git(path, "config", "user.name", "Isolated LFS Tests");
  git(path, "config", "user.email", "tests@example.invalid");
  writeFileSync(join(path, "other.bin"), other);
  git(path, "add", "other.bin");
  git(path, "commit", "-m", "Second fixture object");
  const otherOid = createHash("sha256").update(other).digest("hex");
  const source = join(
    origin,
    "lfs/objects",
    otherOid.slice(0, 2),
    otherOid.slice(2, 4),
  );
  mkdirSync(source, { recursive: true });
  writeFileSync(join(source, otherOid), other);
  rmSync(join(path, ".git/lfs/objects"), { recursive: true });
  cache(path);
  writeFileSync(join(path, "other.bin"), git(path, "show", "HEAD:other.bin"));
  const before = await downloadedObjects();
  const result = prepare(path);
  assert.equal(result.status, 0, result.stderr);

  assert.deepEqual(readFileSync(join(path, "other.bin")), other);
  const afterDownloads = await downloadedObjects();
  assert.deepEqual(afterDownloads.slice(before.length), [otherOid]);
  for (const name of names)
    assert.deepEqual(readFileSync(join(path, name)), payload);
});
test("fallback follows cache status and fails on incomplete restored inventory", (t) => {
  const install = "lfs install --local";
  const lfs = "-c lfs.fetchinclude= -c lfs.fetchexclude= lfs";
  const checkout = `${lfs} checkout`;
  const inventory = `${lfs} ls-files --json HEAD`;
  const pull = `${lfs} pull origin`;
  const available = { downloaded: true, checkout: true };
  const missing = { downloaded: false, checkout: false };
  const pointer = { downloaded: true, checkout: false };
  const gitStub = `git() {
    printf '%s\\n' "$*" >> calls
    case "$*" in
      "${install}"|"${checkout}") ;;
      "${pull}") touch pulled ;;
      "${inventory}")
        if [[ -f pulled ]]; then cat after.json; else cat before.json; fi ;;
      *) return 97 ;;
    esac
  }
  `;
  const fromHit = [install, checkout, inventory, pull, inventory];
  const fromMiss = [install, pull, inventory];
  for (const [name, hit, before, afterPull, calls, status] of [
    ["warm", true, [available], [], [install, checkout, inventory], 0],
    ["cold", false, [], [available], fromMiss, 0],
    [
      "partial hit",
      true,
      [available, pointer],
      [available, available],
      fromHit,
      0,
    ],
    ["empty hit", true, [missing], [available], fromHit, 0],
    ["incomplete after fallback", true, [missing], [pointer], fromHit, 1],
    ["incomplete after cold pull", false, [], [missing], fromMiss, 1],
  ]) {
    const directory = mkdtempSync(join(tmpdir(), "kiki-lfs-fallback-"));
    t.after(() => rmSync(directory, { recursive: true, force: true }));
    for (const [file, files] of [
      ["before.json", before],
      ["after.json", afterPull],
    ]) {
      writeFileSync(join(directory, file), JSON.stringify({ files }, null, 2));
    }
    const result = run("bash", ["-c", gitStub + command], directory, {
      env: { ...env, GITHUB_ACTIONS: "false", LFS_CACHE_HIT: String(hit) },
    });
    assert.equal(result.status, status, `${name}\n${result.stderr}`);
    assert.deepEqual(
      readFileSync(join(directory, "calls"), "utf8").trim().split(/\r?\n/),
      calls,
      name,
    );
    if (status) assert.match(result.stderr, /left unavailable assets/);
  }
});

test("private LFS credentials are scoped to the Kiki pull", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "kiki-lfs-auth-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const stub = `git() {
  if [[ "$*" == *"lfs pull origin" ]]; then
    [[ "$KIKI_LFS_TOKEN" == fixture-token ]]
    local args=()
    while [[ "$1" == -c ]]; do
      if [[ "$2" == credential.* ]]; then args+=("$1" "$2"); fi
      shift 2
    done
    local authorized
    authorized=$(printf 'protocol=https\\nhost=github.com\\npath=ryumiel/kiki.git/info/lfs\\n\\n' |
      command git "\${args[@]}" credential fill)
    grep -Fqx 'password=fixture-token' <<< "$authorized"
    for request in 'https github.com ryumiel/other.git/info/lfs' \
                   'https other.invalid ryumiel/kiki.git/info/lfs' \
                   'http github.com ryumiel/kiki.git/info/lfs'; do
      local protocol host path
      read -r protocol host path <<< "$request"
      if printf 'protocol=%s\\nhost=%s\\npath=%s\\n\\n' "$protocol" "$host" "$path" |
        command git "\${args[@]}" credential fill >/dev/null 2>&1; then
        echo 'Credential request exceeded Kiki HTTPS scope' >&2
        return 97
      fi
    done
    return 0
  fi
  [[ ! -v KIKI_LFS_TOKEN ]]
  case "$*" in
    "remote get-url origin") printf '%s\\n' "$TEST_ORIGIN" ;;
    "lfs install --local"|*"lfs ls-files --json HEAD") ;;
    *) return 98 ;;
  esac
}
`;
  for (const [origin, expected] of [
    ["https://github.com/ryumiel/kiki", 0],
    ["https://github.com/ryumiel/other", 1],
  ]) {
    const result = run("bash", ["-c", stub + command], directory, {
      env: {
        ...env,
        TEST_ORIGIN: origin,
        GITHUB_ACTIONS: "true",
        KIKI_LFS_TOKEN: "fixture-token",
        LFS_CACHE_HIT: "false",
      },
    });
    assert.equal(result.status, expected, result.stderr);
    assert.doesNotMatch(result.stdout + result.stderr, /fixture-token/);
    if (expected) assert.match(result.stderr, /requires the Kiki HTTPS origin/);
  }
});

test("leaf retains current object cache, metadata and best-effort restore", () => {
  assert.match(
    action,
    /value: \$\{\{ steps\.lfs-cache\.outputs\.cache-hit \}\}/,
  );
  assert.match(action, /id: lfs-cache\s+continue-on-error: true/);
  assert.match(action, /path: \.git\/lfs\/objects/);
  assert.match(action, /key: lfs-objects-v2-/);
  assert.doesNotMatch(
    action,
    /setup-node|setup-python|actions\/cache\/save|prepare-lfs-assets\.sh|verification-lfs/,
  );
});

test("cache key inventory uses committed sorted OIDs including duplicate paths", () => {
  const path = checkout();
  const command = action
    .split("    - name: Generate LFS file list for cache key")[1]
    .split("    - name: Restore LFS cache")[0]
    .split("      run: |\n")[1]
    .split("\n")
    .map((line) => line.slice(8))
    .join("\n");
  // Worktree edits cannot change the immutable committed inventory.
  writeFileSync(join(path, names[0]), "uncommitted input");
  const result = run("bash", ["-eo", "pipefail", "-c", command], path);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(
    readFileSync(join(path, ".lfs-assets-id"), "utf8"),
    `${oid}\n${oid}\n`,
  );
});
