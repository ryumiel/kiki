import { startAgentServer } from "./transport/ws";

const port = Number(process.env.AGENT_WS_PORT ?? "7210");

startAgentServer({ port });
