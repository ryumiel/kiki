import { spawn } from "node:child_process";

// Private IPC gates separate root ownership, frontend ownership and application startup.
const [cliPath, config, vitePath, frontendCwd] = process.argv.slice(2);
let frontend;
let application;
let applicationExit;
function finishIfExited() {
  if (
    application &&
    application.exitCode !== null &&
    frontend?.exitCode !== null
  )
    process.exit(applicationExit ?? 1);
}
process.on("disconnect", () => {
  if (!frontend) process.exit(0);
});
process.on("message", (message) => {
  if (message?.type === "start-frontend" && !frontend) {
    frontend = spawn(process.execPath, [vitePath], {
      cwd: frontendCwd,
      stdio: "inherit",
      windowsHide: true,
      env: process.env,
    });
    frontend.once("error", (error) => {
      console.error(error);
      process.exit(1);
    });
    frontend.once("exit", () => {
      if (!application) process.exit(1);
      finishIfExited();
    });
  }
  if (
    message?.type === "start-application" &&
    frontend &&
    frontend.exitCode === null &&
    !application
  ) {
    application = spawn(
      process.execPath,
      [cliPath, "dev", "--config", config],
      {
        cwd: process.cwd(),
        stdio: "inherit",
        windowsHide: true,
        env: process.env,
      },
    );
    application.once("error", (error) => {
      console.error(error);
      process.exit(1);
    });
    application.once("exit", (code) => {
      applicationExit = code ?? 1;
      process.send?.({ type: "application-exit", code: applicationExit });
      finishIfExited();
    });
  }
});
process.send?.({ type: "ready" });
