import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const manifest = JSON.parse(
  readFileSync(new URL("../package.json", import.meta.url), "utf8"),
);
const expectedNode = manifest.volta.node;
const expectedNpm = /^npm@(\d+\.\d+\.\d+)$/.exec(manifest.packageManager)?.[1];
if (!expectedNpm)
  throw new Error("packageManager must declare an exact npm release");
if (process.versions.node !== expectedNode) {
  throw new Error(
    `Node ${process.versions.node} differs from the declared baseline ${expectedNode}; use package.json volta.node before validation`,
  );
}
if (!process.env.npm_execpath) {
  throw new Error("Run this check with npm run validate:toolchain");
}
const actualNpm = execFileSync(
  process.execPath,
  [process.env.npm_execpath, "--version"],
  {
    encoding: "utf8",
  },
).trim();
if (actualNpm !== expectedNpm) {
  throw new Error(
    `npm ${actualNpm} differs from the declared baseline ${expectedNpm}; use package.json packageManager before validation`,
  );
}
console.log(`Build inputs: Node ${process.versions.node}; npm ${actualNpm}`);
