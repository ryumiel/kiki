import { createInterface } from "node:readline";
import { CONTRACT_VERSION } from "./contracts/index";
import { DeterministicProvider } from "./conversation/deterministic";
import { qualifyMissionResult } from "./conversation/mission-query";
import type { ProviderToolProposal } from "./conversation/provider";
import { ConversationSession } from "./conversation/session";
import { RioCoordinator } from "./coordinator/coordinator";
import { ContextQueryClient } from "./core/context-query";
import { buildStateContextPrompt, CoreStateClient } from "./core/state-client";

const token = process.env.KIKI_IPC_TOKEN;
if (!token?.trim())
  throw new Error(
    "Explicit test KIKI_IPC_TOKEN required; no credential files are read",
  );
const controlUrl = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";
const stateUrl = process.env.CORE_HTTP_URL ?? "http://127.0.0.1:7201";
for (const [value, scheme] of [
  [controlUrl, "ws:"],
  [stateUrl, "http:"],
]) {
  const url = new URL(value);
  if (url.hostname !== "127.0.0.1" || url.protocol !== scheme)
    throw new Error(
      "Simulation uses 127.0.0.1 only; remote hosts require an external protected tunnel",
    );
}
const core = new RioCoordinator(controlUrl, { token, requestTimeoutMs: 500 });
const state = new CoreStateClient(stateUrl, { token });
let provider = new DeterministicProvider(true);
const output = (value: unknown) =>
  process.stdout.write(`${JSON.stringify(value)}\n`);
const conversation = new ConversationSession(
  {
    sendToolRequest: (intent, args, hooks) => {
      if (!state.isSynchronized())
        return Promise.resolve({
          version: CONTRACT_VERSION,
          executed: false,
          blocked_reason: "CORE_UNAVAILABLE" as const,
        });
      return core.sendToolRequest(intent, args, hooks);
    },
  },
  {
    transcript: (text, speaker, final) =>
      output({ event: "transcript", text, speaker, final }),
    health: (_ready, terminalReason) => {
      if (terminalReason) output({ event: "failure", error: terminalReason });
    },
  },
  10_000,
  "dcs",
  () =>
    buildStateContextPrompt(state.getState(), {
      synchronized: state.isSynchronized(),
      capabilities: core.getCapabilityHints(),
    }),
  () => (state.isSynchronized() ? state.getState().context?.binding : null),
  {
    transport: new ContextQueryClient(stateUrl, token),
    snapshot: () =>
      state.isSynchronized() ? (state.getState().context ?? null) : null,
    qualify: (_proposal, result) =>
      qualifyMissionResult(
        result,
        state.isSynchronized() ? state.getState().context : null,
      ),
  },
);
core.onConnectionChanged((ready) => {
  state.disconnect();
  if (ready) state.connect();
});
const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
let closing = false;
async function close() {
  if (closing) return;
  closing = true;
  input.close();
  await conversation.close();
  state.disconnect();
  core.disconnect();
}
async function ready() {
  const deadline = Date.now() + 5000;
  while (!state.isSynchronized()) {
    if (Date.now() > deadline)
      throw new Error("Core state resynchronization timeout");
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}
async function main() {
  await core.connectToCore();
  await ready();
  await conversation.replace(provider);
  output({
    event: "ready",
    simulation: true,
    conversationId: conversation.conversationId,
    revision: state.getState().revision,
  });
  for await (const line of input) {
    if (line.length > 16_384) throw new Error("Input limit exceeded");
    const command = JSON.parse(line) as {
      op: string;
      proposal: ProviderToolProposal;
      text?: string;
    };
    if (command.op === "shutdown") break;
    if (command.op === "replace") {
      provider = new DeterministicProvider(true);
      await conversation.replace(provider);
    } else if (command.op === "interrupt") conversation.interrupt();
    else if (command.op === "reconnect") {
      core.disconnect();
      await core.connectToCore();
      await ready();
    } else if (command.op === "text")
      conversation.submitText(command.text ?? "");
    else if (command.op === "tool") {
      // A simulation proposal belongs to a real turn so Binding and query
      // observations are captured before the provider can dispatch it.
      if (!conversation.press({ channel: null }) || !conversation.release())
        throw new Error("Simulation provider could not start a tool turn");
      const result = await provider.propose(command.proposal);
      output({
        event: "result",
        callId: command.proposal.callId,
        result: result ? JSON.parse(result.output) : null,
      });
    } else throw new Error(`Unknown op: ${command.op}`);
    output({
      event: "ack",
      op: command.op,
      synchronized: state.isSynchronized(),
    });
  }
}
process.once("SIGINT", () => {
  void close();
});
process.once("SIGTERM", () => {
  void close();
});
void main()
  .catch((error) => {
    output({ event: "failure", error: String(error) });
    process.exitCode = 1;
  })
  .finally(close);
