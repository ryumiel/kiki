import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { promisify } from "node:util";

const exec = promisify(execFile);
const retryArgs = ["scripts/retry-link-check.mjs"];

async function fixture(t, markdown) {
  const directory = await mkdtemp(join(tmpdir(), "kiki-link-check-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const file = join(directory, "links.md");
  await writeFile(file, markdown);
  return { file, report: join(directory, "report.json") };
}

async function checkFixture(t, markdown) {
  const { file, report } = await fixture(t, markdown);
  await assert.rejects(
    exec("lychee", [
      "--config",
      "lychee.toml",
      "--no-progress",
      "--format",
      "json",
      "--output",
      report,
      file,
    ]),
    { code: 2 },
  );
  return exec(process.execPath, [...retryArgs, "2", report]);
}

test("one rescan recovers transient 503s and preserves other failures", async (t) => {
  const counts = new Map();
  const server = createServer((request, response) => {
    const path = request.url;
    const count = (counts.get(path) ?? 0) + 1;
    counts.set(path, count);
    let status = 503;
    if (path === "/missing") status = 404;
    if (path.startsWith("/transient") && count > 1) status = 200;
    response.writeHead(status).end();
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const base = `http://127.0.0.1:${server.address().port}`;
  const transient = "/transient(1)?a=b&copy;";

  const recovered = await checkFixture(
    t,
    `[Transient](<${base}${transient.replace("&", "&amp;")}>)\n`,
  );
  assert.match(recovered.stdout, /Recovered after HTTP 503/);

  await assert.rejects(
    checkFixture(
      t,
      [
        `[Transient](${base}/transient-mixed.)`,
        `[Persistent](${base}/persistent)`,
        `[Missing](${base}/missing)`,
        "[Local](missing.md)",
      ].join("\n"),
    ),
    (error) => {
      assert.equal(error.code, 2);
      assert.match(
        error.stdout,
        /Recovered after HTTP 503: .*\/transient-mixed/,
      );
      assert.doesNotMatch(error.stderr, /Unresolved: .*\/transient-mixed/);
      assert.match(error.stderr, /Unresolved: .*\/persistent \(.*503/);
      assert.match(error.stderr, /Unresolved: .*\/missing \(.*404/);
      assert.match(error.stderr, /Unresolved: .*missing\.md/);
      return true;
    },
  );
  assert.deepEqual(
    counts,
    new Map([
      [transient, 2],
      ["/transient-mixed.", 2],
      ["/persistent", 2],
      ["/missing", 1],
    ]),
  );
});

test("the five exclusions leave neighboring URLs covered without network requests", async (t) => {
  const hoggit = "https://wiki.hoggitworld.com/view";
  const vaicom = "https://github.com/Penecruz/VAICOM-Community/blob";
  const pinned = `${vaicom}/4fecc4b5dd51269b2c3ee9c21f6eabf376ad23a4/VAICOM`;
  const menu = `${vaicom}/794416cd93082d0449b8592981a8dd01652312b0/VAICOM/Server/AuxMenu.cs`;
  const excluded = [
    `${hoggit}/Simulator_Scripting_Engine_Documentation`,
    `${hoggit}/Scripting_Engine_Introduction`,
    `${menu}#L186`,
    `${pinned}/Client/Message%20construction/SetParameters.cs`,
    `${pinned}/Database/DcsMessageTable.cs`,
  ];
  const covered = [...excluded.map((url) => `${url}0`), menu];
  const { file } = await fixture(
    t,
    [...excluded, ...covered].map((url) => `<${url}>\n`).join(""),
  );
  const { stdout } = await exec("lychee", [
    "--config",
    "lychee.toml",
    "--dump",
    file,
  ]);
  assert.deepEqual(stdout.trim().split(/\r?\n/).sort(), covered.sort());
});

test("missing, empty, and operationally failed reports fail the gate", async (t) => {
  const { report } = await fixture(t, "");
  await assert.rejects(exec(process.execPath, [...retryArgs, "0", report]), {
    code: 1,
  });
  await writeFile(report, '{"total":0}');
  await assert.rejects(exec(process.execPath, [...retryArgs, "0", report]), {
    code: 1,
  });
  await assert.rejects(exec(process.execPath, [...retryArgs, "3", report]), {
    code: 1,
  });
});
