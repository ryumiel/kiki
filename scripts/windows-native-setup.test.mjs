import assert from "node:assert/strict";
import {
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  assertHostedWindows,
  assertWindowsRunner,
  cacheConfiguration,
  inspectVosk,
  webviewVersions,
} from "./windows-native-setup.mjs";

const head = "a".repeat(40);
const trusted = {
  RUNNER_ENVIRONMENT: "github-hosted",
  KIKI_CACHE_WRITE: "true",
  KIKI_CACHE_NAMESPACE: "kiki-windows-v1",
  GITHUB_EVENT_NAME: "workflow_dispatch",
  GITHUB_REF: "refs/heads/main",
  GITHUB_SHA: head,
};

test("pinned compiler setup disables the duplicate fatal upstream statistics post step", () => {
  const action = readFileSync(
    new URL(
      "../.github/actions/setup-windows-native/action.yml",
      import.meta.url,
    ),
    "utf8",
  );
  const pinnedStep = action
    .split(
      "uses: mozilla-actions/sccache-action@fc920bf0ec8de6ee65d409111f7ec508035751ba",
    )[1]
    ?.split("- name: Start the Windows service compiler cache daemon")[0];
  assert.ok(pinnedStep, "The reviewed compiler setup pin is required");
  assert.match(pinnedStep, /version: v0\.20\.1/);
  assert.match(pinnedStep, /disable_annotations: ['"]true['"]/);
  assert.match(
    action,
    /version: v0\.20\.1[\s\S]*?- name: Start the Windows service compiler cache daemon\r?\n      if: runner\.environment == 'self-hosted'\r?\n      shell: pwsh\r?\n      run: sccache --start-server\r?\n    - name: Verify native prerequisites/,
  );
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  assert.ok(
    ci.includes(
      "cache-write: ${{ github.event_name == 'push' && github.ref == 'refs/heads/main' }}",
    ),
  );
  assert.match(action, /SCCACHE_SERVER_PORT=.*LocalEndpoint.Port/);
  assert.match(
    ci,
    /Capture compiler cache statistics[\s\S]*?Stop the Windows service compiler cache daemon[\s\S]*?sccache --stop-server/,
  );
  assert.match(
    ci,
    /Capture compiler cache statistics[\s\S]*?always\(\)[\s\S]*?windows-hosted-observations\.mjs cache logs/,
  );
});

test("compiler writes require a main event and the actual candidate identity", () => {
  assert.equal(
    cacheConfiguration(
      { ...trusted, CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER: "link.exe" },
      head,
    ).CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER,
    "link.exe",
  );
  assert.equal(
    cacheConfiguration(trusted, head).SCCACHE_GHA_RW_MODE,
    "READ_WRITE",
  );
  for (const change of [
    { GITHUB_EVENT_NAME: "pull_request" },
    { GITHUB_EVENT_NAME: "pull_request_target" },
    { GITHUB_EVENT_NAME: "workflow_call" },
    { GITHUB_REF: "refs/heads/feature" },
    { GITHUB_SHA: "b".repeat(40) },
  ])
    assert.throws(
      () => cacheConfiguration({ ...trusted, ...change }, head),
      /trusted main/,
    );
  assert.throws(() => cacheConfiguration(trusted, ""), /trusted main/);
});

test("PR and off-main candidate compilation remains read-only", () => {
  const config = cacheConfiguration(
    {
      ...trusted,
      KIKI_CACHE_WRITE: "false",
      GITHUB_EVENT_NAME: "pull_request",
      GITHUB_REF: "refs/pull/1/merge",
    },
    "b".repeat(40),
  );
  assert.equal(config.SCCACHE_GHA_RW_MODE, "READ_ONLY");
  assert.equal(config.RUSTC_WRAPPER, "sccache");
  assert.equal(config.SCCACHE_GHA_ENABLED, "true");
  assert.equal(config.CARGO_INCREMENTAL, "0");
  assert.equal(config.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER, "lld-link");
  assert.throws(
    () => cacheConfiguration({ ...trusted, KIKI_CACHE_WRITE: "yes" }, head),
    /true or false/,
  );
  assert.throws(
    () =>
      cacheConfiguration(
        { ...trusted, KIKI_CACHE_NAMESPACE: "bad\nRUSTC_WRAPPER=" },
        head,
      ),
    /namespace/,
  );
});

test("native setup rejects self-hosted, wrong OS and wrong architecture", () => {
  const env = {
    RUNNER_ENVIRONMENT: "github-hosted",
    RUNNER_OS: "Windows",
    RUNNER_ARCH: "X64",
  };
  assertHostedWindows(env, "win32", "x64");
  for (const change of [
    { RUNNER_ENVIRONMENT: "self-hosted" },
    { RUNNER_OS: "Linux" },
    { RUNNER_ARCH: "ARM64" },
  ])
    assert.throws(
      () => assertHostedWindows({ ...env, ...change }, "win32", "x64"),
      /hosted Windows X64/,
    );
  assert.throws(
    () => assertHostedWindows(env, "darwin", "arm64"),
    /hosted Windows X64/,
  );
});

test("all five Vosk inputs must be materialized nonempty regular files", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "kiki-hosted-assets-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const names = [
    "libvosk.dll",
    "libgcc_s_seh-1.dll",
    "libstdc++-6.dll",
    "libwinpthread-1.dll",
    "libvosk.lib",
  ];
  for (const name of names)
    writeFileSync(join(dir, name), "materialized fixture");
  assert.equal(inspectVosk(dir).length, 5);
  for (const name of names) {
    const path = join(dir, name);
    writeFileSync(
      path,
      "version https://git-lfs.github.com/spec/v1\noid sha256:fixture\n",
    );
    assert.throws(() => inspectVosk(dir), /LFS pointer/);
    writeFileSync(path, "");
    assert.throws(() => inspectVosk(dir), /nonempty regular file/);
    rmSync(path);
    assert.throws(() => inspectVosk(dir), /ENOENT/);
    writeFileSync(path, "materialized fixture");
  }
  // A link to an existing binary must not count as declared checkout provenance.
  const path = join(dir, names[0]);
  rmSync(path);
  symlinkSync(join(dir, names[1]), path);
  assert.throws(() => inspectVosk(dir), /regular file/);
});

test("WebView2 requires a nonzero runtime version, not Edge presence", () => {
  assert.deepEqual(
    webviewVersions([null, "", "0.0.0.0", "Edge Stable", "invalid"]),
    [],
  );
  assert.deepEqual(webviewVersions(["130.0.1.2"]), ["130.0.1.2"]);
  assert.deepEqual(webviewVersions("130.0.1.2"), ["130.0.1.2"]);
});

test("only ordinary CI admits the named Windows service runner", () => {
  const env = {
    ...trusted,
    RUNNER_ENVIRONMENT: "self-hosted",
    RUNNER_OS: "Windows",
    RUNNER_ARCH: "X64",
    RUNNER_NAME: "TORRENTNANO",
    KIKI_WINDOWS_RUNNER_MODE: "ordinary",
  };
  assertWindowsRunner(env, "win32", "x64");
  for (const override of [
    { KIKI_WINDOWS_RUNNER_MODE: "hosted" },
    { RUNNER_NAME: "other" },
    { RUNNER_ARCH: "ARM64" },
  ]) {
    assert.throws(() =>
      assertWindowsRunner({ ...env, ...override }, "win32", "x64"),
    );
  }
});

test("the Windows service persists a local cache and only exact main pushes may write", () => {
  const env = {
    ...trusted,
    RUNNER_ENVIRONMENT: "self-hosted",
    GITHUB_EVENT_NAME: "push",
    LOCALAPPDATA: String.raw`C:\Windows\ServiceProfiles\NetworkService\AppData\Local`,
    SCCACHE_GHA_VERSION: "inherited-namespace",
  };
  const config = cacheConfiguration(env, head);
  assert.equal(
    config.SCCACHE_DIR,
    String.raw`${env.LOCALAPPDATA}\Kiki\sccache\kiki-windows-v1`,
  );
  assert.equal(config.SCCACHE_CACHE_SIZE, "10G");
  assert.equal(config.SCCACHE_LOCAL_RW_MODE, "READ_WRITE");
  assert.equal(config.SCCACHE_GHA_ENABLED, "false");
  assert.equal(config.SCCACHE_GHA_VERSION, "");
  assert.equal(config.SCCACHE_GHA_RW_MODE, "READ_ONLY");
  for (const override of [
    { GITHUB_EVENT_NAME: "pull_request" },
    { GITHUB_EVENT_NAME: "workflow_dispatch" },
    { GITHUB_REF: "refs/heads/feature" },
    { GITHUB_SHA: "b".repeat(40) },
  ])
    assert.throws(
      () => cacheConfiguration({ ...env, ...override }, head),
      /trusted main/,
    );
  for (const LOCALAPPDATA of [
    undefined,
    "relative",
    "C:relative",
    "D:/profile\nX=y",
  ])
    assert.throws(
      () => cacheConfiguration({ ...env, LOCALAPPDATA }, head),
      /absolute LOCALAPPDATA/,
    );
  const pr = cacheConfiguration(
    {
      ...env,
      KIKI_CACHE_WRITE: "false",
      GITHUB_EVENT_NAME: "pull_request",
      GITHUB_REF: "refs/pull/1/merge",
    },
    "b".repeat(40),
  );
  assert.equal(pr.SCCACHE_DIR, config.SCCACHE_DIR);
  assert.equal(pr.SCCACHE_LOCAL_RW_MODE, "READ_ONLY");
  assert.equal(pr.SCCACHE_GHA_ENABLED, "false");
});
