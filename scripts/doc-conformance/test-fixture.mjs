import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach } from "node:test";
import { analyzeRepository } from "../check-doc-conformance.mjs";

export let tempRoot;

export function useRepositoryFixture() {
  beforeEach(() => {
    tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "kiki-doc-check-"));
    fs.writeFileSync(path.join(tempRoot, "MAP.md"), "# MAP\n", "utf8");
  });

  afterEach(() => {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  });
}

export function write(relPath, content) {
  const fullPath = path.join(tempRoot, relPath);
  fs.mkdirSync(path.dirname(fullPath), { recursive: true });
  fs.writeFileSync(fullPath, content, "utf8");
}

export function initializeGit() {
  assert.equal(spawnSync("git", ["init", "-q"], { cwd: tempRoot }).status, 0);
}

export function trackAll() {
  assert.equal(spawnSync("git", ["add", "-A"], { cwd: tempRoot }).status, 0);
}

export function observeReads(run) {
  const original = fs.readFileSync;
  const reads = [];
  fs.readFileSync = (...args) => {
    const requested = path.resolve(args[0]);
    let resolved = null;
    try {
      resolved = fs.realpathSync(requested);
    } catch {
      // Preserve the requested path when a failed read has no canonical path.
    }
    reads.push({ requested, resolved });
    return original(...args);
  };
  try {
    return { result: run(), reads };
  } finally {
    fs.readFileSync = original;
  }
}

export function analyze(options = {}) {
  return analyzeRepository({ root: tempRoot, ...options });
}
