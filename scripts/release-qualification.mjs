import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import portableProducts from "../rio/scripts/prepare-portable-products.cjs";
import buildEvidence from "./apple-build-evidence.cjs";
import { runOwnedCommand } from "./apple-command.mjs";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");

export function releaseArtifacts(text, expected, targetRoot) {
  const artifacts = buildEvidence
    .captureCargoOutput(text)
    .compilerMessages.split(/\r?\n/)
    .map((l) => JSON.parse(l))
    .filter((m) => m.reason === "compiler-artifact");
  return expected.flatMap(({ name, kind, test = false }) => {
    const matches = artifacts.filter(
      (a) =>
        a.target?.name === name &&
        a.target.kind.includes(kind) &&
        a.profile?.test === test,
    );
    assert.equal(
      matches.length,
      1,
      `Missing/ambiguous release compiler product ${name}/${kind}`,
    );
    const a = matches[0];
    assert.notEqual(
      a.profile.opt_level,
      "0",
      "Release compiler optimization missing",
    );
    const files = a.executable
      ? [a.executable]
      : a.filenames.filter((p) => !p.endsWith(".d"));
    assert(files.length > 0, "Release artifact missing");
    return files.map((path) => {
      const full = resolve(path);
      assert(
        full.startsWith(`${resolve(targetRoot)}/`) ||
          full.startsWith(`${resolve(targetRoot)}\\`),
        "Artifact escaped clean target allocation",
      );
      assert(
        statSync(full).isFile() && statSync(full).size > 0,
        "Missing/empty release artifact",
      );
      return {
        name,
        kind,
        test,
        path: full,
        profile: a.profile,
        features: a.features,
        package: a.package_id,
        bytes: statSync(full).size,
        sha256: hash(readFileSync(full)),
      };
    });
  });
}

export async function qualifyRelease(platform, output, operations = {}) {
  assert(["apple", "windows", "linux"].includes(platform));
  assert(
    isAbsolute(output),
    "Absolute new release diagnostics directory required",
  );
  mkdirSync(dirname(output), { recursive: true });
  mkdirSync(output); // No reuse of a target, artifact or earlier receipt.
  const target = join(output, "target");
  const env = {
    ...process.env,
    CARGO_TARGET_DIR: target,
    CARGO_INCREMENTAL: "0",
    CARGO_TERM_COLOR: "never",
    RUSTC_WRAPPER: "",
    RUSTC_WORKSPACE_WRAPPER: "",
    KIKI_PORTABLE_PRODUCTS_MANIFEST: join(output, "portable-products.json"),
  };
  for (const name of Object.keys(env))
    if (/(API_KEY|TOKEN|SECRET|PASSWORD)/i.test(name)) delete env[name];
  const report = {
    version: 1,
    platform,
    profile: "release",
    checkout: "",
    completed: false,
    steps: [],
    artifacts: [],
    smokes: [],
    target,
    compilerWrapper: "none; independent clean Release baseline",
    symbols: "Preserved; no profile tuning or symbol stripping",
    signing: "No signing/distribution/device qualification",
  };
  const save = () =>
    writeFileSync(
      join(output, "report.json"),
      `${JSON.stringify(report, null, 2)}\n`,
    );
  const execute =
    operations.run ??
    (async (name, executable, args) => {
      if (platform !== "windows")
        return runOwnedCommand(executable, args, {
          cwd: root,
          env,
          stdoutPath: join(output, `${name}.stdout.log`),
          stderrPath: join(output, `${name}.stderr.log`),
          timeoutMs: 30 * 60_000,
        });
      // The Windows worker and all descendants are contained by windows-release-job.ps1.
      const npmCli = join(
        dirname(process.execPath),
        "node_modules/npm/bin/npm-cli.js",
      );
      if (executable === "npm") {
        assert(
          existsSync(npmCli),
          "Declared Windows Node installation lacks npm CLI",
        );
        args = [npmCli, ...args];
        executable = process.execPath;
      }
      const r = spawnSync(executable, args, {
        cwd: root,
        env,
        encoding: "utf8",
        timeout: 30 * 60_000,
        maxBuffer: 64 * 1024 * 1024,
        shell: false,
      });
      writeFileSync(join(output, `${name}.stdout.log`), r.stdout ?? "");
      writeFileSync(join(output, `${name}.stderr.log`), r.stderr ?? "");
      assert(
        !r.error && r.status === 0 && !r.signal,
        `Release command failed: ${name}`,
      );
      return r.stdout;
    });
  async function run(name, executable, args) {
    const step = {
      name,
      command: [executable, ...args],
      success: false,
      startedAt: new Date().toISOString(),
    };
    report.steps.push(step);
    save();
    try {
      const stdout = await execute(name, executable, args, env);
      step.success = true;
      return stdout;
    } finally {
      step.finishedAt = new Date().toISOString();
      save();
    }
  }
  async function build(name, executable, args, products) {
    const stdout = await run(name, executable, args);
    const stderrPath = join(output, `${name}.stderr.log`);
    const captured = `${stdout}\n${existsSync(stderrPath) ? readFileSync(stderrPath, "utf8") : ""}`;
    const actual = releaseArtifacts(captured, products, target);
    const retained = join(output, "products");
    mkdirSync(retained, { recursive: true });
    for (const artifact of actual) {
      artifact.retained = `products/${name}-${basename(artifact.path)}`;
      cpSync(artifact.path, join(output, artifact.retained), {
        errorOnExist: true,
        force: false,
      });
    }
    report.artifacts.push(...actual);
    save();
  }
  try {
    assert(!existsSync(target), "Clean Release target already exists");
    report.checkout = (
      await run("checkout", "git", ["rev-parse", "HEAD"])
    ).trim();
    assert.match(report.checkout, /^[a-f0-9]{40}$/);
    assert.equal(
      await run("tracked-inputs", "git", [
        "status",
        "--porcelain",
        "--untracked-files=no",
      ]),
      "",
      "Release starts with clean tracked inputs",
    );
    await run("declared-toolchain", "npm", ["run", "validate:toolchain"]);
    await run("rustc", "rustc", ["-vV"]);
    if (platform !== "linux") {
      await build(
        "cli-headless",
        "cargo",
        [
          "build",
          "--locked",
          "--release",
          "-p",
          "kiki-cli",
          "--bin",
          "kiki-cli",
          "-p",
          "kiki-headless",
          "--bin",
          "kiki-headless",
          "--message-format=json",
        ],
        [
          { name: "kiki-cli", kind: "bin" },
          { name: "kiki-headless", kind: "bin" },
        ],
      );
    }
    if (platform === "linux") {
      await build(
        "core-library",
        "cargo",
        [
          "build",
          "--locked",
          "--release",
          "--target",
          "x86_64-unknown-linux-gnu",
          "-p",
          "kiki-core",
          "--lib",
          "--no-default-features",
          "--message-format=json",
        ],
        [{ name: "kiki_core", kind: "lib" }],
      );
      const lifecycle = JSON.parse(
        await run("portable-release", process.execPath, [
          join(root, "scripts/linux-release-portable.mjs"),
          join(output, "portable"),
        ]),
      );
      assert.equal(lifecycle.checkout, report.checkout);
      assert.equal(lifecycle.profile, "release");
      assert.equal(lifecycle.target, "x86_64-unknown-linux-gnu");
      assert.deepEqual(
        lifecycle.records.map((record) => record.name),
        ["kiki-cli", "kiki-headless"],
      );
      assert(lifecycle.records.every((record) => record.success === true));
      const selected = (
        operations.verifyPortableProducts ??
        portableProducts.verifyPortableProducts
      )({ root, env, profile: "release" });
      assert.deepEqual(
        selected.map((product) => product.name),
        ["kiki-cli", "kiki-headless"],
      );
      mkdirSync(join(output, "products"), { recursive: true });
      for (const product of selected) {
        const retained = `products/portable-${product.name}`;
        cpSync(product.executable, join(output, retained), {
          errorOnExist: true,
          force: false,
        });
        report.artifacts.push({
          name: product.name,
          kind: "bin",
          test: false,
          path: product.executable,
          retained,
          profile: { test: false, opt_level: product.optLevel },
          features: product.features,
          package: product.packageId,
          bytes: statSync(product.executable).size,
          sha256: product.sha256,
        });
      }
      report.smokes.push(...lifecycle.records);
      save();
    } else {
      const tauri = ["exec", "--prefix", "desktop", "--", "tauri"];
      await build(
        "desktop-app",
        "npm",
        [
          ...(platform === "apple"
            ? [
                "--prefix",
                "desktop",
                "run",
                "package:macos",
                "--",
                "--host-output",
                "--bundles",
                "app",
                "--no-sign",
              ]
            : [...tauri, "build", "--no-bundle"]),
          "--",
          "--locked",
          "--message-format=json",
        ],
        [{ name: "kiki-desktop", kind: "bin" }],
      );
      if (platform === "apple") {
        const app = join(target, "release/bundle/macos/Kiki.app");
        if (!operations.run) {
          assert(statSync(app).isDirectory(), "Packaged release app missing");
          assert(
            statSync(join(app, "Contents/MacOS/kiki-rio")).isFile(),
            "Packaged release Go Rio sidecar missing",
          );
          cpSync(app, join(output, "products/Kiki.app"), {
            recursive: true,
            errorOnExist: true,
            force: false,
          });
        }
        await run("app-termination-driver", "xcrun", [
          "swiftc",
          join(root, "scripts/apple-app-terminate.swift"),
          "-o",
          join(output, "app-terminate"),
        ]);
        report.smokes = JSON.parse(
          await run("release-native-lifecycle", process.execPath, [
            join(root, "scripts/apple-native-smoke.mjs"),
            join(target, "release"),
            output,
            root,
          ]),
        );
        await build(
          "ios-library-test",
          "cargo",
          [
            "test",
            "--release",
            "--locked",
            "-p",
            "kiki-desktop",
            "--lib",
            "--target",
            "aarch64-apple-ios-sim",
            "--no-default-features",
            "--no-run",
            "--message-format=json",
          ],
          [{ name: "kiki_desktop_lib", kind: "staticlib", test: true }],
        );
        await build(
          "ios-app",
          "npm",
          [
            ...tauri,
            "-vv",
            "ios",
            "build",
            "--archive-only",
            "--target",
            "aarch64-sim",
            "--ci",
            "--no-sign",
            "--",
            "--locked",
            "--message-format=json",
          ],
          [{ name: "kiki_desktop_lib", kind: "staticlib" }],
        );
        report.simulator =
          "unsigned release compile/link only; no boot/audio/device/signing";
      } else {
        for (const name of ["kiki-cli", "kiki-headless", "kiki-desktop"]) {
          const executable = join(target, "release", `${name}.exe`);
          const diagnostics = join(output, `${name}-smoke`);
          await run(`${name}-startup`, "powershell.exe", [
            "-NoProfile",
            "-NonInteractive",
            "-File",
            join(root, "scripts/windows-release-smoke.ps1"),
            "-Executable",
            executable,
            "-Diagnostics",
            diagnostics,
          ]);
          report.smokes.push(
            JSON.parse(readFileSync(join(diagnostics, "report.json"), "utf8")),
          );
        }
        await build(
          "vr-libraries",
          "cargo",
          [
            "build",
            "--locked",
            "--release",
            "-p",
            "kiki-vr",
            "-p",
            "kiki-vr-compositor",
            "--message-format=json",
          ],
          [
            { name: "kiki_vr", kind: "lib" },
            { name: "kiki_vr_compositor", kind: "lib" },
          ],
        );
        const layer = join(output, "openxr-layer");
        cpSync(join(root, "openxr-layer"), layer, {
          recursive: true,
          filter: (p) => !p.startsWith(join(root, "openxr-layer/build")),
        });
        const protocol = join(
          output,
          "crates/kiki-vr-compositor/include/protocol.h",
        );
        mkdirSync(dirname(protocol), { recursive: true });
        cpSync(
          join(root, "crates/kiki-vr-compositor/include/protocol.h"),
          protocol,
          {
            errorOnExist: true,
            force: false,
          },
        );
        await run("openxr-configure", "cmake", [
          "-S",
          layer,
          "-B",
          join(layer, "build"),
          "-G",
          "Visual Studio 17 2022",
          "-A",
          "x64",
        ]);
        await run("openxr-build", "cmake", [
          "--build",
          join(layer, "build"),
          "--config",
          "Release",
          "--target",
          "KikiVROverlay",
          "shmem_smoke",
        ]);
        await run("openxr-reader", "ctest", [
          "--test-dir",
          join(layer, "build"),
          "-C",
          "Release",
          "-R",
          "^shmem_smoke$",
          "--no-tests=error",
          "--output-on-failure",
        ]);
        report.openxrSdk = (
          await run("openxr-sdk-source", "git", [
            "-C",
            join(layer, "build/_deps/openxr_sdk-src"),
            "rev-parse",
            "HEAD",
          ])
        ).trim();
        for (const name of ["KikiVROverlay.dll", "shmem_smoke.exe"]) {
          const path = join(layer, "build/Release", name),
            bytes = readFileSync(path);
          assert(bytes.length > 0);
          const retained = `products/${name}`;
          cpSync(path, join(output, retained), {
            errorOnExist: true,
            force: false,
          });
          report.artifacts.push({
            name,
            retained,
            path,
            bytes: bytes.length,
            sha256: hash(bytes),
            profile: "Release",
          });
        }
      }
    }
    assert(
      report.smokes.length === (platform === "linux" ? 2 : 3) &&
        report.smokes.every((s) => s.success === true),
      "Missing/failed Release startup or cleanup proof",
    );
    assert.equal(
      await run("tracked-output-drift", "git", ["diff", "--name-only"]),
      "",
      "Release changed tracked inputs",
    );
    report.completed = true;
    return report;
  } finally {
    report.finishedAt = new Date().toISOString();
    save();
  }
}

async function main() {
  const [platform, output] = process.argv.slice(2);
  if (platform === "windows") {
    assert.equal(process.platform, "win32");
    const result = spawnSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-NonInteractive",
        "-File",
        join(root, "scripts/windows-release-job.ps1"),
        "-OutputDirectory",
        resolve(output),
      ],
      { stdio: "inherit" },
    );
    assert(
      !result.error && result.status === 0,
      "Contained Windows Release workload failed",
    );
  } else {
    assert.equal(
      process.platform,
      platform === "apple"
        ? "darwin"
        : platform === "linux"
          ? "linux"
          : "win32",
    );
    await qualifyRelease(
      platform === "windows-worker" ? "windows" : platform,
      resolve(output),
    );
  }
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
)
  await main();
