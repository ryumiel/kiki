type ToolRequest = {
  intent: string;
  payload?: Record<string, unknown>;
};

const start = (): void => {
  const startupRequest: ToolRequest = {
    intent: "CORE.INIT",
  };

  console.log("Agent service placeholder. Wire LiveKit here.");
  console.log("Example request:", startupRequest);
};

start();
