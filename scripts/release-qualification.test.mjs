import assert from "node:assert/strict";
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
import { qualifyRelease, releaseArtifacts } from "./release-qualification.mjs";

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
        calls.includes("ios-app") && calls.includes("release-native-lifecycle"),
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

for (const failedSmoke of [false, true]) {
  test(`Linux Release preserves explicit portable features and actual product smokes (${failedSmoke ? "failure" : "success"})`, async (t) => {
    const allocation = mkdtempSync(join(tmpdir(), "kiki-linux-release-"));
    t.after(() => rmSync(allocation, { recursive: true, force: true }));
    const output = join(allocation, "attempt"),
      smoked = [];
    const run = async (name, _command, args, env) => {
      if (name === "checkout") return "a".repeat(40);
      if (["cli-headless", "core-library"].includes(name)) {
        assert(
          args.includes("--release") &&
            args.includes("--locked") &&
            args.includes("--no-default-features"),
        );
        assert.equal(
          args[args.indexOf("--target") + 1],
          "x86_64-unknown-linux-gnu",
        );
        const products =
          name === "core-library"
            ? ["kiki_core"]
            : ["kiki-cli", "kiki-headless"];
        return (
          products
            .map((product) => {
              const path = join(
                env.CARGO_TARGET_DIR,
                "x86_64-unknown-linux-gnu/release",
                product,
              );
              mkdirSync(dirname(path), { recursive: true });
              writeFileSync(path, "product");
              return JSON.stringify({
                reason: "compiler-artifact",
                package_id: product,
                target: {
                  name: product,
                  kind: [product === "kiki_core" ? "lib" : "bin"],
                },
                profile: { test: false, opt_level: "3" },
                executable: product === "kiki_core" ? null : path,
                filenames: [path],
                features: [],
              });
            })
            .join("\n") +
          `\n${JSON.stringify({ reason: "build-finished", success: true })}`
        );
      }
      return "";
    };
    const smoke = async (input) => {
      assert.equal(
        input.executable,
        join(output, "target/x86_64-unknown-linux-gnu/release", input.name),
      );
      smoked.push(input.name);
      if (failedSmoke) throw new Error("injected native startup failure");
      return {
        name: input.name,
        success: true,
        authenticatedReadiness: true,
        cleanup: "owned group absent",
      };
    };
    const result = qualifyRelease("linux", output, { run, smoke });
    if (failedSmoke) await assert.rejects(result, /injected/);
    else {
      const report = await result;
      assert(report.completed);
      assert.deepEqual(smoked, ["kiki-cli", "kiki-headless"]);
    }
    assert.equal(
      JSON.parse(readFileSync(join(output, "report.json"), "utf8")).completed,
      !failedSmoke,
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
