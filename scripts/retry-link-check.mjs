import { spawnSync } from "node:child_process";
import {
  mkdtempSync,
  readFileSync,
  rmdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function reportEntries(entriesBySource) {
  return Object.entries(entriesBySource).flatMap(([source, entries]) =>
    entries.map((entry) => ({ ...entry, source })),
  );
}

function rescan(urls) {
  const directory = mkdtempSync(join(tmpdir(), "kiki-link-rescan-"));
  const input = join(directory, "links.html");
  try {
    // Explicit HTML destinations preserve punctuation that plain-text extraction trims.
    const links = Array.from(urls, (url) => {
      const href = url
        .replaceAll("&", "&amp;")
        .replaceAll('"', "&quot;")
        .replaceAll("<", "&lt;")
        .replaceAll(">", "&gt;");
      return `<a href="${href}">Link</a>\n`;
    });
    writeFileSync(input, links.join(""));
    return spawnSync(
      "lychee",
      [
        "--config",
        "lychee.toml",
        "--format",
        "json",
        "--verbose",
        "--no-progress",
        "--max-retries",
        "0",
        input,
      ],
      { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] },
    );
  } finally {
    rmSync(input, { force: true });
    rmdirSync(directory);
  }
}

function retryLinks(urls) {
  console.log(`Rescanning ${urls.size} external URL(s) after HTTP 503.`);
  const retry = rescan(urls);

  if (retry.error) throw retry.error;
  if (retry.status !== 0 && retry.status !== 2) {
    throw new Error(`Lychee rescan failed (${retry.signal ?? retry.status}).`);
  }

  const { success_map: successMap } = JSON.parse(retry.stdout);
  const recovered = new Set();
  for (const { url } of reportEntries(successMap)) {
    if (!urls.has(url)) continue;
    console.log(`Recovered after HTTP 503: ${url}`);
    recovered.add(url);
  }
  return recovered;
}

function resolveLinkCheck(exitCode, reportPath) {
  if (exitCode !== "0" && exitCode !== "2") {
    throw new Error(
      `Initial Lychee scan failed (exit code: ${exitCode || "missing"}).`,
    );
  }

  const report = JSON.parse(readFileSync(reportPath, "utf8"));
  if (!Number.isInteger(report.total) || report.total < 1) {
    throw new Error("Initial Lychee scan reported no links.");
  }
  if (exitCode === "0") return 0;

  const failures = [
    ...reportEntries(report.error_map),
    ...reportEntries(report.timeout_map),
  ];
  if (failures.length === 0) {
    throw new Error(
      "Initial Lychee scan failed without reporting failed links.",
    );
  }

  const isExternal503 = ({ url, status }) =>
    status.code === 503 && /^https?:\/\//.test(url);
  const urls = new Set(failures.filter(isExternal503).map(({ url }) => url));
  const recovered = urls.size ? retryLinks(urls) : new Set();
  const unresolved = failures.filter(
    (entry) => !isExternal503(entry) || !recovered.has(entry.url),
  );

  for (const { source, span, url, status } of unresolved) {
    const location = span ? `${source}:${span.line}` : source;
    console.error(`Unresolved: ${location} ${url} (${status.text})`);
  }
  return unresolved.length ? 2 : 0;
}

const [, , exitCode, reportPath] = process.argv;
process.exitCode = resolveLinkCheck(exitCode, reportPath);
