import { execFileSync } from "node:child_process";
import { lstatSync, readdirSync } from "node:fs";
import { join } from "node:path";

// Report renames as delete/add so both extensions select checks.
const fields = execFileSync(
  "git",
  ["diff", "--cached", "--name-status", "--no-renames", "-z", "--"],
  { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 },
).split("\0");
const checks = new Set();
const paths = [];
for (let i = 0; i < fields.length - 1; i += 2) {
  const file = fields[i + 1];
  if (file.endsWith(".md")) checks.add("markdown");
  if (file.endsWith(".rs")) checks.add("rust");
  if (file.startsWith("desktop/src/") && /\.tsx?$/.test(file))
    checks.add("launcher");
  if (/\.(css|js|json|jsonc|mjs|ts|tsx)$/.test(file)) checks.add("biome");
  if (fields[i] !== "D") paths.push(file);
}

const directories = new Map();
function checkCase(file) {
  let dir = ".";
  for (const part of file.split("/")) {
    if (!directories.has(dir)) {
      const entries = readdirSync(dir, { withFileTypes: true });
      directories.set(
        dir,
        new Map(entries.map((entry) => [entry.name, entry])),
      );
    }
    const entries = directories.get(dir);
    const entry = entries.get(part);
    if (!entry) {
      // On a case-sensitive volume a differently cased sibling is a separate
      // file. The staged path itself may have been deleted only on disk.
      if (!lstatSync(join(dir, part), { throwIfNoEntry: false })) return;
      const actual = [...entries.keys()].find(
        (name) => name.toLowerCase() === part.toLowerCase(),
      );
      if (actual) {
        console.error(
          `Case mismatch in ${JSON.stringify(file)}: disk has ${JSON.stringify(actual)}`,
        );
        checks.add("mismatch");
      }
      return;
    }
    if (!entry.isDirectory()) return; // Never traverse a working-tree symlink.
    dir = join(dir, part);
  }
}

if (checks.size) {
  for (const file of paths) checkCase(file);
  console.log([...checks].join(" "));
}
