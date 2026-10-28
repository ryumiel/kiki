import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

export interface CoreFixture {
  url: string;
  token: string;
  close(): Promise<void>;
}

/** Own the real Rust dispatcher; never auto-discover a running Core. */
export async function startCoreFixture(): Promise<CoreFixture> {
  if (process.env.KIKI_E2E_LIVE_CORE === "1") {
    const url = process.env.CORE_WS_URL;
    const token = process.env.KIKI_IPC_TOKEN;
    if (!url || !token)
      throw new Error("Live Core requires explicit URL and token");
    return { url, token, close: async () => {} };
  }
  const root = resolve(__dirname, "../../../..");
  const build = spawnSync(
    "cargo",
    [
      "test",
      "-p",
      "kiki-runtime",
      "--no-default-features",
      "--lib",
      "--locked",
      "--no-run",
      "--message-format=json",
    ],
    {
      cwd: root,
      encoding: "utf8",
      timeout: 180_000,
      maxBuffer: 8 * 1024 * 1024,
    },
  );
  if (build.error || build.status !== 0)
    throw new Error(
      `Core fixture build failed: ${build.error ?? build.stderr}`,
    );
  const executables = new Set<string>();
  for (const line of build.stdout.split("\n").filter(Boolean)) {
    const artifact = JSON.parse(line);
    if (
      artifact.reason === "compiler-artifact" &&
      artifact.target.name === "kiki_runtime" &&
      artifact.profile.test &&
      artifact.executable
    )
      executables.add(artifact.executable);
  }
  if (executables.size !== 1)
    throw new Error("Expected exactly one runtime test executable");
  const token = randomUUID();
  const child = spawn(
    [...executables][0],
    [
      "runtime::ws_connection::tests::rio_e2e_fixture_peer",
      "--exact",
      "--nocapture",
      // One peer runs serially; terse output keeps readiness on its own line.
      "--test-threads=1",
      "--format=terse",
    ],
    {
      cwd: root,
      env: {
        ...process.env,
        KIKI_RIO_E2E_PEER: "1",
        KIKI_RIO_E2E_TOKEN: token,
      },
      stdio: ["pipe", "pipe", "pipe"],
    },
  );
  let diagnostics = "";
  child.stdin.on("error", (error) => {
    // Exit status remains authoritative; consume EPIPE during failed setup.
    diagnostics = `${diagnostics}\nstdin: ${error.message}`.slice(-4096);
  });
  child.stderr.on("data", (chunk) => {
    diagnostics = (diagnostics + chunk.toString()).slice(-4096);
  });
  let spawnError: Error | undefined;
  child.on("error", (error) => {
    spawnError = error;
  });
  const exited = new Promise<number | null>((resolveExit) =>
    child.once("close", resolveExit),
  );
  const lines = createInterface({ input: child.stdout });
  let closed = false;
  async function close(): Promise<void> {
    if (closed) return;
    closed = true;
    child.stdin.end();
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      const code = await Promise.race([
        exited,
        new Promise<never>((_, reject) => {
          timer = setTimeout(
            () => reject(new Error("Core fixture shutdown timed out")),
            8000,
          );
        }),
      ]);
      if (spawnError || code !== 0)
        throw new Error(
          `Core fixture failed: ${spawnError ?? code}: ${diagnostics}`,
        );
    } finally {
      clearTimeout(timer);
      if (child.exitCode === null && child.signalCode === null) child.kill();
      await exited;
      lines.close();
    }
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const url = await Promise.race([
      new Promise<string>((resolveReady, rejectReady) => {
        lines.on("line", (line) => {
          const prefix = "KIKI_RIO_E2E_READY ";
          if (!line.startsWith(prefix)) return;
          try {
            const record = JSON.parse(line.slice(prefix.length));
            const address = new URL(record.url);
            if (
              address.protocol !== "ws:" ||
              address.hostname !== "127.0.0.1" ||
              !address.port ||
              address.port === "0"
            )
              throw new Error("Invalid fixture readiness endpoint");
            resolveReady(address.toString());
          } catch (error) {
            rejectReady(error);
          }
        });
      }),
      exited.then((code) => {
        throw new Error(
          `Core fixture exited before readiness: ${code}: ${diagnostics}`,
        );
      }),
      new Promise<never>((_, reject) => {
        timer = setTimeout(
          () => reject(new Error("Core fixture readiness timed out")),
          10_000,
        );
      }),
    ]);
    return { url, token, close };
  } catch (error) {
    await close();
    throw error;
  } finally {
    clearTimeout(timer);
  }
}
