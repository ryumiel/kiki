import { expect, it } from "vitest";
import { streamedTowerDialogue } from "./streamed-dialogue";

const header =
  '{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"';
it("decodes split escapes without releasing incomplete characters", () => {
  expect(streamedTowerDialogue(header + "Say \\")).toEqual({
    text: "Say ",
    slow: false,
  });
  expect(streamedTowerDialogue(header + "Say \\u004")).toEqual({
    text: "Say ",
    slow: false,
  });
  expect(streamedTowerDialogue(header + "Say \\u0041")).toEqual({
    text: "Say A",
    slow: false,
  });
  expect(streamedTowerDialogue(header + "Say \\q")).toBeNull();
});
it("requires a complete tower header and bounds private hints", () => {
  expect(
    streamedTowerDialogue(header.replace('"tower"', '"instructor"') + "Hi"),
  ).toBeNull();
  expect(
    streamedTowerDialogue(header.replace('"clarify"', '"instructor"') + "Hi"),
  ).toBeNull();
  expect(
    streamedTowerDialogue('{"context":' + JSON.stringify(header) + "}"),
  ).toBeNull();
  expect(
    streamedTowerDialogue(header.replace("false", "true") + 'Say again."}'),
  ).toEqual({ text: "Say again.", slow: true });
  expect(streamedTowerDialogue(header + "a".repeat(1601))).toBeNull();
});
it("defers incomplete surrogate pairs", () => {
  expect(streamedTowerDialogue(header + "\\uD83D")).toEqual({
    text: "",
    slow: false,
  });
  expect(streamedTowerDialogue(header + "\\uD83D\\uDE00")).toEqual({
    text: "😀",
    slow: false,
  });
});
