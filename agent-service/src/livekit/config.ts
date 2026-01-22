export type LiveKitConfig = {
  url: string;
  apiKey: string;
  apiSecret: string;
};

export type XaiConfig = {
  apiKey: string;
  model?: string;
  voice?: string;
};

export const loadLiveKitConfig = (): LiveKitConfig | null => {
  const url = process.env.LIVEKIT_URL;
  const apiKey = process.env.LIVEKIT_API_KEY;
  const apiSecret = process.env.LIVEKIT_API_SECRET;

  if (!url || !apiKey || !apiSecret) {
    return null;
  }

  return {
    url,
    apiKey,
    apiSecret,
  };
};

export const loadXaiConfig = (): XaiConfig | null => {
  const apiKey = process.env.XAI_API_KEY;

  if (!apiKey) {
    return null;
  }

  return {
    apiKey,
    model: process.env.XAI_MODEL,
    voice: process.env.XAI_VOICE,
  };
};
