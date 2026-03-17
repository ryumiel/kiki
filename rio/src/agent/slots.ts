import type { IntentDefinition } from "../data/intent-definitions";

export type SlotValues = Record<string, string>;

const titleCase = (value: string): string =>
  value
    .split(" ")
    .filter(Boolean)
    .map((part) => part[0].toUpperCase() + part.slice(1).toLowerCase())
    .join(" ");

const extractCallsign = (transcript: string): string | null => {
  const match = transcript.match(/\b([A-Za-z]+)\s?\d+\b/);
  return match ? titleCase(match[0]) : null;
};

const extractAltitude = (normalized: string): string | null => {
  const match = normalized.match(/\b(angels|altitude)\s+(\d+(?:\.\d+)?)\b/);
  return match ? match[2] : null;
};

const extractRange = (normalized: string): string | null => {
  const match = normalized.match(/\b(\d+(?:\.\d+)?)\s*(nm|miles)\b/);
  return match ? `${match[1]}${match[2]}` : null;
};

const extractFuelState = (normalized: string): string | null => {
  const match = normalized.match(/\bstate\s+(\d+(?:\.\d+)?)\b/);
  return match ? match[1] : null;
};

const extractRecipient = (normalized: string): string | null => {
  const match = normalized.match(/\b(flight|wingman|element|two|three|four)\b/);
  if (!match) {
    return null;
  }
  return titleCase(match[0]);
};

const extractCommand = (normalized: string): string | null => {
  if (normalized.includes("cover me")) {
    return "cover_me";
  }
  if (normalized.includes("engage")) {
    return "engage_bandits";
  }
  return null;
};

export const extractSlots = (
  transcript: string,
  definition: IntentDefinition,
): SlotValues => {
  const normalized = transcript.toLowerCase();
  const slots: SlotValues = {};

  const callsign = extractCallsign(transcript);
  if (callsign) {
    slots.own_callsign = callsign;
  }

  const tankerMatch = normalized.match(/\b(texaco|arco|shell)\b/);
  if (tankerMatch) {
    slots.tanker_callsign = titleCase(tankerMatch[0]);
  }

  const awacsMatch = normalized.match(/\b(overlord|magic)\b/);
  if (awacsMatch) {
    slots.awacs_callsign = titleCase(awacsMatch[0]);
  }

  if (normalized.includes("tower")) {
    slots.atc_unit_name = "Tower";
  }

  if (
    normalized.includes("carrier") ||
    normalized.includes("mother") ||
    normalized.includes("marshal")
  ) {
    slots.carrier_name = normalized.includes("marshal") ? "Marshal" : "Carrier";
  }

  const altitude = extractAltitude(normalized);
  if (altitude) {
    slots.altitude = altitude;
  }

  const range = extractRange(normalized);
  if (range) {
    slots.range = range;
  }

  const recipient = extractRecipient(normalized);
  if (recipient) {
    slots.recipient = recipient;
  }

  const fuelState = extractFuelState(normalized);
  if (fuelState) {
    slots.fuel_state = fuelState;
  }

  const command = extractCommand(normalized);
  if (command) {
    slots.command = command;
  }

  const allowed = new Set([
    ...definition.slots.required,
    ...definition.slots.recommended,
    ...definition.slots.optional,
  ]);

  return Object.fromEntries(
    Object.entries(slots).filter(([key]) => allowed.has(key)),
  );
};
