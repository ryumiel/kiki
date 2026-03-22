import type { IntentDefinition } from "../data/intent-definitions";

export type SlotValues = Record<string, string>;

export type GradeResult = {
  score: number;
  maxScore: number;
};

const scoreSlots = (
  slots: string[],
  values: SlotValues,
  points: number,
): number =>
  slots.reduce((total, slot) => (values[slot] ? total + points : total), 0);

export const gradeIntent = (
  definition: IntentDefinition,
  values: SlotValues,
): GradeResult => {
  const requiredScore = scoreSlots(definition.slots.required, values, 3);
  const recommendedScore = scoreSlots(definition.slots.recommended, values, 2);
  const optionalScore = scoreSlots(definition.slots.optional, values, 1);

  return {
    score: requiredScore + recommendedScore + optionalScore,
    maxScore:
      definition.slots.required.length * 3 +
      definition.slots.recommended.length * 2 +
      definition.slots.optional.length,
  };
};
