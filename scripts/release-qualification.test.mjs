import assert from "node:assert/strict";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { qualifyRelease, releaseArtifacts } from "./release-qualification.mjs";

test("Windows Release staging preserves the canonical protocol for both OpenXR consumers", async (t) => {
  const allocation = mkdtempSync(join(tmpdir(), "kiki-openxr-stage-"));
  t.after(() => rmSync(allocation, { recursive: true, force: true }));
  const output = join(allocation, "attempt");
  let staged = false;
  const run = async (name, command, args, env) => {
    if (name === "checkout") return "a".repeat(40);
    const products = {
      "cli-headless": [
        ["kiki-cli", "bin"],
        ["kiki-headless", "bin"],
      ],
      "desktop-app": [["kiki-desktop", "bin"]],
      "vr-libraries": [
        ["kiki_vr", "lib"],
        ["kiki_vr_compositor", "lib"],
      ],
    }[name];
    if (products) {
      const records = products.map(([product, kind]) => {
        const path = join(
          env.CARGO_TARGET_DIR,
          "release",
          `${product}.${kind}`,
        );
        mkdirSync(dirname(path), { recursive: true });
        writeFileSync(path, "synthetic compiler product; never executed");
        return {
          reason: "compiler-artifact",
          package_id: product,
          target: { name: product, kind: [kind] },
          profile: { test: false, opt_level: "3" },
          executable: kind === "bin" ? path : null,
          filenames: [path],
          features: [],
        };
      });
      return [...records, { reason: "build-finished", success: true }]
        .map((record) => JSON.stringify(record))
        .join("\n");
    }
    if (name.endsWith("-startup")) {
      const diagnostics = args[args.indexOf("-Diagnostics") + 1];
      mkdirSync(diagnostics, { recursive: true });
      writeFileSync(join(diagnostics, "report.json"), '{"success":true}');
    }
    if (name === "openxr-configure") {
      assert.equal(command, "cmake");
      const layer = args[args.indexOf("-S") + 1];
      const wrapper = join(layer, "include/protocol.h");
      const include = readFileSync(wrapper, "utf8").match(/#include "([^"]+)"/);
      assert(include, "Layer wrapper must retain its canonical include");
      assert.deepEqual(
        readFileSync(resolve(dirname(wrapper), include[1])),
        readFileSync(
          new URL(
            "../crates/kiki-vr-compositor/include/protocol.h",
            import.meta.url,
          ),
        ),
        "Staging must preserve the canonical generated header bytes",
      );
      const cmake = readFileSync(join(layer, "CMakeLists.txt"), "utf8");
      for (const [target, consumer] of [
        ["KikiVROverlay", "src/quad_math.h"],
        ["shmem_smoke", "src/shmem_reader.h"],
      ]) {
        assert.match(
          readFileSync(join(layer, consumer), "utf8"),
          /#include "protocol.h"/,
        );
        assert.match(
          cmake,
          new RegExp(
            `target_include_directories\\(${target} PRIVATE\\s+\\$\\{CMAKE_CURRENT_SOURCE_DIR\\}/include`,
          ),
        );
      }
      staged = true;
      throw new Error(
        "stop after staging verification; no native command executed",
      );
    }
    return "";
  };
  await assert.rejects(
    qualifyRelease("windows", output, { run }),
    /stop after staging verification; no native command executed/,
  );
  assert(staged);
  assert.equal(
    JSON.parse(readFileSync(join(output, "report.json"))).completed,
    false,
  );
});

test("actual compiler products must exist inside the fresh release target and use optimized profile", (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-release-artifact-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const path = join(root, "release/tool");
  mkdirSync(dirname(path));
  writeFileSync(path, "binary");
  const record = {
    reason: "compiler-artifact",
    target: { name: "tool", kind: ["bin"] },
    profile: { test: false, opt_level: "3" },
    executable: path,
    filenames: [path],
    features: ["default"],
    package_id: "path+tool",
  };
  const required = [{ name: "tool", kind: "bin" }];
  const capture = (record) =>
    `${JSON.stringify(record)}\n${JSON.stringify({ reason: "build-finished", success: true })}`;
  assert.equal(releaseArtifacts(capture(record), required, root)[0].bytes, 6);
  for (const patch of [
    { executable: join(root, "missing") },
    { profile: { test: false, opt_level: "0" } },
    { target: { name: "other", kind: ["bin"] } },
    { executable: "/outside/tool" },
  ])
    assert.throws(() =>
      releaseArtifacts(capture({ ...record, ...patch }), required, root),
    );
  assert.throws(() => releaseArtifacts("", required, root));
});

for (const fault of [
  "none",
  "failed-build",
  "missing-artifact",
  "failed-sidecar",
  "failed-smoke",
  "incomplete-smoke",
]) {
  test(`Release orchestration ${fault} preserves diagnostics and fails closed`, async (t) => {
    const allocation = mkdtempSync(join(tmpdir(), "kiki-release-"));
    t.after(() => rmSync(allocation, { recursive: true, force: true }));
    const output = join(allocation, "attempt");
    const calls = [];
    const run = async (name, _executable, args, env) => {
      calls.push(name);
      assert.equal(env.CARGO_TARGET_DIR, join(output, "target"));
      if (name === "checkout") return "a".repeat(40);
      if (name === "release-macos-rio-sidecar") {
        assert.equal(
          args[1],
          join(env.CARGO_TARGET_DIR, "release/bundle/macos/Kiki.app"),
        );
        if (fault === "failed-sidecar") throw new Error("sidecar check failed");
      }
      if (name === "release-native-lifecycle") {
        if (fault === "failed-smoke") throw new Error("injected smoke failure");
        return JSON.stringify(
          Array.from({ length: fault === "incomplete-smoke" ? 2 : 3 }, () => ({
            success: true,
          })),
        );
      }
      if (
        ["cli-headless", "desktop-app", "ios-library-test", "ios-app"].includes(
          name,
        )
      ) {
        if (fault === "failed-build")
          throw new Error("injected compiler failure");
        assert(!args.includes("--debug"));
        if (name === "desktop-app") {
          assert.deepEqual(args, [
            "run",
            "--prefix",
            "desktop",
            "bundle:macos",
            "--",
            "--bundles",
            "app",
            "--no-sign",
            "--",
            "--locked",
            "--message-format=json",
          ]);
        }
        if (name === "ios-app") assert(args.includes("--archive-only"));
        const names =
          name === "cli-headless"
            ? ["kiki-cli", "kiki-headless"]
            : name === "desktop-app"
              ? ["kiki-desktop"]
              : ["kiki_desktop_lib"];
        return (
          names
            .map((product) => {
              const path = join(
                env.CARGO_TARGET_DIR,
                "release",
                `${name}-${product}`,
              );
              mkdirSync(dirname(path), { recursive: true });
              if (fault !== "missing-artifact")
                writeFileSync(path, "compiled artifact");
              return JSON.stringify({
                reason: "compiler-artifact",
                target: {
                  name: product,
                  kind: [product === "kiki_desktop_lib" ? "staticlib" : "bin"],
                },
                profile: { test: name === "ios-library-test", opt_level: "3" },
                executable: path,
                filenames: [path],
                features: [],
                package_id: product,
              });
            })
            .join("\n") +
          `\n${JSON.stringify({ reason: "build-finished", success: true })}`
        );
      }
      return "";
    };
    const result = qualifyRelease("apple", output, { run });
    if (fault === "none") {
      const report = await result;
      assert.equal(report.completed, true);
      assert.equal(report.artifacts.length, 5);
      assert(
        calls.includes("ios-app") &&
          calls.includes("release-native-lifecycle") &&
          calls.indexOf("release-macos-rio-sidecar") >
            calls.indexOf("desktop-app") &&
          calls.indexOf("release-macos-rio-sidecar") <
            calls.indexOf("release-native-lifecycle"),
      );
      await assert.rejects(qualifyRelease("apple", output, { run }), /EEXIST/);
    } else await assert.rejects(result);
    const retained = JSON.parse(
      readFileSync(join(output, "report.json"), "utf8"),
    );
    assert.equal(retained.completed, fault === "none");
    assert(retained.steps.length > 0);
  });
}

for (const fault of [
  "none",
  "smoke",
  "checkout",
  "profile",
  "target",
  "receipt",
]) {
  test(`Linux Release reuses portable product custody and matching lifecycle (${fault})`, async (t) => {
    const allocation = mkdtempSync(join(tmpdir(), "kiki-linux-release-"));
    t.after(() => rmSync(allocation, { recursive: true, force: true }));
    const output = join(allocation, "attempt");
    let verified = false;
    const run = async (name, command, args, env) => {
      if (name === "checkout") return "a".repeat(40);
      if (name === "portable-release") {
        assert.equal(command, process.execPath);
        assert.equal(
          args[0],
          fileURLToPath(
            new URL("./linux-release-portable.mjs", import.meta.url),
          ),
        );
        assert.equal(args[1], join(output, "portable"));
        assert.equal(
          env.KIKI_PORTABLE_PRODUCTS_MANIFEST,
          join(output, "portable-products.json"),
        );
        if (fault === "smoke")
          throw new Error("injected native startup failure");
        return JSON.stringify({
          checkout: (fault === "checkout" ? "b" : "a").repeat(40),
          profile: fault === "profile" ? "dev" : "release",
          target:
            fault === "target"
              ? "aarch64-apple-darwin"
              : "x86_64-unknown-linux-gnu",
          records: ["kiki-cli", "kiki-headless"].map((name) => ({
            name,
            success: true,
          })),
        });
      }
      if (name === "core-library") {
        assert(
          args.includes("--release") &&
            args.includes("--locked") &&
            args.includes("--no-default-features"),
        );
        assert.equal(
          args[args.indexOf("--target") + 1],
          "x86_64-unknown-linux-gnu",
        );
        const path = join(
          env.CARGO_TARGET_DIR,
          "x86_64-unknown-linux-gnu/release/kiki_core",
        );
        mkdirSync(dirname(path), { recursive: true });
        writeFileSync(path, "core");
        return (
          JSON.stringify({
            reason: "compiler-artifact",
            package_id: "core",
            target: { name: "kiki_core", kind: ["lib"] },
            profile: { test: false, opt_level: "3" },
            executable: null,
            filenames: [path],
            features: [],
          }) +
          "\n" +
          JSON.stringify({ reason: "build-finished", success: true })
        );
      }
      assert.notEqual(
        name,
        "cli-headless",
        "Linux must use the shared portable producer",
      );
      return "";
    };
    const verifyPortableProducts = ({ env, profile }) => {
      assert.equal(profile, "release");
      verified = true;
      if (fault === "receipt")
        throw new Error("injected stale portable receipt");
      return ["kiki-cli", "kiki-headless"].map((name) => {
        const executable = join(
          env.CARGO_TARGET_DIR,
          "x86_64-unknown-linux-gnu/release",
          name,
        );
        writeFileSync(executable, "product");
        return {
          name,
          executable,
          packageId: name,
          features: [],
          optLevel: "3",
          sha256: "fixture-digest",
        };
      });
    };
    const result = qualifyRelease("linux", output, {
      run,
      verifyPortableProducts,
    });
    if (fault !== "none") await assert.rejects(result);
    else {
      const report = await result;
      assert(report.completed && verified);
      assert.equal(report.artifacts.length, 3);
      assert.deepEqual(
        report.smokes.map((record) => record.name),
        ["kiki-cli", "kiki-headless"],
      );
    }
    assert.equal(
      JSON.parse(readFileSync(join(output, "report.json"), "utf8")).completed,
      fault === "none",
    );
  });
}

for (const platform of ["windows", "linux"]) {
  test(`${platform} fresh workflow layout allocates parents but refuses a reused release leaf`, async (t) => {
    const runnerTemp = mkdtempSync(join(tmpdir(), "kiki-release-layout-"));
    t.after(() => rmSync(runnerTemp, { recursive: true, force: true }));
    const output = join(runnerTemp, `${platform}-qualification`, "release");
    let commands = 0;
    const run = async () => {
      commands++;
      throw new Error("injected first native command failure");
    };
    await assert.rejects(
      qualifyRelease(platform, output, { run }),
      /injected first native command failure/,
    );
    assert.equal(commands, 1, "Fresh layout must reach the owned command");
    const reportPath = join(output, "report.json");
    const evidence = readFileSync(reportPath);
    assert.equal(JSON.parse(evidence).completed, false);
    const sentinel = join(output, "previous-attempt.txt");
    writeFileSync(sentinel, "retain failed attempt");
    await assert.rejects(qualifyRelease(platform, output, { run }), {
      code: "EEXIST",
    });
    assert.equal(
      commands,
      1,
      "Existing release output must refuse before commands",
    );
    assert.deepEqual(readFileSync(reportPath), evidence);
    assert.equal(readFileSync(sentinel, "utf8"), "retain failed attempt");
  });
}
