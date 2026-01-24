"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const intent_1 = require("../agent/intent");
const grading_1 = require("../agent/grading");
const templates_1 = require("../agent/templates");
const intent_definitions_1 = require("../data/intent-definitions");
const { intents } = (0, intent_definitions_1.loadIntentDefinitions)();
const intentIndex = new Map(intents.map((definition) => [definition.id, definition]));
const transcripts = [
    "Texaco, Sniper 3, request refuel",
    "Tower, Sniper 3, request takeoff",
    "Ready precontact",
];
for (const transcript of transcripts) {
    const match = (0, intent_1.recognizeIntent)(transcript);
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
    const goldLine = (0, templates_1.renderGoldLine)(definition, slots);
    const grade = (0, grading_1.gradeIntent)(definition, slots);
    console.log(`[${match.intent}] ${goldLine} score=${grade.score}/${grade.maxScore}`);
}
