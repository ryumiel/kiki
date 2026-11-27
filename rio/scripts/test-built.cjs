const { spawnSync } = require("node:child_process");
const { constants } = require("node:os");

const npm = process.env.npm_execpath;
if (!npm) throw new Error("Run via npm run validate");

const result = spawnSync(process.execPath, [npm, "test"], {
  stdio: "inherit",
  env: { ...process.env, KIKI_RIO_USE_PREBUILT_ENTRYPOINT: "1" },
});
if (result.error) throw result.error;
process.exitCode =
  result.status ?? (result.signal ? 128 + constants.signals[result.signal] : 1);
