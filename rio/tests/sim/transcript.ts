import { gradeIntent } from "../../src/coordinator/grading";
import { recognizeIntent } from "../../src/coordinator/intent";
import { renderGoldLine } from "../../src/coordinator/templates";
import { loadIntentDefinitions } from "../../src/data/intent-definitions";

const { intents } = loadIntentDefinitions();
const intentIndex = new Map(
  intents.map((definition) => [definition.id, definition]),
);

const transcripts = [
  "Texaco, Sniper 3, request refuel",
  "Tower, Sniper 3, request takeoff",
  "Ready precontact",
];

for (const transcript of transcripts) {
  const match = recognizeIntent(transcript);

  if (!match) {
    console.log(`[no match] ${transcript}`);
    continue;
  }

  const definition = intentIndex.get(match.intent);

  if (!definition) {
    console.log(`[missing definition] ${transcript}`);
    continue;
  }

  const slots = {
    tanker_callsign: "Texaco",
    own_callsign: "Sniper 3",
    atc_unit_name: "Tower",
    recipient: "Two",
    command: "engage_bandits",
  };

  const goldLine = renderGoldLine(definition, slots);
  const grade = gradeIntent(definition, slots);

  console.log(
    `[${match.intent}] ${goldLine} score=${grade.score}/${grade.maxScore}`,
  );
}
