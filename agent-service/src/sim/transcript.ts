import { recognizeIntent } from "../agent/intent.js";
import { gradeIntent } from "../agent/grading.js";
import { renderGoldLine } from "../agent/templates.js";
import { loadIntentDefinitions } from "../data/intent-definitions.js";

const { intents } = loadIntentDefinitions();
const intentIndex = new Map(intents.map((definition) => [definition.id, definition]));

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

  console.log(`[${match.intent}] ${goldLine} score=${grade.score}/${grade.maxScore}`);
}
