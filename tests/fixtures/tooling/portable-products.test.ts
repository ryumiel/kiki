import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";

const products = require("../../../scripts/prepare-portable-products.cjs");
const ids = [
  "path+file:///fixture/crates/kiki-tools#0.1.0",
  "path+file:///fixture/crates/kiki-headless#0.1.0",
];
const names = ["kiki-cli", "kiki-headless"];
const artifacts = () =>
  names.map((name, i) => ({
    reason: "compiler-artifact",
    package_id: ids[i],
    target: { name, kind: ["bin"] },
    profile: { test: false, opt_level: "0" },
    features: [] as string[],
    executable: `/fixture/${name}`,
  }));
const messages = (records: unknown[]) =>
  [...records, { reason: "build-finished", success: true }]
    .map((r) => JSON.stringify(r))
    .join("\n");

describe("portable CLI/headless build receipts", () => {
  it("selects two actual outputs and keeps dev and release compiler profiles distinct", () => {
    expect(
      products
        .selectProducts(messages(artifacts()), ids, "dev")
        .map((a: { executable: string }) => a.executable),
    ).toEqual(["/fixture/kiki-cli", "/fixture/kiki-headless"]);
    const release = artifacts().map((a) => ({
      ...a,
      profile: { test: false, opt_level: "3" },
    }));
    expect(
      products.selectProducts(messages(release), ids, "release"),
    ).toHaveLength(2);
    expect(() =>
      products.selectProducts(messages(release), ids, "dev"),
    ).toThrow();
    expect(() =>
      products.selectProducts(messages(artifacts()), ids, "release"),
    ).toThrow();
  });
  it("rejects missing/foreign/duplicate outputs, test executables, hardware closure and failed builds", () => {
    const cases = [
      (rs: ReturnType<typeof artifacts>) => {
        rs.pop();
      },
      (rs: ReturnType<typeof artifacts>) => {
        rs.push(rs[0]);
      },
      (rs: ReturnType<typeof artifacts>) => {
        rs[0].package_id = "foreign";
      },
      (rs: ReturnType<typeof artifacts>) => {
        rs[0].target.name = "other";
      },
      (rs: ReturnType<typeof artifacts>) => {
        rs[0].profile.test = true;
      },
      (rs: ReturnType<typeof artifacts>) => {
        rs[0].features = ["gamepad"];
      },
      (rs: ReturnType<typeof artifacts>) => {
        rs[0].executable = "relative";
      },
    ];
    for (const mutate of cases) {
      const records = artifacts();
      mutate(records);
      expect(() =>
        products.selectProducts(messages(records), ids, "dev"),
      ).toThrow();
    }
    const failed = messages(artifacts()).replace(
      '"success":true',
      '"success":false',
    );
    expect(() => products.selectProducts(failed, ids, "dev")).toThrow();
    expect(() =>
      products.selectProducts(
        messages(artifacts()) + '\n{"reason":"build-finished","success":true}',
        ids,
        "dev",
      ),
    ).toThrow();
  });
  it("checks current checkout/host/toolchain/directory/profile and executable bytes without guessing a default path", () => {
    const root = mkdtempSync(path.join(tmpdir(), "kiki-products-"));
    try {
      const expected = {
        checkout: "a".repeat(40),
        host: "x86_64-unknown-linux-gnu",
        rustcVersion: "rustc 1.99.1 (fixture)",
        targetDirectory: root,
      };
      const outputs = names.map((name, index) => {
        const executable = path.join(root, expected.host, "debug", name);
        mkdirSync(path.dirname(executable), { recursive: true });
        writeFileSync(executable, name);
        return {
          packageId: ids[index],
          name,
          kind: ["bin"],
          test: false,
          features: [],
          optLevel: "0",
          executable,
          sha256: createHash("sha256").update(name).digest("hex"),
        };
      });
      const baseline = {
        version: 1,
        configuration: "portable-cli-headless-v1",
        checkout: expected.checkout,
        target: expected.host,
        profile: "dev",
        defaultFeatures: false,
        enabledFeatures: [],
        command: ["cargo", ...products.buildArgs(expected.host, "dev")],
        rustcVersion: expected.rustcVersion,
        targetDirectory: root,
        products: outputs,
      };
      expect(products.validateProducts(baseline, expected, ids, "dev")).toEqual(
        outputs,
      );
      const mutations = [
        (r: typeof baseline) => {
          r.checkout = "b".repeat(40);
        },
        (r: typeof baseline) => {
          r.profile = "release";
        },
        (r: typeof baseline) => {
          r.target = "aarch64-apple-darwin";
        },
        (r: typeof baseline) => {
          r.products.pop();
        },
        (r: typeof baseline) => {
          r.products[0].sha256 = "0".repeat(64);
        },
        (r: typeof baseline) => {
          r.products[0].executable = r.products[1].executable;
        },
        (r: typeof baseline) => {
          r.targetDirectory = path.join(root, "other");
        },
        (r: typeof baseline) => {
          r.rustcVersion = "rustc old";
        },
      ];
      for (const mutate of mutations) {
        const value = structuredClone(baseline);
        mutate(value);
        expect(() =>
          products.validateProducts(value, expected, ids, "dev"),
        ).toThrow();
      }
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
