import fs from "node:fs";
import path from "node:path";
import { beforeAll, describe, expect, it } from "vitest";
import {
  buildStateContextPrompt,
  normalizeUnifiedState,
  type UnifiedState,
} from "./state-client";

const fixturePath = path.resolve(
  __dirname,
  "../../../contracts/fixtures/unified-state-full.json",
);
const fixtureExists = fs.existsSync(fixturePath);

describe.skipIf(!fixtureExists)(
  "cross-language: Rust → TS unified-state fixture",
  () => {
    let state: UnifiedState;

    beforeAll(() => {
      const raw = JSON.parse(fs.readFileSync(fixturePath, "utf-8"));
      state = normalizeUnifiedState(raw);
    });

    it("deserializes through normalizeUnifiedState without throwing", () => {
      expect(state).toBeDefined();
    });

    it("has expected top-level structure", () => {
      expect(typeof state.version).toBe("string");
      expect(state.revision).toBeGreaterThan(0);
      expect(state.status).toBeDefined();
      expect(state.snapshot).toBeDefined();
    });

    it("buildStateContextPrompt produces meaningful output", () => {
      const prompt = buildStateContextPrompt(state);
      expect(prompt).not.toBe("");
      expect(prompt).toContain("Enroute");
      expect(prompt).toContain("15000");
      expect(prompt).toContain("F-14B");
      expect(prompt).toContain("Sniper 1-1");
      expect(prompt).toContain("251");
    });
  },
);
