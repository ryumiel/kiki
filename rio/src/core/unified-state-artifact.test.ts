import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";

const artifact = require("../../../scripts/unified-state-artifact.cjs");
const expected = {
  repository: "ryumiel/kiki",
  runId: "123",
  runAttempt: "2",
  checkout: "a".repeat(40),
};
const bytes = Buffer.from('{"state":"example"}\n');
const schemas = {
  "contracts/unified-state.schema.json": "a".repeat(64),
  "contracts/schemas/telemetry-payload.schema.json": "b".repeat(64),
};
function record() {
  return {
    version: 1,
    ...expected,
    ...structuredClone(artifact.configuration),
    command: ["cargo", ...artifact.generatorArgs],
    fixtureSha256: artifact.sha256(bytes),
    schemasSha256: { ...schemas },
    rustcVersion: "rustc 1.99.1 (example 2026-01-01)",
  };
}
function check(value = record(), payload = bytes) {
  return artifact.validateProvenance(
    value,
    expected,
    payload,
    schemas,
    "1.99.1",
  );
}

describe("current-run unified-state artifact provenance", () => {
  it("accepts exact producer/configuration/payload/schema binding", () => {
    expect(check()).toEqual(record());
  });
  it("rejects stale identity, altered configuration, unknown fields and digest/toolchain drift", () => {
    const cases: ((r: ReturnType<typeof record>) => void)[] = [
      (r) => {
        r.version = 2;
      },
      (r) => {
        r.repository = "other/kiki";
      },
      (r) => {
        r.runId = "122";
      },
      (r) => {
        r.runAttempt = "1";
      },
      (r) => {
        r.checkout = "b".repeat(40);
      },
      (r) => {
        r.target = "aarch64-apple-darwin";
      },
      (r) => {
        r.defaultFeatures = true;
      },
      (r) => {
        r.packages = ["kiki-runtime"];
      },
      (r) => {
        r.enabledFeatures = ["hardware"];
      },
      (r) => {
        r.profile = "release";
      },
      (r) => {
        r.producer = "rust";
      },
      (r) => {
        r.configuration = "unknown";
      },
      (r) => {
        r.command.push("--release");
      },
      (r) => {
        r.fixtureSha256 = "0".repeat(64);
      },
      (r) => {
        r.schemasSha256 = {};
      },
      (r) => {
        r.rustcVersion = "rustc 1.98.0 (old)";
      },
      (r) => {
        Object.assign(r, { extra: true });
      },
      (r) => {
        delete r.checkout;
      },
    ];
    for (const mutate of cases) {
      const value = record();
      mutate(value);
      expect(() => check(value)).toThrow();
    }
    expect(() => check(record(), Buffer.from('{"stale":true}'))).toThrow(
      /digest/,
    );
    for (const data of ["[]", "null", "true", "malformed"]) {
      const payload = Buffer.from(data),
        value = record();
      value.fixtureSha256 = artifact.sha256(payload);
      expect(() => check(value, payload)).toThrow();
    }
  });
  it("requires actual GitHub attempt facts and actual checked-out source", () => {
    const env = {
      GITHUB_REPOSITORY: expected.repository,
      GITHUB_RUN_ID: expected.runId,
      GITHUB_RUN_ATTEMPT: expected.runAttempt,
      KIKI_FIXTURE_EXPECTED_CHECKOUT: expected.checkout,
    };
    const git = () => expected.checkout + "\n";
    expect(artifact.expectedRun("/unused", env, git)).toEqual(expected);
    for (const key of Object.keys(env)) {
      const value = { ...env };
      delete value[key as keyof typeof value];
      expect(() => artifact.expectedRun("/unused", value, git)).toThrow();
    }
    expect(() =>
      artifact.expectedRun("/unused", env, () => "0".repeat(40)),
    ).toThrow();
    expect(() =>
      artifact.expectedRun("/unused", env, () => "b".repeat(40)),
    ).toThrow(/selector/);
  });
  it("reads actual artifact files and rejects missing, symlinked or mismatched evidence without fallback", () => {
    const root = mkdtempSync(path.join(tmpdir(), "kiki-serialization-"));
    const env = {
      GITHUB_REPOSITORY: expected.repository,
      GITHUB_RUN_ID: expected.runId,
      GITHUB_RUN_ATTEMPT: expected.runAttempt,
      KIKI_FIXTURE_EXPECTED_CHECKOUT: expected.checkout,
    };
    const git = () => expected.checkout + "\n";
    try {
      for (const dir of ["contracts/fixtures", "contracts/schemas"])
        mkdirSync(path.join(root, dir), { recursive: true });
      const schema = Buffer.from("{}\n");
      writeFileSync(
        path.join(root, "contracts/unified-state.schema.json"),
        schema,
      );
      writeFileSync(
        path.join(root, "contracts/schemas/telemetry-payload.schema.json"),
        schema,
      );
      writeFileSync(
        path.join(root, "rust-toolchain.toml"),
        '[toolchain]\nchannel = "1.99.1"\n',
      );
      writeFileSync(path.join(root, artifact.payloadPath), bytes);
      const value = record();
      value.schemasSha256 = Object.fromEntries(
        Object.keys(schemas).map((p) => [p, artifact.sha256(schema)]),
      );
      const provenance = path.join(root, artifact.provenancePath);
      expect(() =>
        artifact.verifyFixtureArtifact({ root, env, git }),
      ).toThrow();
      writeFileSync(provenance, JSON.stringify(value));
      expect(artifact.verifyFixtureArtifact({ root, env, git })).toEqual(value);
      writeFileSync(path.join(root, artifact.payloadPath), '{"stale":true}');
      expect(() => artifact.verifyFixtureArtifact({ root, env, git })).toThrow(
        /digest/,
      );
      rmSync(path.join(root, artifact.payloadPath));
      symlinkSync(provenance, path.join(root, artifact.payloadPath));
      expect(() => artifact.verifyFixtureArtifact({ root, env, git })).toThrow(
        /regular file/,
      );
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

it("publishes provenance only after the exact generator test succeeds with fresh output", () => {
  for (const mode of ["failed", "empty-test", "no-output", "valid"]) {
    const root = mkdtempSync(
      path.join(tmpdir(), "kiki-serialization-producer-"),
    );
    try {
      mkdirSync(path.join(root, "contracts/fixtures"), { recursive: true });
      mkdirSync(path.join(root, "contracts/schemas"), { recursive: true });
      for (const name of Object.keys(schemas))
        writeFileSync(path.join(root, name), "{}\n");
      writeFileSync(
        path.join(root, "rust-toolchain.toml"),
        '[toolchain]\nchannel = "1.99.1"\n',
      );
      writeFileSync(path.join(root, artifact.payloadPath), '{"stale":true}');
      writeFileSync(path.join(root, artifact.provenancePath), '{"stale":true}');
      const env = {
        GITHUB_REPOSITORY: expected.repository,
        GITHUB_RUN_ID: expected.runId,
        GITHUB_RUN_ATTEMPT: expected.runAttempt,
        KIKI_FIXTURE_EXPECTED_CHECKOUT: expected.checkout,
      };
      const git = (command: string) =>
        command === "git"
          ? expected.checkout
          : "rustc 1.99.1 (example 2026-01-01)";
      const run = (
        command: string,
        args: string[],
        options: { env: NodeJS.ProcessEnv },
      ) => {
        expect(command).toBe("cargo");
        expect(args).toEqual(artifact.generatorArgs);
        const output = options.env.KIKI_UNIFIED_STATE_FIXTURE_OUTPUT;
        expect(output).toBe(path.join(root, artifact.payloadPath));
        if (mode !== "no-output")
          writeFileSync(path.join(root, artifact.payloadPath), bytes);
        return {
          status: mode === "failed" ? 1 : 0,
          signal: null,
          stdout:
            mode === "empty-test"
              ? "test result: ok. 0 passed; 0 failed; 0 ignored;"
              : "test server::tests::test_write_unified_state_fixture ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;",
        };
      };
      if (mode === "valid") {
        artifact.produceFixtureArtifact({ root, env, git, run });
        expect(
          artifact.verifyFixtureArtifact({ root, env, git }).checkout,
        ).toBe(expected.checkout);
      } else {
        expect(() =>
          artifact.produceFixtureArtifact({ root, env, git, run }),
        ).toThrow();
        expect(() =>
          artifact.verifyFixtureArtifact({ root, env, git }),
        ).toThrow();
      }
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});
