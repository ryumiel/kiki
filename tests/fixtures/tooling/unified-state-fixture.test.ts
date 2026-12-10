import { createHash } from "node:crypto";
import path from "node:path";
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-require-imports
const {
  prepareUnifiedStateFixture,
  unifiedStateFixturePath,
} = require("../../../scripts/prepare-unified-state-fixture.cjs");
const repositoryRoot = path.dirname(
  path.dirname(path.dirname(unifiedStateFixturePath)),
);

const createFixtureFileSystem = (initialContents?: string) => {
  let contents = initialContents;

  const requireFixturePath = (filePath: string) => {
    if (filePath !== unifiedStateFixturePath) {
      throw new Error(`unexpected fixture path: ${filePath}`);
    }
  };

  const missingFixture = () => {
    const error = new Error("ENOENT: fixture is absent");
    Object.assign(error, { code: "ENOENT" });
    return error;
  };

  return {
    fileSystem: {
      constants: { R_OK: 4 },
      statSync(filePath: string) {
        requireFixturePath(filePath);
        if (contents === undefined) throw missingFixture();
        return { isFile: () => true };
      },
      accessSync(filePath: string) {
        requireFixturePath(filePath);
        if (contents === undefined) throw missingFixture();
      },
      rmSync(filePath: string) {
        requireFixturePath(filePath);
        contents = undefined;
      },
    },
    contents: () => contents,
  };
};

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
    const fixture = createFixtureFileSystem('{"stale":true}\n');
    const launches: { command: string; args: string[] }[] = [];

    expect(() =>
      prepareUnifiedStateFixture({
        env: { KIKI_UNIFIED_STATE_FIXTURE_MODE: "generate" },
        fileSystem: fixture.fileSystem,
        runCommand: (
          command: string,
          args: string[],
          options: { env: NodeJS.ProcessEnv },
        ) => {
          expect(options.env.KIKI_UNIFIED_STATE_FIXTURE_OUTPUT).toBe(
            unifiedStateFixturePath,
          );
          launches.push({ command, args });
          return { status: 1 };
        },
      }),
    ).toThrow(/Failed to generate unified-state fixture/);
    expect(launches).toHaveLength(1);
    expect(launches[0].command).toBe("cargo");
    expect(launches[0].args.slice(0, launches[0].args.indexOf("--"))).toContain(
      "--locked",
    );
    expect(fixture.contents()).toBeUndefined();
  });

  it("rejects successful generation that leaves no output instead of reusing stale data", () => {
    const fixture = createFixtureFileSystem('{"stale":true}\n');

    expect(() =>
      prepareUnifiedStateFixture({
        env: { KIKI_UNIFIED_STATE_FIXTURE_MODE: "generate" },
        fileSystem: fixture.fileSystem,
        runCommand: () => ({ status: 0 }),
      }),
    ).toThrow(`from ${repositoryRoot}.`);
    expect(fixture.contents()).toBeUndefined();
  });

  it("reuses only the fixture produced by the current aggregate run", () => {
    const fixture = path.join(
      repositoryRoot,
      "target",
      "private",
      "fixture.json",
    );
    let bytes = Buffer.from('{"fixture":"current"}');
    const digest = createHash("sha256").update(bytes).digest("hex");
    const env = {
      KIKI_UNIFIED_STATE_FIXTURE_MODE: "local-validation",
      KIKI_LOCAL_UNIFIED_STATE_FIXTURE: fixture,
      KIKI_LOCAL_UNIFIED_STATE_FIXTURE_SHA256: digest,
    };
    const options = {
      env,
      fileSystem: {
        lstatSync: () => ({ isFile: () => true }),
        readFileSync: (input: string) => {
          expect(input).toBe(fixture);
          return bytes;
        },
      },
      runCommand: () => {
        throw new Error("local validation must not regenerate");
      },
    };

    expect(prepareUnifiedStateFixture(options)).toBe(fixture);
    bytes = Buffer.from('{"fixture":"another-run"}');
    expect(() => prepareUnifiedStateFixture(options)).toThrow(
      /digest mismatch/,
    );
    expect(() =>
      prepareUnifiedStateFixture({
        ...options,
        env: { ...env, KIKI_LOCAL_UNIFIED_STATE_FIXTURE: "relative.json" },
      }),
    ).toThrow(/run-scoped/);
  });

  it("requires an artifact fixture before consumers can read it", () => {
    const fixture = createFixtureFileSystem();

    expect(() =>
      prepareUnifiedStateFixture({
        env: { KIKI_UNIFIED_STATE_FIXTURE_MODE: "artifact" },
        fileSystem: fixture.fileSystem,
        runCommand: () => {
          throw new Error("artifact mode must not generate");
        },
      }),
    ).toThrow(/Artifact mode requires a readable unified-state fixture/);
  });

  it("does not generate or mutate a readable artifact fixture", () => {
    const artifact = '{"from":"artifact"}\n';
    const fixture = createFixtureFileSystem(artifact);
    let launches = 0;
    let verifications = 0;

    prepareUnifiedStateFixture({
      env: { KIKI_UNIFIED_STATE_FIXTURE_MODE: "artifact" },
      fileSystem: fixture.fileSystem,
      verifyArtifact: () => {
        verifications++;
      },
      runCommand: () => {
        launches++;
        return { status: 0 };
      },
    });

    expect(launches).toBe(0);
    expect(verifications).toBe(1);
    expect(fixture.contents()).toBe(artifact);
  });
  it("fails closed on a readable artifact with invalid provenance without regenerating", () => {
    const fixture = createFixtureFileSystem('{"stale":true}');
    let launches = 0;
    expect(() =>
      prepareUnifiedStateFixture({
        env: { KIKI_UNIFIED_STATE_FIXTURE_MODE: "artifact" },
        fileSystem: fixture.fileSystem,
        verifyArtifact: () => {
          throw new Error("fixture checkout mismatch");
        },
        runCommand: () => {
          launches++;
          return { status: 0 };
        },
      }),
    ).toThrow(/checkout mismatch/);
    expect(launches).toBe(0);
    expect(fixture.contents()).toBe('{"stale":true}');
  });
});
