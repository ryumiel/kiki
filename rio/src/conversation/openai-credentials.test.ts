import { execFile } from "node:child_process";
import { realpathSync } from "node:fs";
import { chmod, mkdtemp, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { afterEach, expect, it } from "vitest";
import { readAccessToken } from "./openai-credentials";

const dirs: string[] = [];
const onDarwin = it.skipIf(process.platform !== "darwin");
const run = promisify(execFile);
afterEach(async () => {
  for (const dir of dirs.splice(0))
    await rm(dir, { recursive: true, force: true });
});
async function source() {
  const dir = await mkdtemp(join(realpathSync(tmpdir()), "kiki-auth-"));
  dirs.push(dir);
  await chmod(dir, 0o700);
  const path = join(dir, "auth.json");
  await writeFile(
    path,
    JSON.stringify({
      tokens: { access_token: "fake-access", refresh_token: "never-forward" },
    }),
    { mode: 0o600 },
  );
  return { dir, path };
}
onDarwin(
  "reads only the access token from a private opened source",
  async () => {
    const { path } = await source();
    expect(await readAccessToken(path)).toBe("fake-access");
  },
);
onDarwin("rejects unsafe source mode and oversized source", async () => {
  const { path } = await source();
  await chmod(path, 0o644);
  await expect(readAccessToken(path)).rejects.toThrow("OPENAI_SOURCE_UNSAFE");
  await chmod(path, 0o600);
  const valid = JSON.stringify({
    tokens: { access_token: "fake-access", refresh_token: "never-forward" },
  });
  const atLimit = valid.padEnd(65_536, " ");
  expect(Buffer.byteLength(atLimit)).toBe(65_536);
  await writeFile(path, atLimit);
  await expect(readAccessToken(path)).resolves.toBe("fake-access");
  await writeFile(path, `${atLimit} `);
  await expect(readAccessToken(path)).rejects.toThrow("OPENAI_SOURCE_UNSAFE");
});
onDarwin(
  "rejects a replaceable ancestor and replacement after open",
  async () => {
    const { dir, path } = await source();
    await chmod(dir, 0o777);
    await expect(readAccessToken(path)).rejects.toThrow("OPENAI_SOURCE_UNSAFE");
    await chmod(dir, 0o700);
    await expect(
      readAccessToken(path, {
        afterOpen: async () => {
          await rename(path, join(dir, "old.json"));
          await writeFile(
            path,
            JSON.stringify({ tokens: { access_token: "new" } }),
            { mode: 0o600 },
          );
        },
      }),
    ).rejects.toThrow("OPENAI_SOURCE_UNSAFE");
  },
);
onDarwin(
  "rejects a private-mode file with an access-control entry",
  async () => {
    const { path } = await source();
    await run("/bin/chmod", ["+a", "everyone allow read", path]);
    await expect(readAccessToken(path)).rejects.toThrow("OPENAI_SOURCE_UNSAFE");
  },
);
onDarwin(
  "rejects a source access token unsafe for a Bearer header",
  async () => {
    const { path } = await source();
    await writeFile(
      path,
      JSON.stringify({ tokens: { access_token: "bad:token" } }),
    );
    await expect(readAccessToken(path)).rejects.toThrow("OPENAI_SOURCE_UNSAFE");
  },
);
it.skipIf(process.platform === "darwin")(
  "fails closed where native ACL checks are unavailable",
  async () => {
    const { path } = await source();
    await expect(readAccessToken(path)).rejects.toThrow("OPENAI_SOURCE_UNSAFE");
  },
);
