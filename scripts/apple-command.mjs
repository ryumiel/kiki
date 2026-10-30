import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { closeSync, openSync, readFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";

export function processGroupAlive(pid) {
  try {
    process.kill(-pid, 0);
    return true;
  } catch (error) {
    if (error.code === "ESRCH") return false;
    throw error;
  }
}

export async function runOwnedCommand(
  executable,
  args,
  { cwd, env, stdoutPath, stderrPath, timeoutMs },
) {
  const stdout = openSync(stdoutPath, "wx");
  const stderr = openSync(stderrPath, "wx");
  const child = spawn(executable, args, {
    cwd,
    env,
    detached: true,
    stdio: ["ignore", stdout, stderr],
  });
  closeSync(stdout);
  closeSync(stderr);
  let interruption;
  let spawnError;
  let exit;
  const onInt = () => {
    interruption = "SIGINT";
  };
  const onTerm = () => {
    interruption = "SIGTERM";
  };
  child.once("error", (error) => {
    spawnError = error;
  });
  child.once("exit", (code, signal) => {
    exit = { code, signal };
  });
  process.on("SIGINT", onInt);
  process.on("SIGTERM", onTerm);
  const deadline = Date.now() + timeoutMs;
  try {
    while (!exit && !spawnError && !interruption && Date.now() < deadline)
      await delay(50);
    if (spawnError) throw spawnError;
    assert(!interruption, `Qualification interrupted: ${interruption}`);
    assert(exit, "Qualification command timed out");
    assert.deepEqual(
      exit,
      { code: 0, signal: null },
      "Qualification command failed",
    );
    assert(
      !processGroupAlive(child.pid),
      "Command left owned descendants running",
    );
    return readFileSync(stdoutPath, "utf8");
  } finally {
    try {
      if (child.pid && processGroupAlive(child.pid)) {
        process.kill(-child.pid, "SIGINT");
        const deadline = Date.now() + 10_000;
        while (processGroupAlive(child.pid) && Date.now() < deadline)
          await delay(25);
        if (processGroupAlive(child.pid)) process.kill(-child.pid, "SIGKILL");
        const killed = Date.now() + 2_000;
        while (processGroupAlive(child.pid) && Date.now() < killed)
          await delay(25);
        assert(
          !processGroupAlive(child.pid),
          "Cannot prove command process group cleanup",
        );
      }
    } finally {
      process.off("SIGINT", onInt);
      process.off("SIGTERM", onTerm);
    }
  }
}
