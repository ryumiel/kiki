import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
} from "node:fs";
import { createServer } from "node:net";
import { constants } from "node:os";
import { join, sep } from "node:path";
import { fileURLToPath } from "node:url";

const desktop = realpathSync(
  fileURLToPath(new URL("../desktop", import.meta.url)),
);
const scratchParent = join(desktop, ".ephemeral");
const dist = join(desktop, "dist");
const backup = join(scratchParent, "validation-bundle-previous");

function files(path) {
  if (!lstatSync(path).isDirectory()) {
    throw new Error(`Expected a real bundle directory: ${path}`);
  }
  return readdirSync(path, { recursive: true, withFileTypes: true })
    .filter((entry) => !entry.isDirectory())
    .map((entry) => {
      if (!entry.isFile()) {
        throw new Error(`Expected a regular bundle file: ${entry.name}`);
      }
      return join(entry.parentPath, entry.name).slice(path.length + 1);
    })
    .sort();
}

async function acquirePublicationLock() {
  // Windows paths that differ only in casing must share one lock.
  const { dev, ino } = statSync(desktop, { bigint: true });
  const id = createHash("sha256").update(`${dev}:${ino}`).digest("hex");
  const name = `kiki-desktop-bundle-${id.slice(0, 24)}`;
  // The OS releases the endpoint when the publishing process exits.
  const endpoint =
    process.platform === "win32"
      ? { path: `\\\\.\\pipe\\${name}` }
      : process.platform === "linux"
        ? { path: `\0${name}` }
        : {
            host: "127.0.0.1",
            port: 15000 + (Number.parseInt(id.slice(0, 4), 16) % 15000),
          };
  const lock = createServer((connection) => connection.destroy());
  await new Promise((resolve, reject) => {
    lock.once("error", reject);
    lock.listen(endpoint, resolve);
  });
  return lock;
}

function removeScratchDirectory(path) {
  if (
    !lstatSync(path).isDirectory() ||
    !realpathSync(path).startsWith(realpathSync(scratchParent) + sep)
  ) {
    throw new Error(
      `Refusing to remove a directory outside Desktop staging: ${path}`,
    );
  }
  rmSync(path, { recursive: true });
}

function recoverPublication() {
  if (!existsSync(backup)) return;
  if (!lstatSync(backup).isDirectory()) {
    throw new Error(`Expected a real bundle backup directory: ${backup}`);
  }
  if (existsSync(dist)) {
    if (!lstatSync(dist).isDirectory()) {
      throw new Error(`Expected a real bundle directory: ${dist}`);
    }
    removeScratchDirectory(backup);
  } else {
    renameSync(backup, dist);
  }
}

function publish(candidate) {
  const candidateFiles = files(candidate);
  const hadDist = existsSync(dist);
  if (!candidateFiles.includes("index.html")) {
    throw new Error("Desktop bundle is missing index.html");
  }
  if (hadDist) {
    const existingFiles = files(dist);
    const identical =
      existingFiles.length === candidateFiles.length &&
      candidateFiles.every(
        (file, index) =>
          file === existingFiles[index] &&
          readFileSync(join(dist, file)).equals(
            readFileSync(join(candidate, file)),
          ),
      );
    if (identical) return false;
    renameSync(dist, backup);
  }
  try {
    renameSync(candidate, dist);
  } catch (error) {
    if (hadDist) renameSync(backup, dist);
    throw error;
  }
  return true;
}

export async function openDesktopValidationBundle() {
  mkdirSync(scratchParent, { recursive: true });
  if (!realpathSync(scratchParent).startsWith(desktop + sep)) {
    throw new Error(`Desktop validation staging must stay inside ${desktop}`);
  }
  const lock = await acquirePublicationLock();
  return {
    build: buildAndPublish,
    close: () => new Promise((resolve) => lock.close(resolve)),
  };
}

function buildAndPublish(env) {
  const npm = env.npm_execpath;
  if (!npm) throw new Error("Run via npm run validate:local");
  recoverPublication();
  // An interrupted builder may still hold its output directory open.
  const staged = mkdtempSync(join(scratchParent, "validation-bundle-"));
  try {
    const result = spawnSync(
      process.execPath,
      [npm, "run", "build", "--", "--outDir", staged],
      { cwd: desktop, env, stdio: "inherit" },
    );
    if (result.status === 0) {
      const changed = publish(staged);
      recoverPublication();
      console.log(changed ? "Desktop dist updated" : "Desktop dist reused");
    }
    return result;
  } finally {
    if (existsSync(staged)) removeScratchDirectory(staged);
  }
}

if (import.meta.main) {
  const bundle = await openDesktopValidationBundle();
  try {
    const result = bundle.build(process.env);
    if (result.error) throw result.error;
    process.exitCode =
      result.status ??
      (result.signal ? 128 + (constants.signals[result.signal] ?? 0) : 1);
  } finally {
    await bundle.close();
  }
}
