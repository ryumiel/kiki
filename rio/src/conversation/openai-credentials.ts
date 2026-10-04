import { execFile } from "node:child_process";
import { constants, type Stats } from "node:fs";
import { lstat, open } from "node:fs/promises";
import { dirname, isAbsolute, parse, resolve } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);
const LIMIT = 64 * 1024;
const unsafe = () => new Error("OPENAI_SOURCE_UNSAFE");
const validToken = (value: unknown): value is string =>
  typeof value === "string" &&
  value.length > 0 &&
  value.length <= 8192 &&
  /^[A-Za-z0-9._~+/-]+=*$/.test(value);

async function safeMetadata(path: string, file: boolean): Promise<Stats> {
  const stat = await lstat(path);
  const uid = process.geteuid?.();
  if (
    uid === undefined ||
    (stat.uid !== uid && stat.uid !== 0) ||
    (file &&
      (stat.uid !== uid || !stat.isFile() || (stat.mode & 0o077) !== 0)) ||
    (!file &&
      (!stat.isDirectory() ||
        ((stat.mode & 0o022) !== 0 &&
          !(stat.uid === 0 && (stat.mode & 0o1000) !== 0))))
  )
    throw unsafe();
  // Darwin's ls -le prints '+' and numbered ACEs for ACLs. Extended attributes
  // ('@') are unrelated. An unavailable inspector cannot establish safety.
  if (process.platform !== "darwin") throw unsafe();
  const { stdout } = await run("/bin/ls", ["-lde", path], {
    timeout: 500,
    maxBuffer: 8192,
  });
  const first = stdout.split("\n", 1)[0] ?? "";
  if (
    !/^[-d][rwxStTs-]{9}[ +@]/.test(first) ||
    first[10] === "+" ||
    /\n\s*\d+:/.test(stdout)
  )
    throw unsafe();
  return stat;
}

function same(a: Stats, b: Stats): boolean {
  return (
    a.dev === b.dev &&
    a.ino === b.ino &&
    a.mode === b.mode &&
    a.uid === b.uid &&
    a.size === b.size &&
    a.mtimeMs === b.mtimeMs &&
    a.ctimeMs === b.ctimeMs
  );
}
function sameDirectory(a: Stats, b: Stats): boolean {
  return (
    a.dev === b.dev && a.ino === b.ino && a.mode === b.mode && a.uid === b.uid
  );
}

/** Reads only an explicitly named private source. The hook models replacement races in tests. */
export async function readAccessToken(
  path: string,
  fixture?: { afterOpen?: () => Promise<void> },
): Promise<string> {
  try {
    if (!isAbsolute(path) || resolve(path) !== path) throw unsafe();
    let dir = dirname(path);
    const ancestors: string[] = [];
    while (true) {
      ancestors.push(dir);
      if (dir === parse(dir).root) break;
      dir = dirname(dir);
    }
    const before = await Promise.all(
      ancestors.map((part) => safeMetadata(part, false)),
    );
    const sourceBefore = await safeMetadata(path, true);
    const handle = await open(
      path,
      constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
    );
    try {
      await fixture?.afterOpen?.();
      const opened = await handle.stat();
      if (!same(sourceBefore, opened) || opened.size > LIMIT) throw unsafe();
      const bytes = Buffer.alloc(LIMIT + 1);
      let used = 0;
      while (used < bytes.length) {
        const { bytesRead } = await handle.read(
          bytes,
          used,
          bytes.length - used,
          used,
        );
        if (!bytesRead) break;
        used += bytesRead;
      }
      if (used > LIMIT) throw unsafe();
      const after = await Promise.all(
        ancestors.map((part) => safeMetadata(part, false)),
      );
      if (
        after.some((stat, index) => !sameDirectory(before[index]!, stat)) ||
        !same(opened, await handle.stat()) ||
        !same(opened, await safeMetadata(path, true))
      )
        throw unsafe();
      const parsed: unknown = JSON.parse(
        bytes.subarray(0, used).toString("utf8"),
      );
      const token = (parsed as { tokens?: { access_token?: unknown } })?.tokens
        ?.access_token;
      if (!validToken(token)) throw unsafe();
      return token;
    } finally {
      await handle.close();
    }
  } catch {
    throw unsafe();
  }
}
