export type XaiConfig = {
  apiKey: string;
  model?: string;
  voice?: string;
  reasoningEffort?: "high" | "none";
};

export type XaiConfigOverrides = {
  model?: string;
  voice?: string;
  reasoningEffort?: "high" | "none";
};

export const loadXaiConfig = (
  overrides?: XaiConfigOverrides,
): XaiConfig | null => {
  const apiKey = process.env.XAI_API_KEY;

  if (!apiKey) {
    return null;
  }

  const model = overrides?.model;
  const voice = overrides?.voice;

  return {
    apiKey,
    model,
    voice,
    reasoningEffort: overrides?.reasoningEffort,
  };
};
