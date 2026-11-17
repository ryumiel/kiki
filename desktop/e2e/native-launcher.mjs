import { spawn } from "node:child_process";
import { existsSync } from "node:fs";

// Private IPC gates separate root ownership, frontend ownership and application startup.
const [
  cliPath,
  config,
  vitePath,
  frontendCwd,
  initializerPath,
  initializerPrefix,
] = process.argv.slice(2);
let frontend;
let application;
let applicationExit;
let initializer;
let initializing = false;
let frontendExited = false;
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
      frontendExited = true;
      if (!application && !initializing) process.exit(1);
      finishIfExited();
    });
  }
  if (
    message?.type === "start-application" &&
    frontend &&
    frontend.exitCode === null &&
    !application
  ) {
    if (initializing) return;
    initializing = true;
    if (!initializerPath || !existsSync(initializerPath)) {
      console.error(
        "Prebuild required: cargo build --locked -p kiki-desktop --bin kiki-desktop",
      );
      process.exit(1);
    }
    initializer = spawn(
      initializerPath,
      [
        ...(initializerPrefix ? [initializerPrefix] : []),
        "--initialize-identity",
      ],
      {
        cwd: process.cwd(),
        stdio: "inherit",
        windowsHide: true,
        env: process.env,
      },
    );
    const timer = setTimeout(() => initializer.kill(), 30000);
    initializer.once("error", (error) => {
      console.error(error);
    });
    initializer.once("close", (code) => {
      clearTimeout(timer);
      initializing = false;
      if (
        code !== 0 ||
        frontendExited ||
        !frontend ||
        frontend.exitCode !== null
      ) {
        console.error(
          "Identity initialization failed or frontend exited before launch",
        );
        process.exit(1);
      }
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
    });
  }
});
process.send?.({ type: "ready" });
