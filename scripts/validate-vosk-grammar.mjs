/**
 * validate-vosk-grammar.mjs
 *
 * Validates that all words used in intent definition phrases, grammar tokens,
 * and recipient map keys are present in the Vosk model vocabulary.
 *
 * Words not in the vocabulary can never be recognized by the Vosk speech engine,
 * silently breaking any phrase that contains them.
 *
 * Usage:
 *   node scripts/validate-vosk-grammar.mjs [--verbose]
 */
import fs from "node:fs";
import path from "node:path";

const ROOT = path.resolve(import.meta.dirname, "..");
const verbose = process.argv.includes("--verbose");

const VOCAB_PATH = path.join(
  ROOT,
  "third_party",
  "vosk-model-small-en-us-0.15",
  "vocab",
  "vosk-model-small-en-us-0.15.txt",
);

const INTENT_DIR = path.join(ROOT, "contracts", "intents");

// ── Load vocabulary ─────────────────────────────────────────────────────────

function loadVocabulary() {
  if (!fs.existsSync(VOCAB_PATH)) {
    console.error(`Vocabulary file not found: ${VOCAB_PATH}`);
    console.error("Run: powershell scripts/download-vosk.ps1");
    process.exit(1);
  }
  const content = fs.readFileSync(VOCAB_PATH, "utf8");
  const vocab = new Set();
  for (const line of content.split("\n")) {
    const word = line.trim();
    if (word) vocab.add(word);
  }
  return vocab;
}

// ── Tokenize a phrase into individual words ──────────────────────────────────

/** Split a phrase into words, skipping [unk] and pure digits. */
function tokenize(phrase) {
  return phrase
    .toLowerCase()
    .split(/\s+/)
    .filter((w) => w && w !== "[unk]" && !/^\d+$/.test(w));
}

// ── Load and check all data sources ─────────────────────────────────────────

function main() {
  const vocab = loadVocabulary();

  if (verbose) {
    console.log(`Loaded vocabulary: ${vocab.size} words`);
    console.log();
  }

  /** @type {{ word: string, source: string, phrase: string }[]} */
  const missing = [];
  let totalWords = 0;

  /**
   * Check each word in a phrase against the vocabulary.
   * @param {string} phrase
   * @param {string} source - file/section for error reporting
   */
  function checkPhrase(phrase, source) {
    for (const word of tokenize(phrase)) {
      totalWords++;
      if (!vocab.has(word)) {
        missing.push({ word, source, phrase });
      } else if (verbose) {
        // Only log individual words in verbose mode
      }
    }
  }

  // 1. Intent definition files (non-_ prefixed) from subdirectories
  const intentFiles = [];
  for (const entry of fs.readdirSync(INTENT_DIR, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      for (const sub of fs.readdirSync(path.join(INTENT_DIR, entry.name), {
        withFileTypes: true,
      })) {
        if (
          sub.isFile() &&
          sub.name.endsWith(".json") &&
          !sub.name.startsWith("_")
        ) {
          intentFiles.push({
            name: sub.name,
            path: path.join(INTENT_DIR, entry.name, sub.name),
          });
        }
      }
    } else if (
      entry.isFile() &&
      entry.name.endsWith(".json") &&
      !entry.name.startsWith("_")
    ) {
      intentFiles.push({
        name: entry.name,
        path: path.join(INTENT_DIR, entry.name),
      });
    }
  }

  for (const file of intentFiles) {
    const filePath = file.path;
    const data = JSON.parse(fs.readFileSync(filePath, "utf8"));

    for (const intent of data.intents || []) {
      for (const phrase of intent.phrases || []) {
        checkPhrase(phrase, `${file.name} (${intent.id})`);
      }
      for (const phrase of intent.parameter_grammar || []) {
        checkPhrase(phrase, `${file.name} (${intent.id} parameter_grammar)`);
      }
    }
  }

  if (verbose) {
    console.log(`Checked ${intentFiles.length} intent definition files`);
  }

  // 2. Grammar tokens (_grammar_tokens.json)
  const grammarTokensPath = path.join(INTENT_DIR, "_grammar_tokens.json");
  if (fs.existsSync(grammarTokensPath)) {
    const tokens = JSON.parse(fs.readFileSync(grammarTokensPath, "utf8"));
    for (const [section, values] of Object.entries(tokens)) {
      for (const value of values) {
        checkPhrase(value, `_grammar_tokens.json (${section})`);
      }
    }
    if (verbose) {
      console.log("Checked _grammar_tokens.json");
    }
  } else {
    console.error("Warning: _grammar_tokens.json not found");
  }

  // 3. Recipient map (_recipient_map.json) — check all mapping keys
  const recipientMapPath = path.join(INTENT_DIR, "_recipient_map.json");
  if (fs.existsSync(recipientMapPath)) {
    const map = JSON.parse(fs.readFileSync(recipientMapPath, "utf8"));
    for (const [section, entries] of Object.entries(map)) {
      for (const key of Object.keys(entries)) {
        checkPhrase(key, `_recipient_map.json (${section})`);
      }
    }
    if (verbose) {
      console.log("Checked _recipient_map.json");
    }
  } else {
    console.error("Warning: _recipient_map.json not found");
  }

  // ── Report ──────────────────────────────────────────────────────────────

  console.log();

  if (missing.length > 0) {
    // Deduplicate by word
    const byWord = new Map();
    for (const entry of missing) {
      if (!byWord.has(entry.word)) {
        byWord.set(entry.word, []);
      }
      byWord.get(entry.word).push(entry);
    }

    console.log(
      `\u274C ${byWord.size} word(s) missing from Vosk vocabulary (${missing.length} total occurrences):\n`,
    );

    for (const [word, entries] of [...byWord.entries()].sort()) {
      console.log(`  "${word}" — not in vocab`);
      for (const entry of entries) {
        console.log(`    in ${entry.source}: "${entry.phrase}"`);
      }
    }

    console.log();
    process.exit(1);
  } else {
    console.log(
      `\u2705 All ${totalWords} grammar words are present in the Vosk vocabulary (${vocab.size} words).`,
    );
    if (verbose) {
      console.log(
        `   Sources: ${intentFiles.length} intent files + _grammar_tokens.json + _recipient_map.json`,
      );
    }
    process.exit(0);
  }
}

main();
