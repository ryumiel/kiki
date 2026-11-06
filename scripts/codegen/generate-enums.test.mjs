import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { generateEnums } from "./generate-enums.js";
import { generateTypes } from "./generate-types.js";

const repoRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../..",
);

function fixtureRoot() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "kiki-generate-enums-"));
  fs.cpSync(path.join(repoRoot, "contracts"), path.join(root, "contracts"), {
    recursive: true,
  });
  return root;
}

function updateJson(root, file, update) {
  const target = path.join(root, "contracts", file);
  const document = JSON.parse(fs.readFileSync(target, "utf8"));
  update(document);
  fs.writeFileSync(target, `${JSON.stringify(document, null, 2)}\n`);
}

function generatedConstants(root) {
  return {
    rust: fs.readFileSync(
      path.join(root, "crates/kiki-core/src/contracts/mod.rs"),
      "utf8",
    ),
    typescript: fs.readFileSync(
      path.join(root, "rio/src/contracts/index.ts"),
      "utf8",
    ),
  };
}

test("context requests and unified state reuse the schema-owned binding and snapshot", async () => {
  const root = fixtureRoot();
  try {
    generateEnums(root);
    await generateTypes(root);
    const generated = generatedConstants(root);
    assert.match(
      generated.rust,
      /expected_context: Option<crate::mission_context::Binding>/,
    );
    assert.match(
      generated.typescript,
      /expected_context\?: import\("\.\/generated-types"\)\.Binding/,
    );
    const types = fs.readFileSync(
      path.join(root, "rio/src/contracts/generated-types.ts"),
      "utf8",
    );
    assert.match(types, /context\?: ContextSnapshot/);
    assert.match(types, /export interface Binding/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("generates each wire version constant from its independent contract owner", () => {
  const root = fixtureRoot();
  try {
    updateJson(root, "tool-contract.json", (document) => {
      document.version = "envelope-owner";
    });
    updateJson(root, "stream-frame.schema.json", (document) => {
      document.$defs ??= {};
      document.$defs.schemaVersion = {
        type: "string",
        default: "stream-owner",
      };
    });
    updateJson(root, "dcs-bios-delta.schema.json", (document) => {
      document.properties.version.default = "delta-owner";
    });
    updateJson(root, "unified-state.schema.json", (document) => {
      document.properties.version.default = "unified-owner";
    });

    generateEnums(root);

    const generated = generatedConstants(root);
    for (const output of [generated.rust, generated.typescript]) {
      assert.match(output, /CONTRACT_VERSION[^\n]*envelope-owner/);
      assert.match(output, /STREAM_SCHEMA_VERSION[^\n]*stream-owner/);
      assert.match(output, /DELTA_SCHEMA_VERSION[^\n]*delta-owner/);
      assert.match(output, /UNIFIED_STATE_VERSION[^\n]*unified-owner/);
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("rejects invalid wire-version owners before it writes generated output", () => {
  const invalidOwners = [
    {
      name: "missing envelope version",
      diagnostic: /tool-contract\.json.*version/i,
      update: (document) => delete document.version,
    },
    {
      name: "blank stream version",
      diagnostic: /stream-frame\.schema\.json.*schemaVersion.*default/i,
      update: (document) => {
        document.$defs ??= {};
        document.$defs.schemaVersion = { type: "string", default: " " };
      },
    },
    {
      name: "non-string delta version",
      diagnostic: /dcs-bios-delta\.schema\.json.*properties\.version\.default/i,
      update: (document) => {
        document.properties.version.default = 1;
      },
    },
    {
      name: "missing unified-state version",
      diagnostic: /unified-state\.schema\.json.*properties\.version\.default/i,
      update: (document) => {
        delete document.properties.version.default;
      },
    },
  ];

  for (const invalid of invalidOwners) {
    const root = fixtureRoot();
    try {
      const output = path.join(root, "rio/src/contracts/index.ts");
      fs.mkdirSync(path.dirname(output), { recursive: true });
      fs.writeFileSync(output, "preserve this output\n");
      const file = invalid.name.includes("envelope")
        ? "tool-contract.json"
        : invalid.name.includes("stream")
          ? "stream-frame.schema.json"
          : invalid.name.includes("delta")
            ? "dcs-bios-delta.schema.json"
            : "unified-state.schema.json";
      updateJson(root, file, invalid.update);

      assert.throws(
        () => generateEnums(root),
        invalid.diagnostic,
        invalid.name,
      );
      assert.equal(
        fs.readFileSync(output, "utf8"),
        "preserve this output\n",
        invalid.name,
      );
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  }
});

test("stream fixture examples use their owning version defaults", () => {
  const readContract = (file) =>
    JSON.parse(fs.readFileSync(path.join(repoRoot, "contracts", file), "utf8"));
  const streamVersion = readContract("stream-frame.schema.json").$defs
    .schemaVersion.default;
  const deltaVersion = readContract("dcs-bios-delta.schema.json").properties
    .version.default;
  const fixturesDir = path.join(repoRoot, "contracts", "fixtures");

  for (const file of fs.readdirSync(fixturesDir)) {
    if (!file.startsWith("stream-frame-") || !file.endsWith(".json")) {
      continue;
    }
    const frame = JSON.parse(
      fs.readFileSync(path.join(fixturesDir, file), "utf8"),
    );
    assert.equal(frame.schema_version, streamVersion, file);
    if (frame.payload.kind === "dcs_bios_delta") {
      assert.equal(frame.payload.version, deltaVersion, file);
    }
  }
});

test("native directional generation preserves typed variants and mode applicability", async () => {
  const root = fixtureRoot();
  try {
    await generateTypes(root);
    const generated = fs.readFileSync(
      path.join(root, "rio/src/contracts/generated-types.ts"),
      "utf8",
    );
    const native = generated.slice(
      generated.indexOf("export type NativeClientMessage"),
    );
    assert.match(native, /type: "ptt_press"/);
    assert.match(native, /type: "status"/);
    assert.match(native, /mode: "dcs"/);
    assert.match(native, /mode: "general"/);
    assert.match(native, /core: "not_applicable"/);
    assert.doesNotMatch(native, /\[k: string\]/);
    assert.equal(
      generated,
      fs.readFileSync(
        path.join(root, "desktop/src/contracts/generated-types.ts"),
        "utf8",
      ),
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
