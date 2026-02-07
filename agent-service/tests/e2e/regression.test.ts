/**
 * Mode 3: Regression Harness
 *
 * Combines Mode 1 (IPC chain) and Mode 2 (xAI intent recognition) into
 * a single data-driven test suite loaded from YAML scenario files.
 *
 * For each test case:
 *   1. IPC phase — validates tool_request → tool_response round-trip
 *   2. xAI phase — validates voice → intent recognition (if case has "xai" mode)
 *
 * Jester intents are IPC-only (no xAI tool definition exists).
 * All cases run to completion — no fail-fast.
 */
import { it, expect, beforeAll, afterAll, describe } from "vitest";
import { checkCoreConnectivity, checkXaiApiKey } from "./utils/preflight";
import { WsTestClient } from "./utils/ws-test-client";
import { XaiTestClient, type FunctionCallResult } from "./utils/xai-test-client";
import { loadScenario } from "./utils/yaml-loader";
import {
  CONTRACT_VERSION,
  BLOCKED_REASONS,
  type Intent,
  type ToolResponse,
} from "../../src/contracts/index";

const SCENARIO_FILE = "core-subset.yaml";
const scenario = loadScenario(SCENARIO_FILE);

const regressionCases = scenario.test_cases.filter((tc) =>
  tc.modes.includes("regression"),
);

const JESTER_SKIP_REASON =
  "No Jester tool in NAVAL_AVIATION_TOOLS — IPC only";

type PhaseResult = {
  caseName: string;
  phase: "ipc" | "xai";
  passed: boolean;
  skipped: boolean;
  skipReason?: string;
  error?: string;
  latencyMs?: number;
};

const results: PhaseResult[] = [];

function recordResult(r: PhaseResult): void {
  results.push(r);
  const status = r.skipped ? "SKIP" : r.passed ? "PASS" : "FAIL";
  const parts = [`[regression] ${status}`, `${r.caseName}`, `phase=${r.phase}`];
  if (r.latencyMs !== undefined) parts.push(`latency=${r.latencyMs}ms`);
  if (r.skipReason) parts.push(`reason="${r.skipReason}"`);
  if (r.error) parts.push(`error="${r.error}"`);
  console.log(parts.join(" | "));
}

describe("Mode 3: Regression Harness", () => {
  let wsClient: WsTestClient | null = null;
  let xaiClient: XaiTestClient | null = null;
  let coreAvailable = false;
  let xaiAvailable = false;

  beforeAll(async () => {
    coreAvailable = await checkCoreConnectivity();
    xaiAvailable = checkXaiApiKey();

    if (coreAvailable) {
      wsClient = new WsTestClient();
      await wsClient.connect();
    } else {
      console.log(
        "[regression] Core unavailable — IPC phases will be skipped",
      );
    }

    if (xaiAvailable) {
      xaiClient = new XaiTestClient();
      await xaiClient.connect();
    } else {
      console.log(
        "[regression] XAI_API_KEY not set — xAI phases will be skipped",
      );
    }
  }, 60_000);

  afterAll(() => {
    wsClient?.disconnect();
    xaiClient?.disconnect();

    const total = results.length;
    const passed = results.filter((r) => r.passed && !r.skipped).length;
    const failed = results.filter((r) => !r.passed && !r.skipped).length;
    const skipped = results.filter((r) => r.skipped).length;

    console.log("\n========================================");
    console.log("  REGRESSION SUMMARY");
    console.log("========================================");
    console.log(`  Total phases : ${total}`);
    console.log(`  Passed       : ${passed}/${total - skipped}`);
    console.log(`  Failed       : ${failed}`);
    console.log(`  Skipped      : ${skipped}`);
    console.log("========================================\n");
  });

  for (const tc of regressionCases) {
    const isJester = tc.expected_intent.startsWith("JESTER.");
    const hasXaiMode = tc.modes.includes("xai");

    describe(tc.name, () => {
      it(
        "IPC phase",
        async () => {
          if (!coreAvailable) {
            recordResult({
              caseName: tc.name,
              phase: "ipc",
              passed: false,
              skipped: true,
              skipReason: "Core unavailable",
            });
            return;
          }

          const intent = tc.expected_intent as Intent;
          const payload = tc.ipc_payload ?? {};

          const start = performance.now();
          const response: ToolResponse = await wsClient!.sendToolRequest(
            intent,
            payload,
          );
          const latencyMs = Math.round(performance.now() - start);

          expect(response.traceId).toBeDefined();
          expect(typeof response.traceId).toBe("string");
          expect(response.version).toBe(CONTRACT_VERSION);
          expect(typeof response.executed).toBe("boolean");

          if (response.executed === false) {
            expect(response.blockedReason).toBeDefined();
            expect(BLOCKED_REASONS).toContain(response.blockedReason);
          }

          recordResult({
            caseName: tc.name,
            phase: "ipc",
            passed: true,
            skipped: false,
            latencyMs,
          });
        },
        15_000,
      );

      if (!hasXaiMode || isJester) {
        it.skip(`xAI phase (${isJester ? JESTER_SKIP_REASON : "not in xai mode"})`, () => {
          recordResult({
            caseName: tc.name,
            phase: "xai",
            passed: false,
            skipped: true,
            skipReason: isJester
              ? JESTER_SKIP_REASON
              : "Case not configured for xAI mode",
          });
        });
      } else {
        it(
          "xAI phase",
          async () => {
            if (!xaiAvailable) {
              recordResult({
                caseName: tc.name,
                phase: "xai",
                passed: false,
                skipped: true,
                skipReason: "XAI_API_KEY not set",
              });
              return;
            }

            const start = Date.now();
            const result: FunctionCallResult =
              await xaiClient!.sendTextAndWaitForFunctionCall(tc.input_text);
            const latencyMs = Date.now() - start;

            expect(result.name).toBe(tc.expected_function);

            if (tc.expected_args) {
              for (const [key, value] of Object.entries(tc.expected_args)) {
                expect(result.args[key]).toBe(value);
              }
            }

            recordResult({
              caseName: tc.name,
              phase: "xai",
              passed: true,
              skipped: false,
              latencyMs,
            });
          },
          30_000,
        );
      }
    });
  }
});
