"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.loadXaiConfig = exports.loadLiveKitConfig = void 0;
const loadLiveKitConfig = () => {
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
exports.loadLiveKitConfig = loadLiveKitConfig;
const loadXaiConfig = () => {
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
exports.loadXaiConfig = loadXaiConfig;
