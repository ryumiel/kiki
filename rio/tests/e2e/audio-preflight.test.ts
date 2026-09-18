import { spawn } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { isAbsolute, join, relative, resolve, sep } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { WebSocketServer } from "ws";

const fixture = "fixtures/audio-preflight/registration.fixture.ts";
const rioRoot = resolve(__dirname, "../..");
const vitestEntry = resolve(rioRoot, "node_modules/vitest/vitest.mjs");
const ephemeralRoot = resolve(rioRoot, "../.ephemeral");

type VitestReport = {
  numTotalTests?: number;
  numPassedTests?: number;
  numPendingTests?: number;
  success?: boolean;
  testResults?: Array<{
    assertionResults?: Array<{
      fullName?: string;
      status?: string;
    }>;
  }>;
};

let server: WebSocketServer;
let availableUrl = "";
let outputDir = "";

beforeAll(async () => {
  await mkdir(ephemeralRoot, { recursive: true });
  outputDir = await mkdtemp(join(ephemeralRoot, "audio-preflight-"));
  server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  await new Promise<void>((resolveListening, rejectListening) => {
    server.once("listening", resolveListening);
    server.once("error", rejectListening);
  });
  const address = server.address();
  if (!address || typeof address === "string")
    throw new Error("Audio preflight fixture did not bind a TCP port");
  availableUrl = `ws://127.0.0.1:${address.port}`;
});

afterAll(async () => {
  await new Promise<void>((resolveClose, rejectClose) =>
    server.close((error) => (error ? rejectClose(error) : resolveClose())),
  );
  await rm(outputDir, { recursive: true, force: true });
});

async function runFixture(
  mode: "available" | "missing-key" | "unreachable" | "direct-promise",
  url: string,
  key: string | undefined,
): Promise<VitestReport> {
  const reportPath = join(outputDir, `${mode}.json`);
  const configPath = join(outputDir, `${mode}.config.mts`);
  const fixtureRoot = resolve(__dirname, "fixtures");
  const fixturePath = resolve(__dirname, fixture);
  const fixtureRelative = relative(fixtureRoot, fixturePath);
  if (
    !fixtureRelative ||
    isAbsolute(fixtureRelative) ||
    fixtureRelative === ".." ||
    fixtureRelative.startsWith(`..${sep}`)
  )
    throw new Error("Audio preflight fixture escaped its owned directory");
  await writeFile(
    configPath,
    `export default { test: { include: [${JSON.stringify(relative(rioRoot, fixturePath).split(sep).join("/"))}], setupFiles: [] } };\n`,
    { flag: "wx" },
  );
  const output = await new Promise<{ code: number | null; stderr: string }>(
    (resolveChild, rejectChild) => {
      const child = spawn(
        process.execPath,
        [
          vitestEntry,
          "run",
          "--config",
          configPath,
          "--reporter=json",
          "--outputFile",
          reportPath,
        ],
        {
          cwd: rioRoot,
          env: {
            ...process.env,
            AUDIO_PREFLIGHT_MODE: mode,
            AUDIO_PREFLIGHT_URL: url,
            XAI_API_KEY: key,
          },
          stdio: ["ignore", "ignore", "pipe"],
        },
      );
      let stderr = "";
      const timer = setTimeout(() => {
        child.kill();
        rejectChild(new Error(`Audio preflight ${mode} fixture timed out`));
      }, 10_000);
      child.stderr.on("data", (chunk: Buffer) => {
        stderr += chunk.toString();
      });
      child.once("error", (error) => {
        clearTimeout(timer);
        rejectChild(error);
      });
      child.once("close", (code) => {
        clearTimeout(timer);
        resolveChild({ code, stderr });
      });
    },
  );
  expect(output.code, output.stderr).toBe(0);
  const report = JSON.parse(await readFile(reportPath, "utf8")) as VitestReport;
  expect(report.success).toBe(true);
  return report;
}

function namedStatuses(report: VitestReport): Array<[string, string]> {
  return (report.testResults ?? []).flatMap((result) =>
    (result.assertionResults ?? []).map((assertion) => [
      assertion.fullName ?? "",
      assertion.status ?? "",
    ]),
  );
}

describe("audio preflight registration", () => {
  it("runs the available fixture only after its local transport probe resolves", async () => {
    const report = await runFixture("available", availableUrl, "fixture-key");
    expect(report.numTotalTests).toBe(1);
    expect(report.numPassedTests).toBe(1);
    expect(report.numPendingTests ?? 0).toBe(0);
    expect(namedStatuses(report)).toContainEqual([
      "audio preflight available body executes only for the available available fixture",
      "passed",
    ]);
  });

  it("collects missing-key and unreachable registrations as skipped", async () => {
    const missing = await runFixture("missing-key", availableUrl, undefined);
    const unreachable = await runFixture(
      "unreachable",
      "ws://127.0.0.1:1",
      "fixture-key",
    );
    for (const report of [missing, unreachable]) {
      expect(report.numTotalTests).toBe(1);
      expect(report.numPassedTests ?? 0).toBe(0);
      expect(report.numPendingTests).toBe(1);
      expect(namedStatuses(report)[0]?.[1]).toBe("skipped");
    }
  });

  it("proves direct Promise registration is a skipped counterexample", async () => {
    const report = await runFixture(
      "direct-promise",
      availableUrl,
      "fixture-key",
    );
    expect(report.numPassedTests).toBe(1);
    expect(report.numPendingTests).toBe(1);
    expect(namedStatuses(report)).toEqual([
      [
        "audio preflight direct-Promise counterexample body is skipped because the unresolved false Promise is truthy",
        "skipped",
      ],
      [
        "audio preflight awaited false body executes after awaiting availability",
        "passed",
      ],
    ]);
  });
});
