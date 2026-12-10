import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, expect, it, vi } from "vitest";

const cargo = vi.hoisted(() => ({ spawnSync: vi.fn() }));
vi.mock("node:child_process", async (original) => ({
  ...(await original<typeof import("node:child_process")>()),
  spawnSync: cargo.spawnSync,
}));
const directories: string[] = [];
afterEach(() => {
  vi.unstubAllEnvs();
  vi.resetModules();
  cargo.spawnSync.mockReset();
  for (const directory of directories.splice(0))
    rmSync(directory, { recursive: true, force: true });
});
function fixture() {
  const directory = mkdtempSync(path.join(tmpdir(), "kiki-peer-capture-"));
  directories.push(directory);
  const binary = path.join(directory, "synthetic-peer");
  writeFileSync(binary, "inert fixture; never executed");
  const artifact = {
    reason: "compiler-artifact",
    package_id: "synthetic-workspace#kiki-desktop@0.1.0",
    target: { name: "kiki-desktop", kind: ["bin"] },
    profile: { test: true },
    features: [],
    filenames: [binary],
    executable: binary,
  };
  const stdout = `${JSON.stringify(artifact)}\n${JSON.stringify({ reason: "build-finished", success: true })}\n`;
  vi.stubEnv("KIKI_APPLE_BUILD_CAPTURE_DIR", directory);
  vi.stubEnv("KIKI_APPLE_BUILD_CAPTURE_CHECKOUT", "a".repeat(40));
  vi.stubEnv("KIKI_APPLE_BUILD_CAPTURE_HOST", "aarch64-apple-darwin");
  cargo.spawnSync.mockReturnValue({
    status: 0,
    signal: null,
    error: undefined,
    stdout,
    stderr: "synthetic compiler note\n",
  });
  return { directory, binary, stdout };
}
it("retains the one existing Cargo invocation and selected peer without another build or peer launch", async () => {
  const { directory, binary, stdout } = fixture();
  const { builtBinary } = await import("../../../scripts/native-build");
  const args = [
    "test",
    "-p",
    "kiki-desktop",
    "--bin",
    "kiki-desktop",
    "--no-default-features",
    "--no-run",
  ];
  expect(builtBinary(args, "kiki-desktop")).toBe(binary);
  expect(cargo.spawnSync).toHaveBeenCalledTimes(1);
  const receipt = JSON.parse(
    readFileSync(path.join(directory, "kiki-desktop.build.json"), "utf8"),
  );
  expect(receipt.invocation.command).toEqual([
    "cargo",
    ...args,
    "--locked",
    "--message-format=json",
  ]);
  expect(receipt.invocation.command).not.toContain("--target");
  expect(receipt.invocation.checkout).toBe("a".repeat(40));
  expect(receipt.invocation.host).toBe("aarch64-apple-darwin");
  expect(receipt.selectedExecutable).toBe(binary);
  expect(receipt.compilerArtifactCount).toBe(1);
  expect(
    readFileSync(path.join(directory, "kiki-desktop.stdout.log"), "utf8"),
  ).toBe(stdout);
  expect(receipt).not.toHaveProperty("laneQualified");
});
it("invalid capture context rejects before Cargo can run", async () => {
  fixture();
  vi.stubEnv("KIKI_APPLE_BUILD_CAPTURE_CHECKOUT", "");
  const { builtBinary } = await import("../../../scripts/native-build");
  expect(() => builtBinary(["test"], "kiki-desktop")).toThrow(
    "Current checkout required",
  );
  expect(cargo.spawnSync).not.toHaveBeenCalled();
});
it("failed compilation retains raw output but supplies no successful build receipt", async () => {
  const { directory } = fixture();
  cargo.spawnSync.mockReturnValue({
    status: 1,
    signal: null,
    stdout: "partial output",
    stderr: "compile failed",
  });
  const { builtBinary } = await import("../../../scripts/native-build");
  expect(() => builtBinary(["test"], "kiki-desktop")).toThrow("build failed");
  expect(
    readFileSync(path.join(directory, "kiki-desktop.stdout.log"), "utf8"),
  ).toBe("partial output");
  expect(existsSync(path.join(directory, "kiki-desktop.build.json"))).toBe(
    false,
  );
  expect(cargo.spawnSync).toHaveBeenCalledTimes(1);
});
it("ambiguous executable artifacts cannot be used by a journey", async () => {
  const { directory, stdout } = fixture();
  const artifact = stdout.split("\n")[0];
  cargo.spawnSync.mockReturnValue({
    status: 0,
    signal: null,
    stdout: `${artifact}\n${stdout}`,
    stderr: "",
  });
  const { builtBinary } = await import("../../../scripts/native-build");
  expect(() => builtBinary(["test"], "kiki-desktop")).toThrow("ambiguous");
  expect(existsSync(path.join(directory, "kiki-desktop.build.json"))).toBe(
    false,
  );
});
