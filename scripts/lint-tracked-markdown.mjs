import { execFileSync } from "node:child_process";

function getTrackedMarkdownFiles() {
  const output = execFileSync("git", ["ls-files", "*.md"], {
    encoding: "utf8",
  });

  return output
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

function main() {
  const files = getTrackedMarkdownFiles();

  if (files.length === 0) {
    console.log("No tracked Markdown files found.");
    return;
  }

  execFileSync(
    process.execPath,
    [
      process.env.npm_execpath,
      "exec",
      "--no",
      "--",
      "markdownlint-cli2",
      "--config",
      ".markdownlint.json",
      ...files,
    ],
    {
      stdio: "inherit",
    },
  );
}

if (!process.env.npm_execpath) {
  execFileSync("git", ["--version"], {
    stdio: "inherit",
  });
  throw new Error(
    "npm_execpath is not set. Run this script via `npm run lint:markdown`.",
  );
}

main();
