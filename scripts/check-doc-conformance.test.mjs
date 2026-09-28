import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import path from "node:path";
import { test } from "node:test";
import { formatReport } from "./check-doc-conformance.mjs";
import {
  tempRoot,
  useRepositoryFixture,
  write,
} from "./doc-conformance/test-fixture.mjs";

useRepositoryFixture();

test("CLI remains advisory and exits zero when findings are present", () => {
  write("docs/arch/placeholder.md", "# Placeholder\n\nTODO: fill this in\n");

  const result = spawnSync(
    process.execPath,
    [
      path.join(import.meta.dirname, "check-doc-conformance.mjs"),
      "--root",
      tempRoot,
    ],
    { encoding: "utf8" },
  );

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /Advisory findings/);
  assert.match(result.stdout, /docs\/arch\/placeholder\.md:3/);
});

test("states coverage limits even when conformance has no advisory findings", () => {
  const report = formatReport([]);
  assert.match(report, /does not establish full conformance/);
  assert.match(report, /tracked leakage only/);
  assert.match(report, /manual review/);
});
