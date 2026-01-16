import { LiveKitClient } from "./livekit/client";
import { loadLiveKitConfig } from "./livekit/config";
import { startAgentServer } from "./transport/ws";

const port = Number(process.env.AGENT_WS_PORT ?? "7210");

const liveKitConfig = loadLiveKitConfig();
if (liveKitConfig) {
  const client = new LiveKitClient(liveKitConfig);
  client
    .connect()
    .then(() => {
      const status = client.getStatus();
      console.log("LiveKit status", status);
    })
    .catch((error) => {
      console.warn("LiveKit connection failed", error);
    });
} else {
  console.log("LiveKit config not set; skipping connection.");
}

startAgentServer({ port });
