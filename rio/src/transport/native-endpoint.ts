/** Private, exclusively owned Unix listener for the local native client. */

import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import * as fs from "node:fs";
import * as net from "node:net";
import * as path from "node:path";

const profile: { socket_relative_path: string; max_socket_path_bytes: number } =
  require("../../../contracts/native-client-v2.json");

export interface NativeEndpoint {
  readonly path: string;
  close(): Promise<void>;
}

type CreatedDirectory = { path: string; dev: number; ino: number };

function removeOwnedDirectories(created: CreatedDirectory[]): void {
  for (const directory of created.reverse()) {
    try {
      const entry = fs.lstatSync(directory.path);
      if (
        entry.isDirectory() &&
        entry.dev === directory.dev &&
        entry.ino === directory.ino
      )
        fs.rmdirSync(directory.path);
    } catch {
      /* Missing, replaced or nonempty directories are not ours to remove. */
    }
  }
}

function inspect(directory: string, isPrivate: boolean): void {
  const entry = fs.lstatSync(directory);
  if (!entry.isDirectory() || entry.isSymbolicLink())
    throw new Error(`unsafe native endpoint ancestor: ${directory}`);
  if (entry.uid !== process.getuid?.() && entry.uid !== 0)
    throw new Error(`unsafe native endpoint owner: ${directory}`);
  const systemSticky =
    !isPrivate && entry.uid === 0 && (entry.mode & 0o7777) === 0o1777;
  if (
    (!systemSticky && (entry.mode & 0o022) !== 0) ||
    (isPrivate &&
      (entry.uid !== process.getuid?.() || (entry.mode & 0o777) !== 0o700))
  )
    throw new Error(`unsafe native endpoint permissions: ${directory}`);
  if (process.platform !== "darwin")
    throw new Error("native endpoint ACL inspection requires macOS");
  // A deny entry is benign. Any allow ACL is refused: POSIX mode alone cannot
  // prove it does not grant another local principal write/replace authority.
  const listing = execFileSync("/bin/ls", ["-lde", directory], {
    encoding: "utf8",
    timeout: 1000,
    maxBuffer: 8192,
  });
  if (
    listing
      .split("\n")
      .slice(1)
      .some((line) => /\ballow\b/.test(line))
  )
    throw new Error(`unsafe native endpoint ACL: ${directory}`);
}

export function nativeEndpointPath(root: string): string {
  if (!path.isAbsolute(root))
    throw new Error("native endpoint root must be absolute");
  const socket = path.join(root, profile.socket_relative_path);
  if (Buffer.byteLength(socket, "utf8") > profile.max_socket_path_bytes)
    throw new Error(
      "native endpoint path is too long; choose a shorter shared KIKI_DATA_DIR",
    );
  return socket;
}

async function closeOwned(
  server: net.Server,
  socketPath: string,
  identity: fs.Stats,
): Promise<void> {
  // Node removes its Unix path in Server.close(). Preserve a replacement while
  // the listener closes, then restore that same directory entry.
  let preserved: string | null = null;
  try {
    const entry = fs.lstatSync(socketPath);
    if (
      !entry.isSocket() ||
      entry.dev !== identity.dev ||
      entry.ino !== identity.ino
    ) {
      preserved = `${socketPath}.preserved-${randomBytes(8).toString("hex")}`;
      fs.renameSync(socketPath, preserved);
    }
  } catch (error) {
    if (
      !(error instanceof Error) ||
      !("code" in error) ||
      error.code !== "ENOENT"
    )
      throw error;
  }
  await new Promise<void>((resolve) => server.close(() => resolve()));
  if (preserved) {
    try {
      fs.lstatSync(socketPath);
      throw new Error("native endpoint replacement restore conflict");
    } catch (error) {
      if (
        !(error instanceof Error) ||
        !("code" in error) ||
        error.code !== "ENOENT"
      )
        throw error;
    }
    fs.renameSync(preserved, socketPath);
  }
  try {
    const entry = fs.lstatSync(socketPath);
    if (
      entry.isSocket() &&
      entry.dev === identity.dev &&
      entry.ino === identity.ino
    )
      fs.unlinkSync(socketPath);
  } catch (error) {
    if (
      !(error instanceof Error) ||
      !("code" in error) ||
      error.code !== "ENOENT"
    )
      throw error;
  }
}

export async function listenNativeEndpoint(
  root: string,
  onConnection: (socket: net.Socket) => void,
): Promise<NativeEndpoint> {
  const socketPath = nativeEndpointPath(root);
  const components = path.resolve(root).split(path.sep).filter(Boolean);
  const rootDepth = components.length;
  const created: CreatedDirectory[] = [];
  let current = path.parse(socketPath).root;
  let server: net.Server | null = null;
  let boundIdentity: fs.Stats | null = null;
  try {
    inspect(current, false);
    for (const [index, component] of components
      .concat(["runtime", "rio-client"])
      .entries()) {
      current = path.join(current, component);
      const privateChain = index >= rootDepth - 1;
      try {
        inspect(current, privateChain);
      } catch (error) {
        if (
          !(error instanceof Error) ||
          !("code" in error) ||
          error.code !== "ENOENT"
        )
          throw error;
        const parent = fs.lstatSync(path.dirname(current));
        if (
          parent.uid !== process.getuid?.() &&
          !(parent.uid === 0 && (parent.mode & 0o7777) === 0o1777)
        )
          throw new Error(
            `unsafe missing native endpoint ancestor: ${current}`,
          );
        fs.mkdirSync(current, { mode: 0o700 });
        const newDirectory = fs.lstatSync(current);
        created.push({
          path: current,
          dev: newDirectory.dev,
          ino: newDirectory.ino,
        });
        inspect(current, true);
      }
    }
    try {
      fs.lstatSync(socketPath);
      throw new Error(
        `native endpoint already exists: ${socketPath}; stop the owner or remove it manually`,
      );
    } catch (error) {
      if (
        !(error instanceof Error) ||
        !("code" in error) ||
        error.code !== "ENOENT"
      )
        throw error;
    }
    const listener = net.createServer(onConnection);
    server = listener;
    await new Promise<void>((resolve, reject) => {
      listener.once("error", reject);
      listener.listen(socketPath, () => {
        listener.off("error", reject);
        resolve();
      });
    });
    boundIdentity = fs.lstatSync(socketPath);
    fs.chmodSync(socketPath, 0o600);
    const identity = fs.lstatSync(socketPath);
    if (!identity.isSocket() || identity.uid !== process.getuid?.())
      throw new Error("unsafe native endpoint after bind");
    let closed = false;
    return {
      path: socketPath,
      close: async () => {
        if (closed) return;
        closed = true;
        await closeOwned(listener, socketPath, identity);
        removeOwnedDirectories(created);
      },
    };
  } catch (error) {
    if (server?.listening && boundIdentity)
      await closeOwned(server, socketPath, boundIdentity);
    else if (server?.listening) {
      const listeningServer = server;
      await new Promise<void>((resolve) =>
        listeningServer.close(() => resolve()),
      );
    }
    removeOwnedDirectories(created);
    throw error;
  }
}
