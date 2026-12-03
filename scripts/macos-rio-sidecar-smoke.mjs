import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { accessSync, constants, lstatSync } from "node:fs";
import { join } from "node:path";

const app = process.argv[2];
assert(app, "Pass the built Kiki.app path");
const sidecar = join(app, "Contents/MacOS/kiki-rio");
assert(
  lstatSync(sidecar).isFile(),
  `Expected a regular Rio sidecar: ${sidecar}`,
);
accessSync(sidecar, constants.X_OK);

const architecture = { arm64: "arm64", x64: "x86_64" }[process.arch];
assert(
  process.platform === "darwin" && architecture,
  "Use a supported macOS architecture",
);
execFileSync("/usr/bin/lipo", ["-verify_arch", architecture, sidecar], {
  timeout: 5_000,
  stdio: "inherit",
});

const versionOutput = execFileSync("go", ["version", sidecar], {
  encoding: "utf8",
  timeout: 5_000,
}).trimEnd();
const versionPrefix = `${sidecar}: `;
assert(
  versionOutput.startsWith(versionPrefix) &&
    versionOutput.length > versionPrefix.length,
  "Packaged Rio Go build version missing",
);
console.error(
  `Packaged Rio Go build version: ${versionOutput.slice(versionPrefix.length)}`,
);

const args = [
  "-isolated",
  "-provider",
  "deterministic",
  "-listen",
  "127.0.0.1:0",
];
const child = spawn(sidecar, args, { stdio: ["ignore", "pipe", "inherit"] });
let output = "";
let address;
let timedOut = false;
const timeout = setTimeout(() => {
  timedOut = true;
  child.kill("SIGKILL");
}, 10_000);
child.stdout.setEncoding("utf8");
child.stdout.on("data", (chunk) => {
  if (address) return;
  output += chunk;
  address = /^Kiki Rio v3 listening on (127\.0\.0\.1:[1-9]\d{0,4})\n/m.exec(
    output,
  )?.[1];
  if (address) child.kill("SIGTERM");
});
try {
  const [code, signal] = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("close", (code, signal) => resolve([code, signal]));
  });
  assert(!timedOut, "Packaged Rio startup or shutdown timed out");
  assert(
    address,
    "Packaged Rio did not announce an isolated loopback listener",
  );
  assert.equal(signal, null, "Packaged Rio terminated by signal");
  assert.equal(code, 0, "Packaged Rio did not shut down cleanly");
  console.log(
    JSON.stringify({
      command: [sidecar, ...args],
      architecture,
      address,
      exitCode: code,
    }),
  );
} finally {
  clearTimeout(timeout);
}
