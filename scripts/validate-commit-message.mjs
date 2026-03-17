/**
 * validate-commit-message.mjs
 *
 * Validates the repository's commit message policy.
 *
 * Policy:
 *   - Conventional Commits header: type(scope): subject or type: subject
 *   - Allowed types: feat, fix, refactor, perf, style, test, docs, build, ops, chore
 *   - Header length <= 80 characters
 *   - Subject has no trailing period
 *   - If a body or footer exists, leave one blank line after the header
 *   - Body lines must wrap at <= 80 characters
 *   - Footers are allowed after a blank line and are excluded from body wrap checks
 *
 * Usage:
 *   node scripts/validate-commit-message.mjs <commit-message-file>
 */
import fs from "node:fs";

const ALLOWED_TYPES = new Set([
  "feat",
  "fix",
  "refactor",
  "perf",
  "style",
  "test",
  "docs",
  "build",
  "ops",
  "chore",
]);

const MAX_HEADER_LENGTH = 80;
const MAX_BODY_LINE_LENGTH = 80;
const HEADER_RE =
  /^(?<type>[a-z]+)(\((?<scope>[^()\s:][^()]*)\))?: (?<subject>\S.*)$/;
const FOOTER_TOKEN_RE = /^(BREAKING CHANGE|[A-Za-z-]+(?: [A-Za-z-]+)*):\s+\S/;
const FOOTER_REFERENCE_RE = /^[A-Za-z-]+(?: [A-Za-z-]+)*\s+#\S+/;
const SCISSOR_LINE = "# ------------------------ >8 ------------------------";

function fail(errors) {
  console.error("ERROR: Commit message does not match repository policy.");
  for (const error of errors) {
    console.error(`- ${error}`);
  }
  console.error("");
  console.error("Expected header: type(scope): subject or type: subject");
  console.error("Subject and body lines must be 80 characters or fewer.");
  process.exit(1);
}

function stripTemplateLines(rawText) {
  const normalized = rawText.replace(/\r\n/g, "\n");
  let lines = normalized.split("\n");
  const scissorIndex = lines.findIndex((line) => line.startsWith(SCISSOR_LINE));
  if (scissorIndex !== -1) {
    lines = lines.slice(0, scissorIndex);
  }
  lines = lines.filter((line) => !line.startsWith("#"));
  while (lines.length > 0 && lines[lines.length - 1] === "") {
    lines.pop();
  }
  const firstContentIndex = lines.findIndex((line) => line.trim() !== "");
  return firstContentIndex === -1 ? [] : lines.slice(firstContentIndex);
}

function isFooterToken(line) {
  return FOOTER_TOKEN_RE.test(line) || FOOTER_REFERENCE_RE.test(line);
}

function isFooterLine(line, previousLine) {
  if (/^\s+/.test(line)) {
    return previousLine !== null && isFooterToken(previousLine);
  }
  return isFooterToken(line);
}

function findFooterStart(lines) {
  let end = lines.length - 1;
  while (end >= 0 && lines[end] === "") {
    end -= 1;
  }
  if (end < 0) {
    return lines.length;
  }

  let start = end;
  while (start >= 0 && lines[start] !== "") {
    start -= 1;
  }

  const candidateStart = start + 1;
  const candidate = lines.slice(candidateStart, end + 1);
  for (let index = 0; index < candidate.length; index += 1) {
    const previousLine = index === 0 ? null : candidate[index - 1];
    if (!isFooterLine(candidate[index], previousLine)) {
      return lines.length;
    }
  }
  return candidateStart;
}

function validate(messageLines) {
  const errors = [];
  if (messageLines.length === 0) {
    errors.push("Commit message is empty.");
    return errors;
  }

  const header = messageLines[0].trimEnd();
  if (/^(Merge\b|Revert\b|fixup!\s|squash!\s)/.test(header)) {
    return errors;
  }

  if (header.length > MAX_HEADER_LENGTH) {
    errors.push(
      `Subject is ${header.length} characters; keep it at ${MAX_HEADER_LENGTH} or fewer.`,
    );
  }

  const headerMatch = header.match(HEADER_RE);
  if (!headerMatch?.groups) {
    errors.push(
      "Header must use Conventional Commits format: type(scope): subject or type: subject.",
    );
    return errors;
  }

  if (!ALLOWED_TYPES.has(headerMatch.groups.type)) {
    errors.push(
      `Unknown commit type '${headerMatch.groups.type}'. Allowed types: ${[...ALLOWED_TYPES].join(", ")}.`,
    );
  }

  if (headerMatch.groups.subject.endsWith(".")) {
    errors.push("Subject must not end with a period.");
  }

  if (messageLines.length > 1 && messageLines[1] !== "") {
    errors.push(
      "Leave one blank line between the subject and the body or footer.",
    );
  }

  const remainder = messageLines.slice(2);
  const footerStart = findFooterStart(remainder);
  const bodyLines =
    footerStart === remainder.length
      ? remainder
      : remainder.slice(0, footerStart);

  for (let index = 0; index < bodyLines.length; index += 1) {
    const line = bodyLines[index];
    if (line.length > MAX_BODY_LINE_LENGTH) {
      errors.push(
        `Body line ${index + 3} is ${line.length} characters; wrap body lines at ${MAX_BODY_LINE_LENGTH}.`,
      );
    }
  }

  return errors;
}

const messagePath = process.argv[2];
if (!messagePath) {
  console.error(
    "Usage: node scripts/validate-commit-message.mjs <commit-message-file>",
  );
  process.exit(2);
}

const rawText = fs.readFileSync(messagePath, "utf8");
const messageLines = stripTemplateLines(rawText);
const errors = validate(messageLines);

if (errors.length > 0) {
  fail(errors);
}
