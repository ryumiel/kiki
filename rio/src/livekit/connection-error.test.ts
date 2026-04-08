import { describe, expect, it } from "vitest";
import { classifyConnectionFailure } from "./connection-error";

describe("classifyConnectionFailure", () => {
  describe("handshake statuses", () => {
    it.each([400, 401, 403, 410])("treats %i as fatal", (status) => {
      const result = classifyConnectionFailure({ status });
      expect(result.fatal).toBe(true);
      expect(result.reason).toMatch(new RegExp(`${status}`));
    });

    it("includes status text for known fatal statuses", () => {
      // 400 is included because xAI's Realtime API returns 400 for invalid
      // bearer tokens (verified via smoke test) — not the usual "malformed
      // request" meaning.
      expect(classifyConnectionFailure({ status: 400 }).reason).toMatch(
        /Bad Request/,
      );
      expect(classifyConnectionFailure({ status: 401 }).reason).toMatch(
        /Unauthorized/,
      );
      expect(classifyConnectionFailure({ status: 403 }).reason).toMatch(
        /Forbidden/,
      );
      expect(classifyConnectionFailure({ status: 410 }).reason).toMatch(/Gone/);
    });

    it.each([
      404, 408, 425, 429, 500, 502, 503, 504,
    ])("treats %i as transient", (status) => {
      const result = classifyConnectionFailure({ status });
      expect(result.fatal).toBe(false);
      expect(result.reason).toMatch(/transient/);
      expect(result.reason).toMatch(new RegExp(`${status}`));
    });
  });

  describe("close codes", () => {
    it.each([
      1002, 1003, 1007, 1009, 1010,
    ])("treats close code %i as fatal", (closeCode) => {
      const result = classifyConnectionFailure({ closeCode });
      expect(result.fatal).toBe(true);
      expect(result.reason).toMatch(new RegExp(`${closeCode}`));
    });

    it.each([
      1000, 1001, 1006, 1008, 1011, 1012, 1013,
    ])("treats standard close code %i as transient", (closeCode) => {
      const result = classifyConnectionFailure({ closeCode });
      expect(result.fatal).toBe(false);
      expect(result.reason).toMatch(/transient/);
    });

    it.each([
      4001, 4002, 4003,
    ])("treats application-defined close code %i as transient (no documented xAI meaning)", (closeCode) => {
      const result = classifyConnectionFailure({ closeCode });
      expect(result.fatal).toBe(false);
      expect(result.reason).toMatch(/transient/);
    });
  });

  describe("precedence", () => {
    it("closeCode takes priority over status", () => {
      const result = classifyConnectionFailure({
        closeCode: 1002,
        status: 200,
      });
      expect(result.fatal).toBe(true);
      expect(result.reason).toMatch(/1002/);
      expect(result.reason).not.toMatch(/200/);
    });

    it("status takes priority over errorMessage", () => {
      const result = classifyConnectionFailure({
        status: 401,
        errorMessage: "Unexpected server response: 429",
      });
      expect(result.fatal).toBe(true);
      expect(result.reason).toMatch(/401/);
      expect(result.reason).not.toMatch(/429/);
    });

    it("transient closeCode still suppresses status even if status is fatal", () => {
      // Transient closeCode wins over fatal status — by design: closeCode is the
      // more specific signal and its presence means the socket was opened.
      const result = classifyConnectionFailure({
        closeCode: 1006,
        status: 401,
      });
      expect(result.fatal).toBe(false);
      expect(result.reason).toMatch(/1006/);
    });
  });

  describe("errorMessage fallback parser", () => {
    it("parses fatal status from 'Unexpected server response: 401'", () => {
      const result = classifyConnectionFailure({
        errorMessage: "Unexpected server response: 401",
      });
      expect(result.fatal).toBe(true);
      expect(result.reason).toMatch(/401/);
    });

    it("parses fatal status from 'Unexpected server response: 403'", () => {
      const result = classifyConnectionFailure({
        errorMessage: "Unexpected server response: 403",
      });
      expect(result.fatal).toBe(true);
      expect(result.reason).toMatch(/403/);
    });

    it("parses transient status from 'Unexpected server response: 500'", () => {
      const result = classifyConnectionFailure({
        errorMessage: "Unexpected server response: 500",
      });
      expect(result.fatal).toBe(false);
      expect(result.reason).toMatch(/500/);
    });

    it.each([
      "ECONNRESET",
      "socket hang up",
      "read ETIMEDOUT",
      "",
    ])("does NOT classify non-matching message %j as fatal", (errorMessage) => {
      const result = classifyConnectionFailure({ errorMessage });
      expect(result.fatal).toBe(false);
    });

    it("preserves non-matching message in the reason text", () => {
      const result = classifyConnectionFailure({ errorMessage: "ECONNRESET" });
      expect(result.reason).toMatch(/ECONNRESET/);
    });

    it("does not false-positive on 3-digit numbers embedded without the prefix", () => {
      // "5000ms timeout" contains "500" but no "Unexpected server response:" prefix.
      const result = classifyConnectionFailure({
        errorMessage: "5000ms timeout",
      });
      expect(result.fatal).toBe(false);
    });
  });

  describe("empty and edge cases", () => {
    it("returns transient on empty input", () => {
      const result = classifyConnectionFailure({});
      expect(result.fatal).toBe(false);
      expect(result.reason).toMatch(/transient/);
      expect(result.reason.length).toBeGreaterThan(0);
    });

    it("produces non-empty reason strings for all decision branches", () => {
      const cases = [
        { closeCode: 1002 },
        { closeCode: 1006 },
        { status: 401 },
        { status: 500 },
        { errorMessage: "Unexpected server response: 401" },
        { errorMessage: "ECONNRESET" },
        {},
      ];
      for (const input of cases) {
        const { reason } = classifyConnectionFailure(input);
        expect(reason).toBeTruthy();
        expect(reason.length).toBeGreaterThan(0);
      }
    });
  });
});
