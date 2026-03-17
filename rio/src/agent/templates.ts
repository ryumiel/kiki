import type { IntentDefinition } from "../data/intent-definitions";

export type SlotValues = Record<string, string>;

export const renderGoldLine = (
  definition: IntentDefinition,
  slots: SlotValues,
): string => {
  const template =
    definition.goldLines.dcs ??
    definition.goldLines[Object.keys(definition.goldLines)[0]];
  const normalizedSlots = Object.fromEntries(
    Object.entries(slots).map(([key, value]) => [key.toUpperCase(), value]),
  );

  return template.replace(/\{([A-Z0-9_]+)\}/g, (match, key) => {
    const value = normalizedSlots[key];

    return value ?? match;
  });
};
