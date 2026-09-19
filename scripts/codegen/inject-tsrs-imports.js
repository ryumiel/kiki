#!/usr/bin/env node
/**
 * Post-codegen import injector for ts-rs-emitted files.
 *
 * ts-rs emits the string supplied to `#[ts(type = "…")]` verbatim into
 * the generated `.ts` file with no `import` line. This script plans and
 * applies `import type { … } from "./generated-types";` declarations for
 * each ts-rs-emitted file based on a static identifier table.
 *
 * See docs/adr/contract-source-of-truth.md and docs/arch/contracts.md for the policy. The static map
 * duplicates the `#[ts(type = ...)]` strings in
 * crates/kiki-desktop/src/events.rs; auto-discovery via the TypeScript
 * compiler API is deferred per docs/adr/contract-source-of-truth.md.
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const repoRoot = path.resolve(__dirname, "../..");
const defaultContractsDir = path.join(repoRoot, "desktop", "src", "contracts");
const CONTRACTS_DIR_ENV = "KIKI_TSRS_IMPORTS_CONTRACTS_DIR";

/**
 * Static map: filename (relative to contractsDir) -> list of identifiers
 * to import from `./generated-types`. Files not in the map are skipped.
 */
export const IMPORT_MAP = {
  "DesktopErrorKind.ts": [],
  "DesktopErrorCode.ts": [],
  "ConnectivityChangedPayload.ts": ["SourceStatus"],
  // Identifiers are sorted alphabetically to match Biome's
  // organize-imports rule, so ts-rs output + injector + Biome
  // produce stable committed files.
  "CommsChangedPayload.ts": [
    "CommsRadio",
    "MissionContext",
    "PlayerInfo",
    "RecipientInfo",
  ],
  "FlightContextChangedPayload.ts": ["FlightPhaseName", "PowerState"],
};

const HARD_ERROR_OUTCOMES = new Set([
  "invalid-map-path",
  "invalid-map-identifiers",
  "non-file-map-path",
  "missing-required-file",
  "unexpected-generated-types-import",
  "unsupported-generated-types-import",
]);
const WRITE_OUTCOMES = new Set(["insert", "merge"]);
const RESERVED_IDENTIFIER_WORDS = new Set([
  "break",
  "case",
  "catch",
  "class",
  "const",
  "continue",
  "debugger",
  "default",
  "delete",
  "do",
  "else",
  "enum",
  "export",
  "extends",
  "false",
  "finally",
  "for",
  "function",
  "if",
  "import",
  "in",
  "instanceof",
  "new",
  "null",
  "return",
  "super",
  "switch",
  "this",
  "throw",
  "true",
  "try",
  "typeof",
  "var",
  "void",
  "while",
  "with",
  "as",
  "implements",
  "interface",
  "let",
  "package",
  "private",
  "protected",
  "public",
  "static",
  "yield",
  "any",
  "boolean",
  "constructor",
  "declare",
  "get",
  "module",
  "require",
  "number",
  "set",
  "string",
  "symbol",
  "type",
  "from",
  "of",
]);

function canonicalImport(identifiers) {
  return `import type { ${identifiers.join(", ")} } from "./generated-types";`;
}

function validateMapPath(filename, contractsDir) {
  if (
    typeof filename !== "string" ||
    filename.length === 0 ||
    filename.includes("\0") ||
    path.isAbsolute(filename) ||
    filename !== path.basename(filename)
  ) {
    return null;
  }

  const fullPath = path.resolve(contractsDir, filename);
  const relative = path.relative(contractsDir, fullPath);
  if (relative.startsWith("..") || path.isAbsolute(relative)) return null;
  return fullPath;
}

function validateIdentifiers(identifiers) {
  if (!Array.isArray(identifiers)) return false;
  const seen = new Set();
  for (const identifier of identifiers) {
    if (
      typeof identifier !== "string" ||
      !/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(identifier) ||
      RESERVED_IDENTIFIER_WORDS.has(identifier) ||
      seen.has(identifier)
    ) {
      return false;
    }
    seen.add(identifier);
  }
  return true;
}

function planMapEntry({
  contractsDir,
  filename,
  identifiers,
  readFileSync = fs.readFileSync,
}) {
  if (!validateIdentifiers(identifiers)) {
    return {
      filename,
      outcome: "invalid-map-identifiers",
      hardError: true,
      message: "map value must be an array of unique TypeScript identifiers",
    };
  }

  const fullPath = validateMapPath(filename, contractsDir);
  if (!fullPath) {
    return {
      filename,
      outcome: "invalid-map-path",
      hardError: true,
      message:
        "mapped filename must be a direct child of the contracts directory",
    };
  }

  const sortedIdentifiers = [...identifiers].sort();
  let stat;
  try {
    stat = fs.lstatSync(fullPath);
  } catch (err) {
    if (err.code !== "ENOENT") throw err;
  }

  if (!stat) {
    if (sortedIdentifiers.length === 0) {
      return {
        filename,
        fullPath,
        outcome: "missing-empty-map-entry",
        hardError: false,
      };
    }
    return {
      filename,
      fullPath,
      outcome: "missing-required-file",
      hardError: true,
      message: "non-empty map entry points to a missing file",
    };
  }

  if (stat.isSymbolicLink() || !stat.isFile()) {
    return {
      filename,
      fullPath,
      outcome: "non-file-map-path",
      hardError: true,
      message: "mapped path exists but is not a regular file",
    };
  }

  const original = readFileSync(fullPath, "utf8");
  const imports = parseGeneratedTypeImports(original);
  if (imports.some((importDecl) => importDecl.unsupported)) {
    return {
      filename,
      fullPath,
      outcome: "unsupported-generated-types-import",
      hardError: true,
      original,
      message: "unsupported ./generated-types import syntax",
    };
  }

  const allowed = new Set(sortedIdentifiers);
  const unexpected = imports
    .flatMap((importDecl) => importDecl.identifiers)
    .filter((identifier) => !allowed.has(identifier));
  if (unexpected.length > 0) {
    return {
      filename,
      fullPath,
      outcome: "unexpected-generated-types-import",
      hardError: true,
      original,
      message: `unexpected identifiers: ${[...new Set(unexpected)].sort().join(", ")}`,
    };
  }

  if (sortedIdentifiers.length === 0) {
    return {
      filename,
      fullPath,
      outcome: "empty-map-entry",
      hardError: false,
      original,
    };
  }

  if (
    imports.length === 1 &&
    sameIdentifierSet(imports[0].identifiers, sortedIdentifiers)
  ) {
    return {
      filename,
      fullPath,
      outcome: "already-correct",
      hardError: false,
      original,
    };
  }

  if (imports.length > 0) {
    return {
      filename,
      fullPath,
      outcome: "merge",
      hardError: false,
      original,
      nextContent: mergeImports(original, imports, sortedIdentifiers),
    };
  }

  return {
    filename,
    fullPath,
    outcome: "insert",
    hardError: false,
    original,
    nextContent: insertImport(original, sortedIdentifiers),
  };
}

function sameIdentifierSet(actual, expected) {
  if (actual.length !== expected.length) return false;
  const actualSet = new Set(actual);
  if (actualSet.size !== expected.length) return false;
  return expected.every((identifier) => actualSet.has(identifier));
}

function insertImport(original, identifiers) {
  const lines = original.split("\n");
  let insertAt = 0;
  if (lines[0]?.startsWith("// This file was generated by [ts-rs]")) {
    insertAt = 1;
    while (insertAt < lines.length && lines[insertAt].trim() === "") {
      insertAt++;
    }
  }
  lines.splice(insertAt, 0, canonicalImport(identifiers), "");
  return lines.join("\n");
}

function mergeImports(original, imports, identifiers) {
  let next = "";
  let cursor = 0;
  const first = imports[0];
  for (const importDecl of imports) {
    next += original.slice(cursor, importDecl.start);
    if (importDecl === first) {
      next += canonicalImport(identifiers);
    }
    cursor = importDecl.end;
    if (importDecl !== first && original[cursor] === "\n") {
      cursor += 1;
    }
  }
  next += original.slice(cursor);
  return next;
}

function parseGeneratedTypeImports(source) {
  const imports = [];
  let state = "normal";
  let quote = null;
  let i = 0;

  while (i < source.length) {
    const current = source[i];
    const next = source[i + 1];

    if (state === "line-comment") {
      if (current === "\n") state = "normal";
      i += 1;
      continue;
    }
    if (state === "block-comment") {
      if (current === "*" && next === "/") {
        state = "normal";
        i += 2;
      } else {
        i += 1;
      }
      continue;
    }
    if (state === "string") {
      if (current === "\\") {
        i += 2;
      } else if (current === quote) {
        state = "normal";
        quote = null;
        i += 1;
      } else {
        i += 1;
      }
      continue;
    }

    if (current === "/" && next === "/") {
      state = "line-comment";
      i += 2;
      continue;
    }
    if (current === "/" && next === "*") {
      state = "block-comment";
      i += 2;
      continue;
    }
    if (current === '"' || current === "'") {
      state = "string";
      quote = current;
      i += 1;
      continue;
    }
    if (current === "`") {
      const template = readTemplateLiteral(source, i);
      if (template.unsupported) {
        imports.push({
          unsupported: true,
          identifiers: [],
          start: i,
          end: template.end,
        });
      }
      i = template.end;
      continue;
    }

    if (isWordAt(source, i, "require")) {
      const declaration = readRequireGeneratedTypesReference(source, i);
      if (declaration) {
        imports.push({
          unsupported: true,
          identifiers: [],
          start: i,
          end: declaration.end,
        });
        i = declaration.end;
        continue;
      }
    }

    if (isWordAt(source, i, "from")) {
      const declaration = readFromGeneratedTypesReference(source, i);
      if (declaration) {
        imports.push({
          unsupported: true,
          identifiers: [],
          start: i,
          end: declaration.end,
        });
        i = declaration.end;
        continue;
      }
    }

    if (isWordAt(source, i, "import")) {
      const dynamicImport = readCallGeneratedTypesReference(
        source,
        i,
        "import",
      );
      if (dynamicImport) {
        imports.push({
          unsupported: true,
          identifiers: [],
          start: i,
          end: dynamicImport.end,
        });
        i = dynamicImport.end;
        continue;
      }

      const declaration = readImportDeclaration(source, i);
      if (declaration) {
        const parsed = parseGeneratedTypeImportDeclaration(declaration.text);
        if (parsed) {
          imports.push({ ...parsed, start: i, end: declaration.end });
        }
        i = declaration.end;
        continue;
      }
    }

    i += 1;
  }

  return imports;
}

function readTemplateLiteral(source, start) {
  let cursor = start + 1;
  while (cursor < source.length) {
    const current = source[cursor];
    const next = source[cursor + 1];
    if (current === "\\") {
      cursor += 2;
      continue;
    }
    if (current === "`") {
      return { end: cursor + 1, unsupported: false };
    }
    if (current === "$" && next === "{") {
      const expression = readTemplateExpression(source, cursor + 2);
      if (parseGeneratedTypeImports(expression.text).length > 0) {
        return { end: expression.end + 1, unsupported: true };
      }
      cursor = expression.end + 1;
      continue;
    }
    cursor += 1;
  }
  return { end: source.length, unsupported: false };
}

function readTemplateExpression(source, start) {
  let cursor = start;
  let depth = 1;
  let state = "normal";
  let quote = null;

  while (cursor < source.length) {
    const current = source[cursor];
    const next = source[cursor + 1];

    if (state === "line-comment") {
      if (current === "\n") state = "normal";
      cursor += 1;
      continue;
    }
    if (state === "block-comment") {
      if (current === "*" && next === "/") {
        state = "normal";
        cursor += 2;
      } else {
        cursor += 1;
      }
      continue;
    }
    if (state === "string") {
      if (current === "\\") {
        cursor += 2;
      } else if (current === quote) {
        state = "normal";
        quote = null;
        cursor += 1;
      } else {
        cursor += 1;
      }
      continue;
    }

    if (current === "/" && next === "/") {
      state = "line-comment";
      cursor += 2;
      continue;
    }
    if (current === "/" && next === "*") {
      state = "block-comment";
      cursor += 2;
      continue;
    }
    if (current === '"' || current === "'") {
      state = "string";
      quote = current;
      cursor += 1;
      continue;
    }
    if (current === "`") {
      cursor = readTemplateLiteral(source, cursor).end;
      continue;
    }
    if (current === "{") {
      depth += 1;
      cursor += 1;
      continue;
    }
    if (current === "}") {
      depth -= 1;
      if (depth === 0) {
        return { text: source.slice(start, cursor), end: cursor };
      }
      cursor += 1;
      continue;
    }

    cursor += 1;
  }

  return { text: source.slice(start), end: source.length };
}

function skipTrivia(source, start) {
  let cursor = start;
  while (cursor < source.length) {
    if (/\s/.test(source[cursor] ?? "")) {
      cursor += 1;
      continue;
    }
    if (source[cursor] === "/" && source[cursor + 1] === "/") {
      cursor += 2;
      while (cursor < source.length && source[cursor] !== "\n") cursor += 1;
      continue;
    }
    if (source[cursor] === "/" && source[cursor + 1] === "*") {
      cursor += 2;
      while (
        cursor < source.length &&
        !(source[cursor] === "*" && source[cursor + 1] === "/")
      ) {
        cursor += 1;
      }
      if (cursor < source.length) cursor += 2;
      continue;
    }
    break;
  }
  return cursor;
}

function readFromGeneratedTypesReference(source, start) {
  let cursor = skipTrivia(source, start + "from".length);
  const quote = source[cursor];
  if (quote !== '"' && quote !== "'") return null;
  cursor += 1;

  const moduleStart = cursor;
  while (cursor < source.length) {
    const current = source[cursor];
    if (current === "\\") {
      cursor += 2;
      continue;
    }
    if (current === quote) break;
    cursor += 1;
  }
  if (source.slice(moduleStart, cursor) !== "./generated-types") return null;

  return { end: cursor + 1 };
}

function readRequireGeneratedTypesReference(source, start) {
  return readCallGeneratedTypesReference(source, start, "require");
}

function readCallGeneratedTypesReference(source, start, callee) {
  let cursor = skipTrivia(source, start + callee.length);
  if (source[cursor] !== "(") return null;
  cursor += 1;
  cursor = skipTrivia(source, cursor);

  const quote = source[cursor];
  if (quote !== '"' && quote !== "'" && quote !== "`") return null;
  cursor += 1;

  const moduleStart = cursor;
  while (cursor < source.length) {
    const current = source[cursor];
    if (current === "\\") {
      cursor += 2;
      continue;
    }
    if (current === quote) break;
    cursor += 1;
  }
  if (quote === "`" && source.slice(moduleStart, cursor).includes("${")) {
    return null;
  }
  if (source.slice(moduleStart, cursor) !== "./generated-types") return null;

  return { end: cursor + 1 };
}

function isWordAt(source, index, word) {
  if (source.slice(index, index + word.length) !== word) return false;
  const before = source[index - 1];
  const after = source[index + word.length];
  return !isIdentifierChar(before) && !isIdentifierChar(after);
}

function isIdentifierChar(value) {
  return typeof value === "string" && /[A-Za-z0-9_$]/.test(value);
}

function readImportDeclaration(source, start) {
  const sideEffectDeclaration = readSideEffectImportDeclaration(source, start);
  if (sideEffectDeclaration) return sideEffectDeclaration;

  let state = "normal";
  let quote = null;
  for (let i = start; i < source.length; i += 1) {
    const current = source[i];
    const next = source[i + 1];
    if (state === "line-comment") {
      if (current === "\n") {
        state = "normal";
      }
      continue;
    }
    if (state === "block-comment") {
      if (current === "*" && next === "/") {
        state = "normal";
        i += 1;
      }
      continue;
    }
    if (state === "string") {
      if (current === "\\") {
        i += 1;
      } else if (current === quote) {
        state = "normal";
        quote = null;
      }
      continue;
    }
    if (current === "/" && next === "/") {
      state = "line-comment";
      i += 1;
      continue;
    }
    if (current === "/" && next === "*") {
      state = "block-comment";
      i += 1;
      continue;
    }
    if (current === '"' || current === "'") {
      state = "string";
      quote = current;
      continue;
    }
    if (current === ";") {
      return { text: source.slice(start, i + 1), end: i + 1 };
    }
  }
  return { text: source.slice(start), end: source.length };
}

function readSideEffectImportDeclaration(source, start) {
  let cursor = skipTrivia(source, start + "import".length);
  const quote = source[cursor];
  if (quote !== '"' && quote !== "'") return null;

  cursor += 1;
  while (cursor < source.length) {
    const current = source[cursor];
    if (current === "\\") {
      cursor += 2;
      continue;
    }
    if (current === quote) {
      cursor += 1;
      break;
    }
    cursor += 1;
  }

  while (
    cursor < source.length &&
    source[cursor] !== ";" &&
    source[cursor] !== "\n"
  ) {
    cursor += 1;
  }
  if (source[cursor] === ";") cursor += 1;
  return { text: source.slice(start, cursor), end: cursor };
}

function parseGeneratedTypeImportDeclaration(statement) {
  if (/^import\s*["']\.\/generated-types["']\s*;?\s*$/.test(statement)) {
    return { unsupported: true, identifiers: [] };
  }
  if (!referencesGeneratedTypesModule(statement)) {
    return null;
  }

  const supported = statement.match(
    /^import\s+(type\s+)?\{\s*([\s\S]*?)\s*\}\s+from\s*["']\.\/generated-types["']\s*;?\s*$/,
  );
  if (!supported) return { unsupported: true, identifiers: [] };

  const isTopLevelType = Boolean(supported[1]);
  const specifiers = supported[2]
    .split(",")
    .map((specifier) => specifier.trim())
    .filter(Boolean);
  if (specifiers.length === 0) return { unsupported: true, identifiers: [] };

  const identifiers = [];
  for (const specifier of specifiers) {
    if (
      specifier.includes("//") ||
      specifier.includes("/*") ||
      specifier.includes("*/")
    ) {
      return { unsupported: true, identifiers: [] };
    }
    const match = isTopLevelType
      ? specifier.match(/^([A-Za-z_$][A-Za-z0-9_$]*)$/)
      : specifier.match(/^type\s+([A-Za-z_$][A-Za-z0-9_$]*)$/);
    if (!match) return { unsupported: true, identifiers: [] };
    identifiers.push(match[1]);
  }

  return { unsupported: false, identifiers };
}

function referencesGeneratedTypesModule(source) {
  let state = "normal";
  let quote = null;
  let i = 0;

  while (i < source.length) {
    const current = source[i];
    const next = source[i + 1];

    if (state === "line-comment") {
      if (current === "\n") state = "normal";
      i += 1;
      continue;
    }
    if (state === "block-comment") {
      if (current === "*" && next === "/") {
        state = "normal";
        i += 2;
      } else {
        i += 1;
      }
      continue;
    }
    if (state === "string") {
      if (current === "\\") {
        i += 2;
      } else if (current === quote) {
        state = "normal";
        quote = null;
        i += 1;
      } else {
        i += 1;
      }
      continue;
    }

    if (current === "/" && next === "/") {
      state = "line-comment";
      i += 2;
      continue;
    }
    if (current === "/" && next === "*") {
      state = "block-comment";
      i += 2;
      continue;
    }
    if (current === '"' || current === "'") {
      state = "string";
      quote = current;
      i += 1;
      continue;
    }
    if (current === "`") {
      const template = readTemplateLiteral(source, i);
      if (template.unsupported) return true;
      i = template.end;
      continue;
    }

    if (
      (isWordAt(source, i, "from") &&
        readFromGeneratedTypesReference(source, i)) ||
      (isWordAt(source, i, "require") &&
        readRequireGeneratedTypesReference(source, i)) ||
      (isWordAt(source, i, "import") &&
        (readCallGeneratedTypesReference(source, i, "import") ||
          readSideEffectImportDeclaration(source, i)?.text.includes(
            "./generated-types",
          )))
    ) {
      return true;
    }

    i += 1;
  }

  return false;
}

export function planInjector({
  contractsDir = defaultContractsDir,
  importMap = IMPORT_MAP,
  readFileSync = fs.readFileSync,
} = {}) {
  const resolvedContractsDir = path.resolve(contractsDir);
  const diagnostics = Object.entries(importMap).map(([filename, identifiers]) =>
    planMapEntry({
      contractsDir: resolvedContractsDir,
      filename,
      identifiers,
      readFileSync,
    }),
  );
  return {
    diagnostics,
    summary: summarize(diagnostics),
    hardErrors: diagnostics.filter((diagnostic) =>
      HARD_ERROR_OUTCOMES.has(diagnostic.outcome),
    ),
    writes: diagnostics.filter((diagnostic) =>
      WRITE_OUTCOMES.has(diagnostic.outcome),
    ),
  };
}

function summarize(diagnostics) {
  const summary = {
    updated: 0,
    alreadyCorrect: 0,
    empty: 0,
    missingEmpty: 0,
    drift: 0,
    hardError: 0,
    writeFailure: 0,
    restoreFailure: 0,
  };
  for (const diagnostic of diagnostics) {
    if (diagnostic.outcome === "already-correct") summary.alreadyCorrect += 1;
    if (diagnostic.outcome === "empty-map-entry") summary.empty += 1;
    if (diagnostic.outcome === "missing-empty-map-entry")
      summary.missingEmpty += 1;
    if (HARD_ERROR_OUTCOMES.has(diagnostic.outcome)) summary.hardError += 1;
  }
  return summary;
}

export function runInjector({
  contractsDir = defaultContractsDir,
  importMap = IMPORT_MAP,
  check = false,
  readFileSync = fs.readFileSync,
  writeFileSync = fs.writeFileSync,
  log = console.log,
  error = console.error,
} = {}) {
  const plan = planInjector({ contractsDir, importMap, readFileSync });
  const summary = { ...plan.summary };

  for (const diagnostic of plan.diagnostics) {
    log(formatDiagnostic(diagnostic));
  }

  if (plan.hardErrors.length > 0) {
    log(formatSummary(summary));
    return { ...plan, summary, exitCode: 1 };
  }

  if (check) {
    summary.drift = plan.writes.length;
    log(formatSummary(summary));
    return { ...plan, summary, exitCode: plan.writes.length > 0 ? 1 : 0 };
  }

  const originals = new Map(
    plan.writes.map((write) => [write.fullPath, write.original]),
  );
  try {
    for (const write of plan.writes) {
      writeFileSync(write.fullPath, write.nextContent, "utf8");
    }
  } catch (err) {
    summary.writeFailure += 1;
    const restoreFailures = [];
    for (const [filePath, original] of originals) {
      try {
        writeFileSync(filePath, original, "utf8");
      } catch (restoreErr) {
        restoreFailures.push({
          filePath,
          message: restoreErr.message,
        });
      }
    }
    summary.restoreFailure = restoreFailures.length;
    error(
      `[inject-tsrs-imports] write-failure: ${err.message}${
        restoreFailures.length > 0
          ? `; restore-failure: ${restoreFailures
              .map(
                (failure) =>
                  `${path.basename(failure.filePath)} (${failure.message})`,
              )
              .join(", ")}`
          : ""
      }`,
    );
    log(formatSummary(summary));
    return { ...plan, summary, exitCode: 1, writeError: err, restoreFailures };
  }

  summary.updated = plan.writes.length;
  log(formatSummary(summary));
  return { ...plan, summary, exitCode: 0 };
}

function formatDiagnostic(diagnostic) {
  const detail = diagnostic.message ? ` (${diagnostic.message})` : "";
  return `[inject-tsrs-imports] ${diagnostic.filename}: ${diagnostic.outcome}${detail}`;
}

function formatSummary(summary) {
  return `[inject-tsrs-imports] summary: updated: ${summary.updated}, already-correct: ${summary.alreadyCorrect}, empty: ${summary.empty}, missing-empty: ${summary.missingEmpty}, drift: ${summary.drift}, hard-error: ${summary.hardError}, write-failure: ${summary.writeFailure}, restore-failure: ${summary.restoreFailure}`;
}

function parseArgs(argv) {
  const args = argv.slice(2);
  if (args.length === 0) {
    return { check: false, exitCode: 0 };
  }
  if (args.length === 1 && args[0] === "--check") {
    return { check: true, exitCode: 0 };
  }
  return {
    check: false,
    exitCode: 1,
    message: "usage: npm run codegen:tsrs-imports -- [--check]",
  };
}

function contractsDirFromEnv(env = process.env) {
  const contractsDir = env[CONTRACTS_DIR_ENV];
  if (contractsDir === undefined) return defaultContractsDir;
  if (contractsDir.length === 0 || contractsDir.includes("\0")) {
    throw new Error(`${CONTRACTS_DIR_ENV} must be a non-empty path`);
  }
  return path.resolve(contractsDir);
}

function main() {
  const args = parseArgs(process.argv);
  if (args.exitCode !== 0) {
    console.error(`[inject-tsrs-imports] ${args.message}`);
    process.exitCode = args.exitCode;
    return;
  }

  let contractsDir;
  try {
    contractsDir = contractsDirFromEnv();
  } catch (err) {
    console.error(`[inject-tsrs-imports] ${err.message}`);
    process.exitCode = 1;
    return;
  }

  const result = runInjector({
    contractsDir,
    check: args.check,
  });
  process.exitCode = result.exitCode;
}

if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  main();
}
