import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { Worker } from "node:worker_threads";

const helper = fileURLToPath(
  new URL("./prepare-lfs-assets.sh", import.meta.url),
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
  return run("bash", [helper], path, {
    env: {
      ...env,
      GITHUB_ACTIONS: "true",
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
  assert.match(result.stdout, /verified 2 committed assets/);
  return result;
}
function failed(path, message, overrides) {
  const result = prepare(path, overrides);
  assert.notEqual(result.status, 0, result.stdout);
  assert.match(result.stderr, message);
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

async function observedPreparation(path, target) {
  const observer = new Worker(
    `const { parentPort, workerData } = require('node:worker_threads');
const fs = require('node:fs');
const events = [];
let before;
const metadata = () => { const s = fs.statSync(workerData); return [s.mtimeMs, s.ctimeMs, s.mode]; };
const watcher = fs.watch(workerData, (event, filename) => events.push([event, filename]));
parentPort.on('message', () => setTimeout(() => {
  watcher.close(); parentPort.postMessage({ events, before, after: metadata() }); parentPort.close();
}, 50));
setTimeout(() => { events.length = 0; before = metadata(); parentPort.postMessage('ready'); }, 50);`,
    { eval: true, workerData: target },
  );
  try {
    await once(observer, "message");
    const result = prepare(path);
    const finished = once(observer, "message");
    observer.postMessage("finish");
    const [observation] = await finished;
    assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
    assert.deepEqual(
      observation.after,
      observation.before,
      "outside directory metadata changed",
    );
    // macOS may report the watched directory's own basename after fixture
    // setup. Ignore that event only when write metadata remains intact; child
    // events, including create-then-delete, remain failures.
    const events = observation.events.filter(
      ([, filename]) => filename !== target.split(/[\\/]/).pop(),
    );
    assert.deepEqual(
      events,
      [],
      "preparation wrote through auxiliary cache link",
    );
    for (const name of names)
      assert.deepEqual(readFileSync(join(path, name)), payload);
  } finally {
    await observer.terminate();
  }
}

test("warm object cache materializes every pointer without source access", () => {
  const path = checkout();
  cache(path);
  offline(path);
  succeeded(path);
});
test("cold checkout downloads and verifies all assets", () => {
  const path = checkout();
  succeeded(path);
  assert.deepEqual(readFileSync(objectPath(path)), payload);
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
  assert.match(result.stdout, /verified 3 committed assets/);
  assert.deepEqual(readFileSync(join(path, "other.bin")), other);
  const afterDownloads = await downloadedObjects();
  assert.deepEqual(afterDownloads.slice(before.length), [otherOid]);
  for (const name of names)
    assert.deepEqual(readFileSync(join(path, name)), payload);
});
test("same-size corrupt cache recovers using isolated source hydration", () => {
  const path = checkout();
  cache(path, Buffer.alloc(payload.length, 120));
  succeeded(path);
  assert.deepEqual(readFileSync(objectPath(path)), payload);
});
test("truncated object cache recovers from source", () => {
  const path = checkout();
  cache(path, Buffer.from("truncated"));
  succeeded(path);
});
test("missing tracked asset can be materialized in the CI workspace", () => {
  const path = checkout();
  rmSync(join(path, names[0]));
  succeeded(path);
});
test("already valid payloads pass with no source or cached objects", () => {
  const path = checkout();
  for (const name of names) writeFileSync(join(path, name), payload);
  offline(path);
  succeeded(path);
});
test("source failure with missing cache fails without publishing pointers", () => {
  const path = checkout();
  const before = readFileSync(join(path, names[0]));
  offline(path);
  failed(path, /could not supply verified asset bytes/);
  assert.deepEqual(readFileSync(join(path, names[0])), before);
});
test("source failure with same-size corruption cannot qualify", () => {
  const path = checkout();
  cache(path, Buffer.alloc(payload.length, 120));
  offline(path);
  failed(path, /could not supply verified asset bytes/);
});
test("pointer bytes inside an object cache cannot qualify", () => {
  const path = checkout();
  cache(path, readFileSync(join(path, names[0])));
  offline(path);
  failed(path, /could not supply verified asset bytes/);
});
test("modified same-size worktree bytes are never overwritten", () => {
  const path = checkout();
  const modified = Buffer.alloc(payload.length, 120);
  writeFileSync(join(path, names[0]), modified);
  failed(path, /refusing to overwrite modified asset/);
  assert.deepEqual(readFileSync(join(path, names[0])), modified);
});
test("truncated worktree bytes are never overwritten", () => {
  const path = checkout();
  writeFileSync(join(path, names[0]), "modified");
  failed(path, /refusing to overwrite modified asset/);
  assert.equal(readFileSync(join(path, names[0]), "utf8"), "modified");
});
test("symlink asset fails without following its target", () => {
  const path = checkout();
  const target = join(base, `outside-${next}`);
  writeFileSync(target, payload);
  rmSync(join(path, names[0]));
  symlinkSync(target, join(path, names[0]));
  failed(path, /nonregular asset path/);
  assert.ok(lstatSync(join(path, names[0])).isSymbolicLink());
  assert.deepEqual(readFileSync(target), payload);
});
test("symlink parent fails without writing outside checkout", () => {
  const path = checkout();
  const target = join(base, `outside-parent-${next}`);
  mkdirSync(target);
  rmSync(join(path, "nested"), { recursive: true });
  symlinkSync(target, join(path, "nested"), "dir");
  failed(path, /nonregular asset path/);
  assert.equal(existsSync(join(target, "asset with spaces.bin")), false);
});
test("symlink object cache falls back to isolated source without following it", () => {
  const path = checkout();
  const target = join(base, `outside-cache-${next}`);
  mkdirSync(target);
  rmSync(join(path, ".git/lfs"), { recursive: true, force: true });
  symlinkSync(target, join(path, ".git/lfs"), "dir");
  succeeded(path);
  assert.equal(existsSync(join(target, "objects")), false);
});
test("warm offline verification never follows cache tmp symlink", async () => {
  const path = checkout();
  cache(path);
  offline(path);
  const target = join(base, `outside-tmp-${next}`);
  mkdirSync(target);
  rmSync(join(path, ".git/lfs/tmp"), { recursive: true, force: true });
  symlinkSync(target, join(path, ".git/lfs/tmp"), "dir");
  await observedPreparation(path, target);
});
test("source hydration never follows cache incomplete symlink", async () => {
  const path = checkout();
  const target = join(base, `outside-incomplete-${next}`);
  mkdirSync(target);
  symlinkSync(target, join(path, ".git/lfs/incomplete"), "dir");
  await observedPreparation(path, target);
});
test("custom shared LFS storage is refused", () => {
  const path = checkout();
  git(path, "config", "lfs.storage", join(base, "shared-cache"));
  failed(path, /custom LFS storage/);
});
test("staged asset changes cannot replace committed manifest", () => {
  const path = checkout();
  writeFileSync(join(path, names[0]), "staged change");
  git(path, "add", names[0]);
  failed(path, /index differs from committed HEAD/);
});
test("non-CI invocation is rejected before mutation", () => {
  const path = checkout();
  failed(path, /requires a fresh GitHub Actions workspace/, {
    GITHUB_ACTIONS: "false",
  });
});
test("different workspace is rejected", () => {
  const path = checkout();
  failed(path, /workspace does not match checkout/, { GITHUB_WORKSPACE: seed });
});
test("private Git storage is required", () => {
  const path = join(base, `linked-${next++}`);
  git(seed, "worktree", "add", "--detach", path, "HEAD");
  failed(path, /private checkout/);
});
test("empty committed LFS inventory succeeds without source access", () => {
  const path = join(base, `empty-${next++}`);
  git(base, "init", path);
  git(path, "config", "user.name", "Isolated LFS Tests");
  git(path, "config", "user.email", "tests@example.invalid");
  git(path, "commit", "--allow-empty", "-m", "Empty fixture");
  const result = prepare(path);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /verified 0 committed assets/);
});
test("leaf retains cache-hit metadata and best-effort restore", () => {
  const action = readFileSync(
    resolve(dirname(helper), "../.github/actions/restore-lfs-cache/action.yml"),
    "utf8",
  );
  assert.match(
    action,
    /value: \$\{\{ steps\.lfs-cache\.outputs\.cache-hit \}\}/,
  );
  assert.match(action, /id: lfs-cache\s+continue-on-error: true/);
  assert.doesNotMatch(action, /setup-node|setup-python|actions\/cache\/save/);
  assert.match(action, /Materialize and verify committed LFS assets/);
});
