import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const desktop = join(root, "desktop");
const results = join(desktop, "test-results/qualification");
await mkdir(results, { recursive: true });
const microphone =
  "opens the scoped microphone Settings action without starting capture";
async function run(
  name,
  { failure, occupied = false, scenario = "should display version tag" } = {},
) {
  const reportPath = join(results, `${name}.json`);
  const args = [
    join(desktop, "node_modules/playwright/cli.js"),
    "test",
    "--config",
    "e2e/browser.config.ts",
    "--grep",
    scenario,
    "--output",
    join(results, name),
  ];
  let log = "";
  const code = await new Promise((resolve, reject) => {
    const child = spawn(process.execPath, args, {
      cwd: desktop,
      env: {
        ...process.env,
        KIKI_E2E_INJECT_FAILURE: failure ?? "",
        PLAYWRIGHT_JSON_OUTPUT_FILE: reportPath,
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    child.stdout.on("data", (data) => {
      log += data;
    });
    child.stderr.on("data", (data) => {
      log += data;
    });
    child.once("error", reject);
    child.once("close", resolve);
  });
  await writeFile(join(results, `${name}.log`), log);
  if (occupied) {
    if (code === 0 || !log.includes("already used"))
      throw new Error(
        `${name}: occupied server was accepted or failed for another reason`,
      );
    return;
  }
  const report = JSON.parse(await readFile(reportPath, "utf8"));
  const specs = report.suites.flatMap((file) =>
    file.suites.flatMap((suite) => suite.specs),
  );
  assert.deepEqual(
    specs.map((spec) => spec.title),
    [scenario],
    name,
  );
  const attempts = specs[0].tests.flatMap((test) => test.results);
  assert.equal(attempts.length, 1, name);
  const [attempt] = attempts;
  assert.equal(attempt.status, failure ? "failed" : "passed", name);
  const attachment = attempt.attachments.find(
    ({ name }) => name === "browser-fixture-diagnostics",
  );
  assert.ok(attachment?.body, `${name}: missing fixture diagnostics`);
  const command = "unmodeled_qualification_command";
  assert.deepEqual(
    JSON.parse(Buffer.from(attachment.body, "base64").toString("utf8")),
    {
      unexpected: failure === "unknown-command" ? [command] : [],
      pageErrors: [],
    },
    name,
  );
  if (failure) {
    if (code === 0 || report.stats.unexpected !== 1)
      throw new Error(`${name}: intentional failure did not reach the result`);
    const expected =
      failure === "teardown"
        ? "Intentional browser fixture teardown failure"
        : "Every fixture command must be explicitly modeled";
    const message = attempt.errors[0]?.message;
    if (
      attempt.errors.length !== 1 ||
      !message?.includes(expected) ||
      (failure === "unknown-command" && !message.includes(command))
    )
      throw new Error(`${name}: failed for a different reason`);
  } else if (code !== 0 || report.stats.expected !== 1)
    throw new Error(`${name}: positive control failed`);
  const files = await readdir(join(results, name), { recursive: true });
  const traces = files.filter((file) => file.endsWith("trace.zip"));
  if (!traces.length) throw new Error(`${name}: missing attempt trace`);
  for (const trace of traces) {
    const bytes = await readFile(join(results, name, trace));
    if (
      bytes.length <= 22 ||
      bytes.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06])) <
        Math.max(0, bytes.length - 65557)
    )
      throw new Error(`${name}: incomplete trace archive`);
  }
}
await run("positive-control");
await run("unknown-command", { failure: "unknown-command" });
await run("navigation-positive-control", { scenario: microphone });
await run("navigation-unknown-command", {
  scenario: microphone,
  failure: "unknown-command",
});
await run("teardown-failure", { failure: "teardown" });
const server = createServer((_request, response) => {
  response.end("foreign server");
});
await new Promise((resolve, reject) => {
  server.once("error", reject);
  server.listen(1430, "127.0.0.1", resolve);
});
try {
  await run("occupied-endpoint", { occupied: true });
  if (!server.listening) throw new Error("Foreign server was stopped");
} finally {
  await new Promise((resolve) => server.close(resolve));
}
await writeFile(
  join(results, "summary.json"),
  JSON.stringify(
    {
      platform: process.platform,
      cases: [
        "positive-control",
        "unknown-command",
        "navigation-positive-control",
        "navigation-unknown-command",
        "teardown-failure",
        "occupied-endpoint",
      ],
      result: "passed",
      scope: "browser fixture only; no native execution claim",
    },
    null,
    2,
  ),
);
console.log(
  "Browser qualification controls passed: clean and injected version and microphone cases, teardown failure, occupied endpoint; traces retained.",
);
