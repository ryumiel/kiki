import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { test } from "node:test";
import {
  analyze,
  initializeGit,
  observeReads,
  tempRoot,
  trackAll,
  useRepositoryFixture,
  write,
} from "./test-fixture.mjs";

useRepositoryFixture();

for (const [name, link, linked] of [
  ["inline", '[Specs](docs/specs/README.md "title")', true],
  ["reference", "[Specs][specs]\n\n[specs]: docs/specs/README.md", true],
  ["normalized", "[Specs](./docs/specs/../specs/%52EADME.md#specs)", true],
  ["directory", "[Specs](docs/specs/)", true],
  ["linked image", "[![Specs](badge.svg)](docs/specs/README.md)", true],
  ["image", "![Specs](docs/specs/README.md)", false],
  ["inline code", "`[Specs](docs/specs/README.md)`", false],
  ["fence", "~~~md\n[Specs](docs/specs/README.md)\n~~~", false],
  ["HTML", "<!-- [Specs](docs/specs/README.md) -->", false],
]) {
  test(`checks direct MAP ${name} links to eligible bucket indexes`, () => {
    write("MAP.md", `# MAP\n\n${link}\n`);
    write("docs/specs/README.md", "# Specs\n");
    initializeGit();
    trackAll();
    const findings = analyze({ includeMapCoverage: true }).filter(
      (item) => item.rule === "map_coverage",
    );
    assert.deepEqual(
      findings.map((item) => item.file),
      linked ? [] : ["docs/specs/README.md"],
    );
  });
}

test("does not treat graph traversal or aliases as direct MAP index coverage", () => {
  write("MAP.md", "# MAP\n\n[Bridge](bridge.md)\n[Alias](alias.md)\n");
  write("bridge.md", "[Specs](docs/specs/README.md)\n");
  write("docs/specs/README.md", "# Specs\n");
  initializeGit();
  trackAll();
  fs.symlinkSync("docs/specs/README.md", path.join(tempRoot, "alias.md"));
  const { result, reads } = observeReads(() =>
    analyze({ includeMapCoverage: true }),
  );
  assert.deepEqual(
    result
      .filter((item) => item.rule === "map_coverage")
      .map((item) => item.file),
    ["docs/specs/README.md"],
  );
  // MAP does not read linked bridge documents.
  assert.equal(
    reads.filter(
      ({ requested }) => requested === path.join(tempRoot, "bridge.md"),
    ).length,
    0,
  );
  assert.ok(
    !reads.some(
      ({ requested }) => requested === path.join(tempRoot, "alias.md"),
    ),
  );
});

test("does not claim deeper discovery or coverage of other buckets", () => {
  write("MAP.md", "# MAP\n\n[Specs](docs/specs/README.md)\n");
  write("docs/specs/README.md", "# Specs\n");
  write("docs/specs/unlisted.md", "# Unlisted\n");
  write("docs/adr/README.md", "# Decisions\n");
  assert.deepEqual(
    analyze({ includeMapCoverage: true }).filter(
      (item) => item.rule === "map_coverage",
    ),
    [],
  );
});

test("reports missing or untracked MAP inputs as incomplete", () => {
  initializeGit();
  write("docs/specs/README.md", "# Specs\n");
  trackAll();
  fs.rmSync(path.join(tempRoot, "MAP.md"));
  assert.ok(
    analyze({ includeMapCoverage: true }).some(
      (item) => item.file === "MAP.md" && item.rule === "source_incomplete",
    ),
  );
  write("MAP.md", "# MAP\n\n[Specs](docs/specs/README.md)\n");
  execFileSync("git", ["rm", "--cached", "-f", "MAP.md"], { cwd: tempRoot });
  const { result, reads } = observeReads(() =>
    analyze({ includeMapCoverage: true }),
  );
  assert.ok(
    result.some(
      (item) => item.file === "MAP.md" && item.rule === "source_incomplete",
    ),
  );
  assert.ok(
    !reads.some(({ requested }) => requested === path.join(tempRoot, "MAP.md")),
  );
});
