/**
 * validate-doc-ports.mjs
 *
 * Extracts port constants from Rust/TypeScript source files and cross-references
 * every port mentioned in documentation. Exits 0 if all ports are known, 1 otherwise.
 *
 * Usage:
 *   node scripts/validate-doc-ports.mjs [--verbose] [extra-md-files...]
 */
import fs from "node:fs";
import path from "node:path";

const ROOT = path.resolve(import.meta.dirname, "..");
const verbose = process.argv.includes("--verbose");

// Well-known external / third-party ports that appear in docs but are not
// defined in our source code. Each entry has a brief reason for allowlisting.
const EXTERNAL_PORTS = new Map([
  [7778, "DCS-BIOS TCP server port (BIOSConfig.lua default)"],
  [9222, "Chrome DevTools Protocol (CDP) — used by Playwright E2E tests"],
  [
    33334,
    "VAICOM internal DCS-side port (RadioCommandDialogsPanel forwarding)",
  ],
]);

// ── Port extraction from source ──────────────────────────────────────────────

/** @returns {{ name: string, port: number, source: string }[]} */
function extractPorts() {
  const defs = [];

  const extract = (relPath, patterns) => {
    const abs = path.join(ROOT, relPath);
    if (!fs.existsSync(abs)) {
      console.error(`❌ Source file not found: ${relPath}`);
      process.exit(1);
    }
    const content = fs.readFileSync(abs, "utf8");
    for (const { re, name } of patterns) {
      const m = content.match(re);
      if (m) {
        defs.push({ name, port: Number(m[1]), source: relPath });
      }
    }
  };

  // Rust sources
  extract("crates/kiki-runtime/src/runtime/mod.rs", [
    {
      re: /const\s+DCS_BIOS_PORT\s*:\s*u16\s*=\s*(\d+)/,
      name: "DCS_BIOS_PORT",
    },
  ]);
  // Core WS, HTTP, and audio WS ports now live in the kiki-core config
  // registry as the single source of truth (see PRs #131 and #138). Each
  // regex anchors on the unique dot-key string, then requires the
  // `default_value` and the matching `env_var` to appear within the same
  // struct literal (bounded distance plus canonical field order). This
  // is more stable than a naive `key … default_value` match because it
  // fails fast if either field is missing or the env_var name drifts
  // from the dot-key.
  extract("crates/kiki-core/src/config_registry.rs", [
    {
      re: /key:\s*"core\.ws-port",[\s\S]{1,400}?default_value:\s*Some\("(\d+)"\),\s*env_var:\s*Some\("CORE_WS_PORT"\)/,
      name: "CORE_WS_PORT",
    },
    {
      re: /key:\s*"core\.http-port",[\s\S]{1,400}?default_value:\s*Some\("(\d+)"\),\s*env_var:\s*Some\("CORE_HTTP_PORT"\)/,
      name: "CORE_HTTP_PORT",
    },
    {
      re: /key:\s*"core\.audio-ws-port",[\s\S]{1,400}?default_value:\s*Some\("(\d+)"\),\s*env_var:\s*Some\("CORE_AUDIO_WS_PORT"\)/,
      name: "CORE_AUDIO_WS_PORT",
    },
  ]);
  extract("crates/kiki-dcs/src/dcs_lua/mod.rs", [
    {
      re: /const\s+DCS_LUA_DEFAULT_PORT\s*:\s*u16\s*=\s*(\d+)/,
      name: "DCS_LUA_DEFAULT_PORT",
    },
  ]);
  extract("crates/kiki-dcs/src/vaicom/mod.rs", [
    {
      re: /const\s+VAICOM_DEFAULT_PORT\s*:\s*u16\s*=\s*(\d+)/,
      name: "VAICOM_DEFAULT_PORT",
    },
    {
      re: /const\s+VAICOM_STATE_PORT\s*:\s*u16\s*=\s*(\d+)/,
      name: "VAICOM_STATE_PORT",
    },
    {
      re: /const\s+VAICOM_EVENTS_PORT\s*:\s*u16\s*=\s*(\d+)/,
      name: "VAICOM_EVENTS_PORT",
    },
  ]);

  extract("crates/kiki-runtime/src/rio_audio_sender.rs", [
    {
      re: /DEFAULT_RIO_URL: &str = "ws:\/\/127\.0\.0\.1:(\d+)\//,
      name: "DEFAULT_RIO_URL",
    },
  ]);

  extract("rio/src/conversation/role-voice.ts", [
    {
      re: /RIO_ROLE_VOICE_URL\s*\?\?\s*"http:\/\/127\.0\.0\.1:(\d+)"/,
      name: "RIO_ROLE_VOICE_URL",
    },
  ]);

  return defs;
}

// ── Markdown scanning ────────────────────────────────────────────────────────

/** Recursively collect .md files, excluding certain dirs. */
function collectMarkdownFiles(dir, excludeDirs) {
  const results = [];
  let entries;
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return results;
  }
  for (const entry of entries) {
    const full = path.join(dir, entry.name);
    const rel = path.relative(ROOT, full).replace(/\\/g, "/");
    if (entry.isDirectory()) {
      if (excludeDirs.some((ex) => rel.startsWith(ex) || rel === ex)) continue;
      results.push(...collectMarkdownFiles(full, excludeDirs));
    } else if (entry.isFile() && entry.name.endsWith(".md")) {
      results.push(full);
    }
  }
  return results;
}

/** Find port-like numbers in a markdown file. Returns [{ port, line, context }] */
function findPortReferences(filePath) {
  const content = fs.readFileSync(filePath, "utf8");
  const lines = content.split("\n");
  const refs = [];

  // Patterns that indicate a port number context:
  //   :PORT (in URLs or labels like WS:7200)
  //   "port PORT", "Port PORT", "(port PORT)"
  //   localhost:PORT, 127.0.0.1:PORT, 0.0.0.0:PORT
  //   port= port:
  const portPatterns = [
    // host:PORT or scheme:PORT patterns (WS:7200, TCP:44100, localhost:8080)
    /(?:localhost|127\.0\.0\.1|0\.0\.0\.0|WS|HTTP|TCP|UDP|ws|http|tcp|udp)\s*:\s*(\d{4,5})\b/g,
    // "port NNNN" / "(port NNNN)" / "port: NNNN"
    /\bport\s*[:=]?\s*(\d{4,5})\b/gi,
    // URL-style ws://host:PORT, http://host:PORT
    /(?:ws|http|tcp|udp)s?:\/\/[^:\s]+:(\d{4,5})\b/gi,
    // :PORT at end of IP-like context (239.255.50.10:5010)
    /\d+\.\d+\.\d+\.\d+:(\d{4,5})\b/g,
    // Explicit port assignments in code blocks: port = NNNN, port: NNNN
    /\bport\s*[=:]\s*(\d{4,5})\b/gi,
    // Parenthetical port references: (port NNNN) or ports NNNN
    /\bports?\s+(\d{4,5})\b/gi,
  ];

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const seen = new Set();
    for (const pattern of portPatterns) {
      pattern.lastIndex = 0;
      let match;
      match = pattern.exec(line);
      while (match !== null) {
        const port = Number(match[1]);
        // Only consider 4-5 digit numbers in plausible port range
        if (port >= 1024 && port <= 65535 && !seen.has(port)) {
          seen.add(port);
          refs.push({ port, line: i + 1, context: line.trim() });
        }
        match = pattern.exec(line);
      }
    }
  }
  return refs;
}

// ── Main ─────────────────────────────────────────────────────────────────────

function main() {
  const portDefs = extractPorts();
  const knownPorts = new Set(portDefs.map((d) => d.port));
  // Merge external allowlisted ports
  for (const [port] of EXTERNAL_PORTS) {
    knownPorts.add(port);
  }

  if (verbose) {
    console.log("Known ports (extracted from source):");
    for (const d of portDefs) {
      console.log(`  ${d.name} = ${d.port}  (${d.source})`);
    }
    if (EXTERNAL_PORTS.size > 0) {
      console.log("\nExternal allowlisted ports:");
      for (const [port, reason] of EXTERNAL_PORTS) {
        console.log(`  ${port} — ${reason}`);
      }
    }
    console.log();
  }

  // Gather markdown files to scan
  const excludeDirs = [
    "docs/archive",
    "third_party",
    "node_modules",
    "target",
    ".git",
    ".sisyphus",
    "rio/node_modules",
    "desktop/node_modules",
  ];

  const mdFiles = [];

  // Explicit top-level files
  for (const f of ["AGENTS.md", "README.md", "MAP.md"]) {
    const abs = path.join(ROOT, f);
    if (fs.existsSync(abs)) mdFiles.push(abs);
  }

  // rio/README.md
  const agentReadme = path.join(ROOT, "rio", "README.md");
  if (fs.existsSync(agentReadme)) mdFiles.push(agentReadme);

  // docs/ tree
  mdFiles.push(...collectMarkdownFiles(path.join(ROOT, "docs"), excludeDirs));

  // Extra files passed as CLI args (for testing)
  const extraArgs = process.argv.slice(2).filter((a) => !a.startsWith("--"));
  for (const extra of extraArgs) {
    const abs = path.isAbsolute(extra)
      ? extra
      : path.join(process.cwd(), extra);
    if (fs.existsSync(abs) && abs.endsWith(".md")) {
      mdFiles.push(abs);
    } else if (fs.existsSync(abs)) {
      // Support non-.md files for testing (e.g. /tmp/test.md might not resolve on Windows)
      mdFiles.push(abs);
    }
  }

  // Deduplicate
  const uniqueFiles = [...new Set(mdFiles.map((f) => path.resolve(f)))];

  let errors = 0;
  let totalRefs = 0;

  for (const file of uniqueFiles) {
    const rel = path.relative(ROOT, file).replace(/\\/g, "/");
    const refs = findPortReferences(file);

    for (const ref of refs) {
      totalRefs++;
      if (!knownPorts.has(ref.port)) {
        errors++;
        console.log(`❌ ${rel}:${ref.line} — unknown port ${ref.port}`);
        if (verbose) {
          console.log(`   ${ref.context}`);
        }
      } else if (verbose) {
        const def = portDefs.find((d) => d.port === ref.port);
        const label = def
          ? def.name
          : EXTERNAL_PORTS.get(ref.port) || "allowlisted";
        console.log(`  ✅ ${rel}:${ref.line} — port ${ref.port} (${label})`);
      }
    }
  }

  console.log();
  if (errors > 0) {
    console.log(
      `❌ ${errors} unknown port reference(s) found in documentation.`,
    );
    process.exit(1);
  } else {
    console.log(
      `✅ All ${totalRefs} port references across ${uniqueFiles.length} files match known source constants.`,
    );
    if (verbose) {
      console.log(
        `   Known ports: ${[...knownPorts].sort((a, b) => a - b).join(", ")}`,
      );
    }
    process.exit(0);
  }
}

main();
