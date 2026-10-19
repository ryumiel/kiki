import { readFileSync } from "node:fs";
import { join } from "node:path";

// Read the repository-owned card; the source repository is never a runtime input.
function lessonCard(): string {
  return readFileSync(
    join(__dirname, "../../../docs/specs/radio-training-fallon-departure.md"),
    "utf8",
  );
}
function quote(label: string): string {
  const card = lessonCard();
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
/** Shared semantic policy from the repository-owned Fallon lesson card. */
export const TRAINING_ACCEPTANCE_POLICY = {
  source: "docs/specs/radio-training-fallon-departure.md",
  get readbackFacts(): Record<string, string> {
    const section = lessonCard()
      .split("## Fixed facts and readback checklist")[1]
      ?.split("## Learner brief")[0];
    const rows = [...(section ?? "").matchAll(/^\| ([^|]+) \| ([^|]+) \|$/gm)]
      .filter((match) => !/^[-: ]+$/.test(match[1]))
      .slice(1)
      .map((match) => [match[1].trim(), match[2].trim()]);
    if (rows.length !== 5) throw new Error("TRAINING_LESSON_INVALID");
    return Object.fromEntries(rows);
  },
  initialRequired: ["Recipient", "Callsign", "Position/runway", "Readiness"],
  readbackRequired: ["Callsign", "Runway", "Takeoff", "Heading", "Frequency"],
  optionalReadbackContext: ["Wind", "Controller name", "The word Departure"],
  semanticEquivalents: {
    recipient: ["Navy Fallon Tower", "Fallon Tower"],
    readiness: ["ready for departure", "ready for takeoff", "ready to depart"],
    takeoff: ["cleared for takeoff", "cleared to take off"],
    numbers: "Equivalent spoken or written numbers preserve the same value.",
  },
  currentTurn:
    "Require all substantive items in ONE current transmission; never accumulate earlier attempts or carry an earlier error into a corrected retry.",
  retryScope:
    "After an incorrect or incomplete initial call or readback, request the complete new initial call or readback in one transmission. You may identify the field needing correction, but never request only that isolated field.",
  corrections:
    "An explicit within-turn correction replaces the earlier value for that field; conflicting values without correction need clarification. Negated required content does not satisfy the item.",
  acknowledgement:
    "ROGER or WILCO may accompany a complete readback without penalty. Alone they do not supply missing items; request the complete readback with callsign. After completion they do not restart the drill.",
  courtesy:
    "Good morning does not block a correct attempt; offer one concision advisory only on requested review.",
  ambiguity:
    "Unclear speech and request departure without explicit readiness need clarification, not a learner-error verdict or advancement.",
} as const;

export type TrainingAdvisoryEvidence = {
  advisory: true;
  source: "lexical_patterns_not_semantic_verdict";
  checks: {
    item: string;
    patternMatched: boolean;
    referencePhrase: string;
  }[];
  courtesyPresent: boolean;
};

/** Private local observations for both semantic roles; never a progression gate. */
export function trainingAdvisoryEvidence(
  text: string,
  stage: "initial" | "readback",
  speechUnclear = false,
): TrainingAdvisoryEvidence {
  const reference = evaluateTraining(text, stage, speechUnclear);
  return {
    advisory: true,
    source: "lexical_patterns_not_semantic_verdict",
    checks: reference.findings.map((finding) => ({
      item: finding.item,
      patternMatched: finding.state === "matched",
      referencePhrase: finding.expected,
    })),
    courtesyPresent: reference.courtesy,
  };
}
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
