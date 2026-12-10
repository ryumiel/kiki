import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";

const peer = require("../../../scripts/prepare-core-peer.cjs");
const packageId = "path+file:///fixture/crates/kiki-runtime#0.1.0";
function compiler() {
  const features: string[] = [];
  return {
    reason: "compiler-artifact",
    package_id: packageId,
    target: { name: "kiki_runtime", kind: ["lib"] },
    profile: { test: true, opt_level: "0" },
    features,
    executable: "/fixture/runtime-test",
  };
}
function stream(
  records: unknown[] = [
    compiler(),
    { reason: "build-finished", success: true },
  ],
) {
  return records.map((r) => JSON.stringify(r)).join("\n");
}
describe("prebuilt Rio core peer", () => {
  it("selects one actual matching no-default runtime libtest, not a filename guess", () => {
    expect(peer.selectPeer(stream(), packageId).executable).toBe(
      "/fixture/runtime-test",
    );
    const foreign = compiler();
    foreign.package_id = "foreign";
    expect(
      peer.selectPeer(
        stream([
          foreign,
          compiler(),
          { reason: "build-finished", success: true },
        ]),
        packageId,
      ).package_id,
    ).toBe(packageId);
  });
  it("rejects absent/failed/mixed builds, unknown target, feature drift and duplicate artifacts", () => {
    const mutations = [
      (r: ReturnType<typeof compiler>) => {
        r.package_id = "foreign";
      },
      (r: ReturnType<typeof compiler>) => {
        r.target.name = "other";
      },
      (r: ReturnType<typeof compiler>) => {
        r.target.kind = ["bin"];
      },
      (r: ReturnType<typeof compiler>) => {
        r.profile.test = false;
      },
      (r: ReturnType<typeof compiler>) => {
        r.profile.opt_level = "3";
      },
      (r: ReturnType<typeof compiler>) => {
        r.features = ["audio-hardware"];
      },
      (r: ReturnType<typeof compiler>) => {
        r.executable = "relative";
      },
    ];
    for (const mutate of mutations) {
      const record = compiler();
      mutate(record);
      expect(() =>
        peer.selectPeer(
          stream([record, { reason: "build-finished", success: true }]),
          packageId,
        ),
      ).toThrow();
    }
    for (const records of [
      [],
      [compiler()],
      [compiler(), { reason: "build-finished", success: false }],
      [compiler(), compiler(), { reason: "build-finished", success: true }],
      [
        compiler(),
        { reason: "build-finished", success: true },
        { reason: "build-finished", success: true },
      ],
    ])
      expect(() => peer.selectPeer(stream(records), packageId)).toThrow();
    expect(() => peer.selectPeer("not json", packageId)).toThrow();
    const speech = compiler();
    speech.package_id = packageId.replace("kiki-runtime", "kiki-speech");
    speech.features = ["vosk-recognition"];
    expect(() =>
      peer.selectPeer(
        stream([
          speech,
          compiler(),
          { reason: "build-finished", success: true },
        ]),
        packageId,
      ),
    ).toThrow(/hardware/);
  });
  it("verifies current source/host/configuration and binary bytes before a fixture can launch", () => {
    const root = mkdtempSync(path.join(tmpdir(), "kiki-peer-record-"));
    try {
      const executable = path.join(
        root,
        "x86_64-unknown-linux-gnu/debug/deps/peer",
      );
      mkdirSync(path.dirname(executable), { recursive: true });
      writeFileSync(executable, "synthetic executable");
      const expected = {
        checkout: "a".repeat(40),
        host: "x86_64-unknown-linux-gnu",
        rustcVersion: "rustc 1.99.1 (fixture)",
        targetDirectory: root,
        packageId,
      };
      const baseline = {
        version: 1,
        configuration: "rio-runtime-peer-v1",
        checkout: expected.checkout,
        target: expected.host,
        profile: "test",
        defaultFeatures: false,
        enabledFeatures: [],
        command: ["cargo", ...peer.buildArgs(expected.host)],
        rustcVersion: expected.rustcVersion,
        targetDirectory: root,
        executable,
        executableSha256: createHash("sha256")
          .update("synthetic executable")
          .digest("hex"),
        compilerRecord: {
          packageId,
          name: "kiki_runtime",
          kind: ["lib"],
          test: true,
          features: [],
          optLevel: "0",
        },
      };
      expect(peer.validateRecord(baseline, expected)).toBe(executable);
      const mutations = [
        (r: typeof baseline) => {
          r.checkout = "b".repeat(40);
        },
        (r: typeof baseline) => {
          r.target = "aarch64-apple-darwin";
        },
        (r: typeof baseline) => {
          r.configuration = "other";
        },
        (r: typeof baseline) => {
          r.profile = "release";
        },
        (r: typeof baseline) => {
          r.defaultFeatures = true;
        },
        (r: typeof baseline) => {
          r.command.push("--release");
        },
        (r: typeof baseline) => {
          r.compilerRecord.packageId = "foreign";
        },
        (r: typeof baseline) => {
          r.executableSha256 = "0".repeat(64);
        },
        (r: typeof baseline) => {
          Object.assign(r, { extra: true });
        },
      ];
      for (const mutate of mutations) {
        const record = structuredClone(baseline);
        mutate(record);
        expect(() => peer.validateRecord(record, expected)).toThrow();
      }
      writeFileSync(executable, "changed");
      expect(() => peer.validateRecord(baseline, expected)).toThrow(/digest/);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

it("session setup avoids peer work for focused unit runs and fails closed on an unprepared E2E selection", () => {
  const env: NodeJS.ProcessEnv = {
    ...process.env,
    KIKI_RIO_E2E_PEER_MANIFEST: "/definitely-missing/kiki-peer-manifest.json",
  };
  delete env.KIKI_E2E_LIVE_CORE;
  expect(() =>
    peer.preparePeerForTests(["/project/tests/fixtures/tooling/unit.test.ts"], {
      env,
    }),
  ).not.toThrow();
  expect(() =>
    peer.preparePeerForTests(["/project/tests/fixtures/ipc/peer.test.ts"], {
      env,
    }),
  ).toThrow(/Prebuild the Rio peer/);
});
