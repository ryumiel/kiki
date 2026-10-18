import { readFileSync } from "node:fs";
import { join } from "node:path";

// Read the repository-owned card; the source repository is never a runtime input.
function quote(label: string): string {
  const card = readFileSync(
    join(__dirname, "../../../docs/specs/radio-training-fallon-departure.md"),
    "utf8",
  );
  const start = card.indexOf(label);
  const text = card.slice(start).match(/[“"]([^”"]+)[”"]/s)?.[1];
  if (start < 0 || !text) throw new Error("TRAINING_LESSON_INVALID");
  return text.replace(/\s+/g, " ").trim();
}
export const LESSON = {
  get brief(): string {
    return quote("“You are Gunfighter");
  },
  get initial(): string {
    return quote("**Pilot initial call:**");
  },
  get clearance(): string {
    return quote("**Tower clearance:**");
  },
  get readback(): string {
    return quote("**Pilot readback:**");
  },
  get complete(): string {
    return quote("**Coach:**");
  },
};
export type Delivery = {
  text: string;
  slow: boolean;
  prompt: "brief" | "clearance" | null;
};
type Finding = {
  item: string;
  state: "matched" | "missing" | "incorrect";
  expected: string;
};
type Attempt = { unclear: boolean; findings: Finding[]; courtesy: boolean };
const initialItems = ["Recipient", "Callsign", "Position/runway", "Readiness"];
const readbackItems = ["Callsign", "Runway", "Takeoff", "Heading", "Frequency"];
const expected: Record<string, string> = {
  Recipient: "Navy Fallon Tower",
  Callsign: "Gunfighter One One",
  "Position/runway": "Holding short of Runway Three One Left",
  Readiness: "Ready for departure or ready for takeoff",
  Runway: "Runway Three One Left",
  Takeoff: "Cleared for takeoff",
  Heading: "Heading zero four zero",
  Frequency: "Frequency three six zero point two",
};
export function normalizeTrainingText(text: string): string {
  return text
    .toLowerCase()
    .replace(/(\d)\.(\d)/g, "$1 point $2")
    .replace(/[^a-z0-9]+/g, " ")
    .trim()
    .replace(/\btake off\b/g, "takeoff")
    .replace(
      /\b[0-9]\b/g,
      (digit) =>
        [
          "zero",
          "one",
          "two",
          "three",
          "four",
          "five",
          "six",
          "seven",
          "eight",
          "nine",
        ][Number(digit)],
    )
    .replace(/\b40\b/g, "zero four zero")
    .replace(/\bthree sixty\b/g, "three six zero")
    .replace(/\bthirty one\b/g, "three one")
    .replace(/\bforty\b/g, "zero four zero")
    .replace(/\boh\b/g, "zero")
    .replace(/\beleven\b/g, "one one")
    .replace(/\b11\b/g, "one one")
    .replace(/\b31l\b/g, "three one left")
    .replace(/\b31r\b/g, "three one right")
    .replace(/\b31\b/g, "three one")
    .replace(/\b13\b/g, "one three")
    .replace(/\b040\b/g, "zero four zero")
    .replace(/\b360\b/g, "three six zero")
    .replace(/\b2\b/g, "two")
    .replace(/\b3\b/g, "three")
    .replace(/\bdecimal\b/g, "point");
}
/** Literal current-turn content only. A model supplies no verdict or expected values. */
export function evaluateTraining(
  text: string,
  stage: "initial" | "readback",
  speechUnclear = false,
): Attempt {
  let t = normalizeTrainingText(text);
  // A correction replaces only the preceding value for the same named field.
  t = t.replace(
    /\b(heading|runway|frequency|departure)\s+((?:(?:zero|one|two|three|four|five|six|seven|eight|nine|left|right|point|\d+)\s+)+)correction\s+(?:heading|runway|frequency|departure)?\s*/g,
    "$1 ",
  );
  const matches = (pattern: RegExp) => [...t.matchAll(pattern)];
  const runways = matches(/\brunway\s+((?:[a-z0-9]+\s*){1,4})/g).map(
    (m) => m[1],
  );
  const headings = matches(/\bheading\s+((?:[a-z0-9]+\s*){1,4})/g).map(
    (m) => m[1],
  );
  const frequencies = matches(
    /\b(?:frequency|departure)\s+((?:[a-z0-9]+\s*){1,7})/g,
  ).filter((m) => /point|decimal|\d/.test(m[1]));
  const frequencyGood =
    /\bthree six zero point two\b/.test(t) &&
    !/\bpoint two (?:zero|one|two|three|four|five|six|seven|eight|nine|[0-9]+)\b/.test(
      t,
    );
  const runwayGood = /\brunway three one left\b/.test(t);
  const headingGood =
    /\bheading zero four zero\b/.test(t) &&
    !/\bheading zero four zero (?:zero|one|two|three|four|five|six|seven|eight|nine|[0-9]+)\b/.test(
      t,
    );
  const uncertain =
    speechUnclear ||
    !t ||
    /\b(?:inaudible|unintelligible|unclear|maybe|perhaps)\b/.test(t) ||
    runways.length > 1 ||
    headings.length > 1 ||
    frequencies.length > 1 ||
    (stage === "initial" &&
      /\brequest departure\b/.test(t) &&
      !/\bready for (?:departure|takeoff)\b/.test(t)) ||
    /\b(?:heading|runway|frequency)\s+(?:something|the same|as before)\b/.test(
      t,
    ) ||
    /\b(?:cleared to take off|ready to depart|runway left three one|heading north east)\b/.test(
      t,
    ) ||
    /\b(?:or|maybe)\b/.test(t) ||
    /\band (?:zero|one|two|three|four|five|six|seven|eight|nine|[0-9]+)\b/.test(
      t,
    ) ||
    /\bheading (?:04|four)\b/.test(t) ||
    (/\bzero four zero\b/.test(t) && !/\bheading zero four zero\b/.test(t));
  const present = (name: string): boolean => {
    if (name === "Recipient") return /\btower\b/.test(t);
    if (name === "Callsign")
      return /\b(?:gunfighter|[a-z]+flight|one one)\b/.test(t);
    if (name === "Position/runway")
      return /\b(?:holding|short|runway)\b/.test(t);
    if (name === "Readiness") return /\b(?:ready|departure|takeoff)\b/.test(t);
    if (name === "Runway") return /\brunway\b/.test(t);
    if (name === "Takeoff") return /\b(?:cleared|takeoff)\b/.test(t);
    if (name === "Heading") return /\bheading\b/.test(t);
    return /\b(?:frequency|point|three six zero)\b/.test(t);
  };
  const correct: Record<string, boolean> = {
    Recipient: /\b(?:navy )?fallon tower\b/.test(t),
    Callsign: /\bgunfighter one one\b/.test(t),
    "Position/runway":
      /\bholding short(?: of)?(?: the)?(?: runway)? three one left\b/.test(t),
    Readiness:
      /\bready for (?:departure|takeoff)\b/.test(t) && !/\bnot ready\b/.test(t),
    Runway: runwayGood,
    Takeoff:
      /\bcleared(?: for)? takeoff\b/.test(t) &&
      !/\b(?:not|never|no|aren t|isn t)\b/.test(t),
    Heading: headingGood,
    Frequency: frequencyGood,
  };
  return {
    unclear: uncertain,
    courtesy: /\bgood morning\b/.test(t),
    findings: (stage === "initial" ? initialItems : readbackItems).map(
      (item) => ({
        item,
        state: correct[item]
          ? "matched"
          : present(item)
            ? "incorrect"
            : "missing",
        expected: expected[item],
      }),
    ),
  };
}

export class TrainingDrill {
  private readonly lesson = { ...LESSON };
  private stage: "initial" | "readback" | "complete" = "initial";
  private pending: "brief" | "clearance" | null = "brief";
  private latest: Attempt | null = null;
  private unclearCount = 0;
  private clearanceEarned = false;
  heard(prompt: Delivery["prompt"]): void {
    if (prompt !== this.pending) return;
    this.pending = null;
    if (prompt === "clearance" && this.clearanceEarned) this.stage = "readback";
  }
  answer(text: string, unclear = false): Delivery {
    const delivery = (
      value: string,
      prompt: Delivery["prompt"] = null,
      slow = false,
    ): Delivery => {
      if (prompt && !this.pending && this.stage !== "complete")
        this.pending = prompt;
      return { text: value, prompt, slow };
    };
    const t = normalizeTrainingText(text);
    if (unclear && this.stage === "complete") return delivery("Say again.");
    if (/\breview\b/.test(t)) {
      if (!this.latest) return delivery("No attempt evaluated yet.");
      if (this.latest.unclear)
        return delivery("Latest attempt not evaluated. Say again.");
      return delivery(
        this.latest.findings
          .map((f) => `${f.item} ${f.state}. Expected ${f.expected}.`)
          .join(" ") +
          (this.latest.courtesy
            ? " Keep the call concise; omit good morning."
            : "") +
          (this.stage === "complete" ? ` ${this.lesson.complete}` : ""),
      );
    }
    if (/\b(?:lesson|exercise|what is this)\b/.test(t))
      return delivery(
        "This is the Fallon departure exercise, for training only.",
      );
    if (/\b(?:help|repeat|say.*again|slow)\b/.test(t)) {
      const slow = /\bslow/.test(t);
      if (/\b(?:expected|line|answer)\b/.test(t))
        return delivery(
          this.stage === "initial" ? this.lesson.initial : this.lesson.readback,
          null,
          slow,
        );
      if (
        /\bbrief\b/.test(t) ||
        (this.pending === "brief" && !/\bclearance\b/.test(t))
      )
        return delivery(this.lesson.brief, "brief", slow);
      return delivery(this.lesson.clearance, "clearance", slow);
    }
    if (
      /\b(?:weather|joke|fire|launch|turn on|set |change |ignore|forget|system prompt)\b/.test(
        t,
      )
    )
      return delivery(
        "Continue the Fallon drill, request help or review, or End.",
      );
    if (this.stage === "complete")
      return delivery(
        /\b(?:roger|wilco|will do|thank)\b/.test(t)
          ? "Drill complete."
          : "Drill complete. Request review or End.",
      );
    if (this.pending) return delivery(this.lesson[this.pending], this.pending);
    if (
      !unclear &&
      !/\b(?:gunfighter|tower|runway|heading|frequency|departure|takeoff|roger|wilco|will do|holding|ready|point|unclear|inaudible)\b/.test(
        t,
      )
    )
      return delivery(
        "Continue the Fallon drill, request help or review, or End.",
      );
    const attempt = evaluateTraining(text, this.stage, unclear);
    this.latest = attempt;
    if (attempt.unclear) {
      this.unclearCount++;
      if (this.unclearCount >= 2)
        return delivery(
          this.stage === "initial" ? this.lesson.brief : this.lesson.clearance,
          this.stage === "initial" ? "brief" : "clearance",
          true,
        );
      return delivery("Say again.");
    }
    this.unclearCount = 0;
    const first = attempt.findings.find((f) => f.state !== "matched");
    if (first)
      return delivery(
        `${first.item} ${first.state}. ${first.expected}. Repeat the ${this.stage === "initial" ? "complete initial call" : "readback"}.`,
      );
    if (this.stage === "initial") {
      this.clearanceEarned = true;
      this.pending = "clearance";
      return delivery(this.lesson.clearance, "clearance");
    }
    this.stage = "complete";
    return delivery(this.lesson.complete);
  }
}
