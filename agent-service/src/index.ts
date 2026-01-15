import { startAgentServer } from "./transport/ws.js";

const port = Number(process.env.AGENT_WS_PORT ?? "7210");

startAgentServer({ port });
