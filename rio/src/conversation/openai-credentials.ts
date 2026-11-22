import { execFile } from "node:child_process";
import { constants, type Stats } from "node:fs";
import { lstat, open } from "node:fs/promises";
import { dirname, isAbsolute, parse, resolve } from "node:path";
import { promisify } from "node:util";
import { readWindowsAccessToken } from "./openai-credentials-windows";

const run = promisify(execFile);
const LIMIT = 64 * 1024;
const unsafe = () => new Error("OPENAI_SOURCE_UNSAFE");
const ACL_RIGHTS = new Set([
  "delete",
  "readattr",
  "writeattr",
  "readextattr",
  "writeextattr",
  "readsecurity",
  "writesecurity",
  "chown",
  "list",
  "search",
  "add_file",
  "add_subdirectory",
  "delete_child",
  "read",
  "write",
  "append",
  "execute",
]);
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
  // Darwin's ls -le prints numbered ACL entries. An '@' can coexist with an
  // ACL, so inspect the entries even when '+' is not the mode marker.
  if (process.platform !== "darwin") throw unsafe();
  const { stdout } = await run("/bin/ls", ["-lde", path], {
    timeout: 500,
    maxBuffer: 8192,
  });
  if (!stdout.endsWith("\n")) throw unsafe();
  const [first = "", ...entries] = stdout.slice(0, -1).split("\n");
  if (
    !/^[-d][rwxStTs-]{9}[ +@]/.test(first) ||
    (first[10] === "+" && entries.length === 0) ||
    (first[10] === " " && entries.length !== 0)
  )
    throw unsafe();
  for (const [index, entry] of entries.entries()) {
    const fields = entry.trim().split(/\s+/);
    const [kind, name, extra] = (fields[1] ?? "").split(":");
    if (
      fields.length !== 4 ||
      fields[0] !== `${index}:` ||
      (kind !== "user" && kind !== "group") ||
      !name ||
      extra !== undefined ||
      fields[2] !== "deny" ||
      !(fields[3] ?? "").split(",").every((right) => ACL_RIGHTS.has(right))
    )
      throw unsafe();
  }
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
    if (process.platform === "win32") {
      const token = await readWindowsAccessToken(path);
      if (!validToken(token)) throw unsafe();
      return token;
    }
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
