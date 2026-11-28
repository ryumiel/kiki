import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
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
const env = {
  ...process.env,
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_CONFIG_GLOBAL: process.platform === "win32" ? "NUL" : "/dev/null",
  GIT_LFS_SKIP_SMUDGE: "1",
  GIT_TERMINAL_PROMPT: "0",
  KIKI_LFS_TOKEN: "",
};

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
// A worker serves the fixture's source objects while synchronous Git children
// run in this test thread. This exercises the HTTP transfer boundary locally;
// no GitHub credentials, hosted runner or external service is involved.
function serveObjects(objects) {
  return new Worker(
    `const { parentPort, workerData } = require('node:worker_threads');
const http = require('node:http');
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
    const bytes = workerData[oid];
    if (!bytes) { res.writeHead(404); res.end(); return; }
    res.setHeader('Content-Length', bytes.length);
    res.end(bytes);
  } else { res.writeHead(404); res.end(); }
});
parentPort.on('message', () => parentPort.postMessage(downloaded));
server.listen(0, '127.0.0.1', () => parentPort.postMessage(server.address().port));`,
    { eval: true, workerData: objects },
  );
}
function objectPath(path, oid) {
  return join(path, ".git/lfs/objects", oid.slice(0, 2), oid.slice(2, 4), oid);
}
async function downloadedObjects(server) {
  const response = once(server, "message");
  server.postMessage("downloads");
  const [objects] = await response;
  return objects;
}

test("real Git LFS checks out local objects and transfers only the missing object", async (t) => {
  const path = mkdtempSync(join(tmpdir(), "kiki-lfs-native-"));
  t.after(() => rmSync(path, { recursive: true, force: true }));
  const cached = Buffer.from("binary asset fixture\0".repeat(100));
  const missing = Buffer.from("different fixture object");
  const cachedOid = createHash("sha256").update(cached).digest("hex");
  const missingOid = createHash("sha256").update(missing).digest("hex");
  const files = [
    ["nested/asset with spaces.bin", cached, cachedOid],
    ["duplicate-한글.bin", cached, cachedOid],
    ["another.bin", missing, missingOid],
  ];
  const pointer = (bytes, oid) =>
    `version https://git-lfs.github.com/spec/v1\noid sha256:${oid}\nsize ${bytes.length}\n`;
  git(path, "init");
  writeFileSync(
    join(path, ".gitattributes"),
    "*.bin filter=lfs diff=lfs merge=lfs -text\n",
  );
  mkdirSync(join(path, "nested"));
  for (const [name, bytes, oid] of files)
    writeFileSync(join(path, name), pointer(bytes, oid));
  git(path, "add", ".");
  git(
    path,
    "-c",
    "user.name=Isolated LFS Tests",
    "-c",
    "user.email=tests@example.invalid",
    "commit",
    "-m",
    "Local LFS fixture",
  );
  const cachedObject = objectPath(path, cachedOid);
  mkdirSync(dirname(cachedObject), { recursive: true });
  writeFileSync(cachedObject, cached);
  assert.equal(
    readFileSync(join(path, files[0][0]), "utf8"),
    pointer(cached, cachedOid),
  );

  const server = serveObjects({ [missingOid]: missing });
  t.after(() => server.terminate());
  const [port] = await once(server, "message");
  const url = `http://127.0.0.1:${port}`;
  git(path, "remote", "add", "origin", url);
  git(path, "config", "remote.origin.lfsurl", url);
  const result = run("bash", ["-c", command], path, {
    env: {
      ...env,
      GIT_LFS_SKIP_SMUDGE: "0",
      LFS_CACHE_HIT: "true",
      GITHUB_ACTIONS: "false",
    },
  });
  assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
  assert.equal(
    git(path, "config", "--local", "filter.lfs.smudge").trim(),
    "git-lfs smudge -- %f",
  );
  for (const [name, bytes] of files)
    assert.deepEqual(readFileSync(join(path, name)), bytes, name);
  assert.deepEqual(await downloadedObjects(server), [missingOid]);

  await t.test(
    "cache key uses committed sorted OIDs including duplicate paths",
    () => {
      const keyCommand = action
        .split("    - name: Generate LFS file list for cache key")[1]
        .split("    - name: Restore LFS cache")[0]
        .split("      run: |\n")[1]
        .split("\n")
        .map((line) => line.slice(8))
        .join("\n");
      writeFileSync(join(path, files[0][0]), "uncommitted input");
      const key = run("bash", ["-eo", "pipefail", "-c", keyCommand], path);
      assert.equal(key.status, 0, key.stderr);
      assert.equal(
        readFileSync(join(path, ".lfs-assets-id"), "utf8"),
        files
          .map(([, , oid]) => oid)
          .sort()
          .join("\n") + "\n",
      );
    },
  );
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
