export type LiveKitConfig = {
  url: string;
  apiKey: string;
  apiSecret: string;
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
