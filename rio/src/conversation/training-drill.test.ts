import { expect, it } from "vitest";
import { evaluateTraining, LESSON, TrainingDrill } from "./training-drill";

const initial =
  "Navy Fallon Tower, Gunfighter One One, holding short of Runway Three One Left, ready for departure";
const readback =
  "Gunfighter One One, Runway Three One Left, cleared for takeoff, heading zero four zero, Departure three six zero point two";
const passed = (text: string) => {
  const r = evaluateTraining(text, "readback");
  return !r.unclear && r.findings.every((f) => f.state === "matched");
};
it("loads the complete repository-owned prompts", () => {
  expect(LESSON.brief).toContain("You are Gunfighter One One");
  expect(LESSON.clearance).toContain("Wind three zero zero at eight knots");
  expect(LESSON.clearance).toContain("after departure");
});
it.each([
  readback,
  "Gunfighter 1 1 runway 3 1 left cleared for takeoff heading 0 4 0 departure 3 6 0 point 2",
  "roger " + readback,
  "wilco " + readback,
  "Good morning " + readback,
  "Departure 360.2, heading 040, cleared takeoff, Runway 31L, Gunfighter eleven",
  "gunfighter 11 runway thirty-one left cleared for takeoff heading forty frequency three sixty decimal two",
  readback.replace("zero four zero", "oh four oh"),
  readback.replace(
    "heading zero four zero",
    "heading zero five zero, correction, heading zero four zero",
  ),
])("accepts the specified complete readback %s", (t) =>
  expect(passed(t)).toBe(true));
it.each([
  ["Gunfighter One One", "Callsign"],
  ["Runway Three One Left", "Runway"],
  ["cleared for takeoff", "Takeoff"],
  ["heading zero four zero", "Heading"],
  ["Departure three six zero point two", "Frequency"],
])("requires each readback field independently: %s", (fragment, item) => {
  const r = evaluateTraining(readback.replace(fragment, ""), "readback");
  expect(r.unclear).toBe(false);
  expect(r.findings.find((f) => f.item === item)?.state).not.toBe("matched");
});
it.each([
  ["Gunfighter One One", "Gunfighter Two Two"],
  ["Three One Left", "Three One Right"],
  ["Three One Left", "one three left"],
  ["cleared for takeoff", "ready for takeoff"],
  ["cleared for takeoff", "not cleared for takeoff"],
  ["zero four zero", "400"],
  ["zero four zero", "zero four zero zero"],
  ["point two", "point two three"],
  ["zero four zero", "140"],
  ["point two", "point three"],
  ["three six zero point two", "360"],
])("rejects wrong content %s => %s", (from, to) =>
  expect(passed(readback.replace(from, to))).toBe(false));
it.each([
  "Roger",
  "roger that",
  "Wilco",
  "will do",
  "One One",
])("does not accept acknowledgment or partial callsign %s", (t) =>
  expect(passed(t)).toBe(false));
it("prioritizes ambiguity and explicit readiness clarification", () => {
  expect(
    evaluateTraining(initial.replace("ready for", "request"), "initial")
      .unclear,
  ).toBe(true);
  expect(
    evaluateTraining(initial + " request departure", "initial").unclear,
  ).toBe(false);
  expect(
    evaluateTraining(readback + " heading zero five zero", "readback").unclear,
  ).toBe(true);
  expect(evaluateTraining(readback, "readback", true).unclear).toBe(true);
});
it("gates progression on heard prompts and keeps review/help out of grading", () => {
  const d = new TrainingDrill();
  expect(d.answer("review").text).toBe("No attempt evaluated yet.");
  expect(d.answer(initial).text).toBe(LESSON.brief);
  expect(d.answer(initial).text).toBe(LESSON.brief);
  expect(d.answer("help clearance").text).toBe(LESSON.clearance);
  d.heard("clearance");
  expect(d.answer(initial).text).toBe(LESSON.brief);
  d.heard("brief");
  expect(d.answer(initial).text).toBe(LESSON.clearance);
  expect(d.answer(readback).text).toBe(LESSON.clearance);
  d.heard("clearance");
  expect(
    d.answer(readback.replace("heading zero four zero", "")).text,
  ).toContain("Heading missing");
  expect(d.answer("review").text).toContain("Heading missing");
  expect(d.answer("roger").text).toContain("Callsign missing");
  expect(d.answer("Good morning " + readback).text).toBe(LESSON.complete);
  expect(d.answer("review").text.match(/omit good morning/g)).toHaveLength(1);
  expect(d.answer("wilco").text).toBe("Drill complete.");
  expect(d.answer("", true).text).toBe("Say again.");
});
it("does not accumulate answers and repeats slowly after two unclear attempts", () => {
  const d = new TrainingDrill();
  d.answer("begin");
  d.heard("brief");
  d.answer(initial);
  d.heard("clearance");
  expect(d.answer("maybe heading forty").text).toBe("Say again.");
  expect(d.answer("review").text).toContain("not evaluated");
  expect(d.answer("unclear").slow).toBe(true);
  d.heard("clearance");
  expect(d.answer("Gunfighter One One").text).toContain("Runway missing");
  expect(d.answer(readback.replace("Gunfighter One One", "")).text).toContain(
    "Callsign missing",
  );
  expect(d.answer(readback).text).toBe(LESSON.complete);
});

it.each([
  ["Navy Fallon Tower", "Recipient"],
  ["Gunfighter One One", "Callsign"],
  ["holding short of Runway Three One Left", "Position/runway"],
  ["ready for departure", "Readiness"],
])("requires initial-call field %s", (fragment, item) => {
  const result = evaluateTraining(initial.replace(fragment, ""), "initial");
  expect(result.unclear).toBe(false);
  expect(result.findings.find((f) => f.item === item)?.state).not.toBe(
    "matched",
  );
});
it.each([
  ["Navy Fallon Tower", "Reno Tower"],
  ["Gunfighter One One", "Gunfighter Two Two"],
  ["Three One Left", "Three One Right"],
  ["ready for departure", "not ready for departure"],
])("rejects incorrect initial call %s", (from, to) => {
  const r = evaluateTraining(initial.replace(from, to), "initial");
  expect(r.findings.some((f) => f.state !== "matched")).toBe(true);
});
it("accepts ready for takeoff, explicit request with readiness, and shortened Tower recipient", () => {
  for (const t of [
    initial.replace("departure", "takeoff"),
    initial + " request departure",
    initial.replace("Navy Fallon Tower", "Fallon Tower"),
  ])
    expect(
      evaluateTraining(t, "initial").findings.every(
        (f) => f.state === "matched",
      ),
    ).toBe(true);
});
it("interrupted slow repeats and requested repeats require complete measured delivery", () => {
  const d = new TrainingDrill();
  d.answer("begin");
  d.heard("brief");
  expect(d.answer("unclear").text).toBe("Say again.");
  expect(d.answer("unclear").slow).toBe(true);
  expect(d.answer(initial).text).toBe(LESSON.brief);
  d.heard("brief");
  d.answer(initial);
  d.heard("clearance");
  expect(d.answer("help clearance").text).toBe(LESSON.clearance);
  expect(d.answer(readback).text).toBe(LESSON.clearance);
  d.heard("clearance");
  expect(d.answer(readback).text).toBe(LESSON.complete);
});
