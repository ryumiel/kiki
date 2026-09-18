import fs from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";

const fixturePath = path.resolve(
  __dirname,
  "../../../contracts/fixtures/unified-state-full.json",
);
const originalFixture = fs.existsSync(fixturePath)
  ? fs.readFileSync(fixturePath)
  : undefined;

// This helper does not exist yet: the failing test defines the required
// preparation contract before its implementation is added.
// eslint-disable-next-line @typescript-eslint/no-require-imports
const {
  prepareUnifiedStateFixture,
} = require("../../scripts/prepare-unified-state-fixture.cjs");

afterEach(() => {
  fs.rmSync(fixturePath, { force: true });
  if (originalFixture) {
    fs.writeFileSync(fixturePath, originalFixture);
  }
});

describe("unified-state fixture preparation", () => {
  it("rejects an invalid mode before it launches the generator", () => {
    let launches = 0;

    expect(() =>
      prepareUnifiedStateFixture({
        env: { KIKI_UNIFIED_STATE_FIXTURE_MODE: "invalid" },
        runCommand: () => {
          launches++;
          return { status: 0 };
        },
      }),
    ).toThrow(/KIKI_UNIFIED_STATE_FIXTURE_MODE/);
    expect(launches).toBe(0);
  });

  it("removes stale output when the generator fails", () => {
    fs.writeFileSync(fixturePath, '{"stale":true}\n');

    expect(() =>
      prepareUnifiedStateFixture({
        env: { KIKI_UNIFIED_STATE_FIXTURE_MODE: "generate" },
        runCommand: () => ({ status: 1 }),
      }),
    ).toThrow(/Failed to generate unified-state fixture/);
    expect(fs.existsSync(fixturePath)).toBe(false);
  });

  it("requires an artifact fixture before consumers can read it", () => {
    fs.rmSync(fixturePath, { force: true });

    expect(() =>
      prepareUnifiedStateFixture({
        env: { KIKI_UNIFIED_STATE_FIXTURE_MODE: "artifact" },
        runCommand: () => {
          throw new Error("artifact mode must not generate");
        },
      }),
    ).toThrow(/Artifact mode requires a readable unified-state fixture/);
  });

  it("does not generate or mutate a readable artifact fixture", () => {
    const artifact = '{"from":"artifact"}\n';
    fs.writeFileSync(fixturePath, artifact);
    let launches = 0;

    prepareUnifiedStateFixture({
      env: { KIKI_UNIFIED_STATE_FIXTURE_MODE: "artifact" },
      runCommand: () => {
        launches++;
        return { status: 0 };
      },
    });

    expect(launches).toBe(0);
    expect(fs.readFileSync(fixturePath, "utf8")).toBe(artifact);
  });
});
