import type { TrainingCoach, TrainingDecision } from "./training-coach";
/** Offline model double, explicitly injected; never selected by production. */
export const referenceCoach: TrainingCoach = async (c) => {
  const d: TrainingDecision = {
    action: "coach",
    assessment: "conversation",
    text: "Continue the drill.",
    slow: false,
    reason: "Offline model fixture.",
  };
  if (/review/i.test(c.current.text)) {
    d.text = c.latest
      ? c.latest.reference.findings
          .map((f) => `${f.item} ${f.state}. Expected ${f.expected}.`)
          .join(" ")
      : "No attempt evaluated yet.";
  } else if (c.pending) {
    d.action = c.pending;
  } else if (c.current.unclear) {
    d.assessment = "unclear";
    d.text = "Say again.";
  } else if (c.stage === "complete") {
    d.text = "Drill complete.";
  } else {
    d.assessment = "attempt";
    const first = c.current.reference.findings.find(
      (f) => f.state !== "matched",
    );
    if (first)
      d.text = `${first.item} ${first.state}. ${first.expected}. Please try the full call again.`;
    else {
      d.action = c.stage === "initial" ? "clearance" : "complete";
      d.text = "Readback correct. Drill complete.";
    }
  }
  return d;
};
