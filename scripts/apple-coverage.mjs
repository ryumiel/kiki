import assert from "node:assert/strict";
import {
  collectWorkspaceFeatures,
  validateDesktopExecution,
} from "./ci-coverage.mjs";

// These are the arguments actually passed to Cargo, independently of ownership
// expectations. Keep the explicit target even on an ARM64 macOS host.
export const desktopTestBuildArgs = Object.freeze([
  "test",
  "--locked",
  "-p",
  "kiki-desktop",
  "--bin",
  "kiki-desktop",
  "--target",
  "aarch64-apple-darwin",
  "--no-default-features",
  "--no-run",
  "--message-format=json",
]);

export function validateDesktopCoverage(context, evidence, expectedCheckout) {
  const {
    args,
    compilerMessages,
    checkout,
    inventory,
    outcomes,
    listing,
    output,
  } = evidence;
  assert.deepEqual(
    args,
    desktopTestBuildArgs,
    "Unsupported desktop test invocation",
  );
  const packageName = args[args.indexOf("-p") + 1];
  const binary = args[args.indexOf("--bin") + 1];
  const pkg = context.metadata.packages.find((p) => p.name === packageName);
  assert(pkg, "Selected package missing from actual metadata");
  const artifacts = compilerMessages
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const tested = artifacts.filter(
    (a) =>
      a.reason === "compiler-artifact" &&
      a.package_id === pkg.id &&
      a.profile?.test &&
      a.executable,
  );
  assert.equal(
    tested.length,
    1,
    "Expected one selected compiler test artifact",
  );
  const artifact = tested[0];
  assert.equal(
    artifact.target.name,
    binary,
    "Compiler test target differs from invocation",
  );
  const target = pkg.targets.find(
    (t) =>
      t.name === artifact.target.name &&
      JSON.stringify(t.kind) === JSON.stringify(artifact.target.kind),
  );
  assert(target, "Compiler target missing from actual metadata");
  assert.equal(
    artifact.target.test,
    target.test,
    "Compiler test policy differs from metadata",
  );
  assert.equal(
    artifact.target.doctest,
    target.doctest,
    "Compiler doctest policy differs from metadata",
  );
  assert.deepEqual(
    artifact.target["required-features"] ?? [],
    target["required-features"] ?? [],
    "Compiler required features differ from metadata",
  );
  const actual = {
    checkout,
    target: args[args.indexOf("--target") + 1],
    packages: [packageName],
    defaultFeatures: !args.includes("--no-default-features"),
    enabledFeatures: [], // The validated invocation has no --features option.
    profile: "test", // `cargo test` plus the compiler's test=true record above.
    cargoTargets: [
      {
        package: packageName,
        kind: artifact.target.kind,
        name: artifact.target.name,
        test: target.test,
        doctest: target.doctest,
        requiredFeatures: target["required-features"] ?? [],
      },
    ],
    resolvedWorkspaceFeatures: collectWorkspaceFeatures(
      compilerMessages,
      context.metadata,
    ),
    suites: [
      {
        obligation: "apple-macos-desktop-tests",
        kind: "rust-tests",
        inventory,
        outcomes,
        listing,
        output,
      },
    ],
  };
  return {
    actual,
    guard: validateDesktopExecution(context, actual, expectedCheckout),
  };
}
