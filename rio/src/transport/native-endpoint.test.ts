import { execFileSync, spawn } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { afterEach, expect, it } from "vitest";
import { listenNativeEndpoint } from "./native-endpoint";

const roots: string[] = [];
const itMac = it.skipIf(process.platform !== "darwin");
afterEach(() => {
  for (const root of roots.splice(0))
    rmSync(root, { recursive: true, force: true });
});
function root() {
  const directory = mkdtempSync("/private/tmp/kn-");
  chmodSync(directory, 0o700);
  roots.push(directory);
  return directory;
}

itMac(
  "binds a private endpoint exclusively and removes only its owned socket",
  async () => {
    const directory = root();
    const endpoint = await listenNativeEndpoint(directory, (socket) =>
      socket.end(),
    );
    expect(endpoint.path).toBe(
      join(directory, "runtime/rio-client/control.sock"),
    );
    await expect(listenNativeEndpoint(directory, () => {})).rejects.toThrow(
      /already exists/,
    );
    await new Promise<void>((resolve, reject) => {
      const client = connect(endpoint.path);
      client.once("end", resolve);
      client.once("error", reject);
    });
    await endpoint.close();
    expect(existsSync(endpoint.path)).toBe(false);
  },
);

itMac(
  "refuses unsafe existing directories and symlink ancestors without repairing them",
  async () => {
    const directory = root();
    mkdirSync(join(directory, "runtime"), { mode: 0o777 });
    chmodSync(join(directory, "runtime"), 0o777);
    await expect(listenNativeEndpoint(directory, () => {})).rejects.toThrow(
      /unsafe/,
    );
    expect(existsSync(join(directory, "runtime/rio-client"))).toBe(false);
    const other = root();
    symlinkSync(other, join(other, "link"));
    await expect(
      listenNativeEndpoint(join(other, "link"), () => {}),
    ).rejects.toThrow(/unsafe/);
  },
);

itMac(
  "refuses a preexisting endpoint even when it is a stale ordinary file",
  async () => {
    const directory = root();
    mkdirSync(join(directory, "runtime/rio-client"), {
      recursive: true,
      mode: 0o700,
    });
    writeFileSync(join(directory, "runtime/rio-client/control.sock"), "stale");
    await expect(listenNativeEndpoint(directory, () => {})).rejects.toThrow(
      /already exists/,
    );
  },
);

itMac("does not let a concurrent process replace the bound owner", async () => {
  const directory = root();
  const endpoint = await listenNativeEndpoint(directory, (socket) =>
    socket.end(),
  );
  const child = spawn(
    process.execPath,
    [
      "-r",
      "ts-node/register/transpile-only",
      "-e",
      "require('./src/transport/native-endpoint').listenNativeEndpoint(process.argv[1],()=>{}).then(()=>process.exit(2),e=>{process.stdout.write(e.message);process.exit(0)})",
      directory,
    ],
    { cwd: process.cwd(), stdio: ["ignore", "pipe", "pipe"] },
  );
  const chunks: Buffer[] = [];
  child.stdout.on("data", (chunk) => chunks.push(chunk));
  const code = await new Promise<number | null>((resolve) =>
    child.once("exit", resolve),
  );
  expect(code).toBe(0);
  expect(Buffer.concat(chunks).toString()).toMatch(/already exists/);
  await endpoint.close();
});

itMac(
  "refuses ACL-granted write authority even when POSIX mode is private",
  async () => {
    const directory = root();
    execFileSync("/bin/chmod", ["+a", "everyone allow add_file", directory]);
    await expect(listenNativeEndpoint(directory, () => {})).rejects.toThrow(
      /unsafe native endpoint ACL/,
    );
  },
);

itMac("preserves a replacement file during owned cleanup", async () => {
  const directory = root();
  const endpoint = await listenNativeEndpoint(directory, (socket) =>
    socket.end(),
  );
  unlinkSync(endpoint.path);
  writeFileSync(endpoint.path, "replacement");
  await endpoint.close();
  expect(readFileSync(endpoint.path, "utf8")).toBe("replacement");
});

itMac(
  "does not remove a replacement directory during owned cleanup",
  async () => {
    const directory = root();
    const endpoint = await listenNativeEndpoint(directory, (socket) =>
      socket.end(),
    );
    const parent = join(directory, "runtime");
    const original = join(parent, "rio-client");
    const moved = join(parent, "rio-client-original");
    renameSync(original, moved);
    mkdirSync(original, { mode: 0o700 });
    await endpoint.close();
    expect(existsSync(original)).toBe(true);
  },
);
