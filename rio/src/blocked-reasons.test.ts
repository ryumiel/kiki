import { describe, expect, it } from "vitest";
import { getBlockedReasonMessage } from "./blocked-reasons";

describe("getBlockedReasonMessage", () => {
  it("maps PHASE_BLOCKED to a specific flight-phase message", () => {
    expect(getBlockedReasonMessage("PHASE_BLOCKED")).toBe(
      "That command is not available in the current flight phase.",
    );
  });
});
