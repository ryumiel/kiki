import { randomUUID } from "node:crypto";
import { OpenAIProvider, type OpenAITransportFixture } from "./openai";
import { type PlaybackEvidence, playbackEndMs } from "./playback-retirement";
import { INITIAL_AIRBRIDGE_PROFILE } from "./policy";
import type {
  ConversationProvider,
  PcmTransport,
  ProviderContext,
  ProviderSessionConfig,
  ProviderToolProposal,
  ProviderToolResult,
} from "./provider";

type Output = {
  response: string;
  token: string | null;
  itemId: string;
  contentIndex: number;
  samples: number;
};

/** Adapts OpenAI's identified transport to the existing Integration PCM route. */
export class OpenAIIntegrationProvider implements ConversationProvider {
  readonly id = "openai";
  readonly capabilities = {
    media: "pcm24",
    text: false,
    tools: true,
    reconnect: "manual",
    interruption: "cancel-response",
  } as const;
  private readonly client: OpenAIProvider;
  private operation: string | null = null;
  private output: Output | null = null;
  private retiredToken: string | null = null;
  private lifecycle = 0;
  private requestSequence = 0;
  private recovering = false;
  private error: string | null = null;
  private health: (ready: boolean) => void = () => {};
  private transcript: (text: string, final: boolean) => void = () => {};
  private responseText: (text: string, final: boolean) => void = () => {};
  private done: () => void = () => {};
  private tool: (
    proposal: ProviderToolProposal,
  ) => Promise<ProviderToolResult | null> = async () => null;
  private request: Parameters<PcmTransport["onRequest"]>[0] = () => {};
  private audio: Parameters<PcmTransport["onAudio"]>[0] = () => {};
  private audioDone: Parameters<PcmTransport["onAudioDone"]>[0] = () => {};
  private generationDone: Parameters<PcmTransport["onGenerationDone"]>[0] =
    () => {};

  readonly pcm: PcmTransport = {
    append: (base64) =>
      this.client.appendNativeInput(Buffer.from(base64, "base64")),
    onRequest: (callback) => {
      this.request = callback;
    },
    onAudio: (callback) => {
      this.audio = callback;
    },
    onAudioDone: (callback) => {
      this.audioDone = callback;
    },
    onGenerationDone: (callback) => {
      this.generationDone = callback;
    },
  };

  readonly integrationRetirement = {
    enable: () => {},
    retire: (token: string | null, playback: PlaybackEvidence) =>
      this.retire(token, playback),
    isCurrent: (token: string) =>
      this.operation !== null && this.retiredToken === token,
  };

  constructor(authPath: string, fixture?: OpenAITransportFixture) {
    this.client = new OpenAIProvider(authPath, fixture, "integration");
    this.client.onHealth((ready) => {
      if (ready) return;
      const lifecycle = this.lifecycle;
      const heldRetirement = this.retiredToken !== null;
      const token = this.output?.token;
      this.operation = null;
      this.output = null;
      this.retiredToken = null;
      if (token) this.generationDone(token, "incomplete");
      this.health(false);
      if (heldRetirement && lifecycle === this.lifecycle) void this.recover();
    });
    this.client.onNativeResponse((operation, response) => {
      if (operation !== this.operation) return false;
      this.retiredToken = null;
      this.output = {
        response,
        token: null,
        itemId: "",
        contentIndex: 0,
        samples: 0,
      };
      return true;
    });
    this.client.onNativeAudio((event) => {
      const output = this.current(event.operationId, event.responseId);
      if (!output) return false;
      if (!output.token) {
        output.token = String(++this.requestSequence);
        output.itemId = event.itemId;
        output.contentIndex = event.contentIndex;
        this.request(output.token);
      }
      output.samples += event.pcm.length / 2;
      this.audio(event.pcm.toString("base64"), output.token);
      return true;
    });
    this.client.onNativeGenerationDone((operation, response, audio) => {
      if (!this.current(operation, response)) return false;
      if (!audio) this.client.notifyNativeResponseRetired(operation, response);
      return true;
    });
    this.client.onNativeOutputDone((operation, response) => {
      const output = this.current(operation, response);
      if (!output?.token) return false;
      this.audioDone(output.token);
      this.client.notifyNativeResponseRetired(operation, response);
      return true;
    });
    this.client.onResponseDone(() => {
      const token = this.output?.token;
      if (token) this.generationDone(token, "completed");
      this.done();
    });
    this.client.onNativeTranscript((event) => {
      if (event.operationId !== this.operation) return false;
      if (event.speaker === "pilot") this.transcript(event.text, event.final);
      else if (event.responseId === this.output?.response)
        this.responseText(event.text, event.final);
      return true;
    });
    this.client.onNativeToolProposal(
      ({ operationId, responseId, ...proposal }) =>
        this.current(operationId, responseId)
          ? this.tool(proposal)
          : Promise.resolve(null),
    );
  }

  configure(config: ProviderSessionConfig): void {
    // Realtime requires a single root object schema. ConversationSession still
    // validates every proposal against the full conditional Jester schema.
    const tools = config.tools.map((tool) => {
      if (tool.name !== "execute_jester") return tool;
      const { type, properties, required } = tool.parameters;
      return {
        ...tool,
        parameters: { type, properties, required, additionalProperties: false },
      };
    });
    this.client.configure({
      ...config,
      tools,
      profile: INITIAL_AIRBRIDGE_PROFILE,
    });
  }

  connect(): Promise<void> {
    if (this.operation) return Promise.resolve();
    return this.open(++this.lifecycle);
  }

  private async open(lifecycle: number): Promise<void> {
    this.error = null;
    try {
      await this.client.connect();
      if (lifecycle !== this.lifecycle) return;
      const operation = randomUUID();
      this.client.bindNativeOperation(operation);
      this.operation = operation;
      this.health(true);
    } catch (error) {
      if (lifecycle !== this.lifecycle) return;
      this.error =
        error instanceof Error ? error.message : "OPENAI_SETUP_FAILED";
      this.health(false);
      throw error;
    }
  }

  async disconnect(): Promise<void> {
    ++this.lifecycle;
    this.retiredToken = null;
    await this.client.disconnect();
  }

  getStatus() {
    const { state } = this.client.getStatus();
    if (this.operation)
      return { state: "connected", fatal: false, error: null };
    if (this.recovering || state === "connecting")
      return { state: "connecting", fatal: false, error: null };
    return {
      state: "idle",
      fatal: true,
      error: this.error?.startsWith("OpenAI credential unavailable")
        ? this.error
        : "OpenAI voice connection unavailable. Check the Rio credential and provider access, then restart Rio.",
    };
  }

  getIsResponding(): boolean {
    return this.client.getIsResponding();
  }

  updateContext(context: ProviderContext): void {
    this.client.updateContext(context);
  }

  submitTurn(): void {
    this.retiredToken = null;
    this.client.commitNativeInput();
  }

  interrupt(): void {
    if (this.getIsResponding()) this.abortInput();
  }

  abortInput(): void {
    if (this.operation) void this.recover();
  }

  private current(operation: string, response: string): Output | null {
    return operation === this.operation && this.output?.response === response
      ? this.output
      : null;
  }

  private async retire(
    token: string | null,
    playback: PlaybackEvidence,
  ): Promise<boolean> {
    const lifecycle = this.lifecycle;
    const operation = this.operation;
    const output = this.output;
    this.retiredToken = null;
    if (output?.token) this.generationDone(output.token, "interrupted");
    if (
      operation &&
      output?.token &&
      output.token === token &&
      playback !== null
    ) {
      const isCurrent = () =>
        this.lifecycle === lifecycle &&
        this.operation === operation &&
        this.output === output;
      try {
        if (!isCurrent()) return false;
        const [evidence] = await Promise.all([
          playback,
          this.client.cancelNativeResponse(output.response),
        ]);
        const checkpoint =
          typeof evidence === "number"
            ? {
                itemId: output.itemId,
                contentIndex: output.contentIndex,
                playedSamples: evidence,
              }
            : evidence;
        if (
          isCurrent() &&
          checkpoint &&
          playbackEndMs(output, checkpoint) !== null &&
          (await this.client.reconcileNativeHistory(
            checkpoint.itemId,
            checkpoint.contentIndex,
            checkpoint.playedSamples,
          )) &&
          isCurrent()
        ) {
          this.output = null;
          this.retiredToken = output.token;
          return true;
        }
      } catch {
        // An uncertain acknowledgement never authorizes the buffered turn.
      }
    }
    // A shutdown during acknowledgement owns the lifecycle and must stay closed.
    if (lifecycle === this.lifecycle) await this.recover();
    return false;
  }

  private async recover(): Promise<void> {
    if (this.recovering) return;
    this.recovering = true;
    this.retiredToken = null;
    const lifecycle = ++this.lifecycle;
    try {
      await this.client.disconnect();
      if (lifecycle === this.lifecycle) await this.open(lifecycle);
    } catch {
      // The setup error has already been surfaced through provider health.
    } finally {
      this.recovering = false;
      if (lifecycle === this.lifecycle && !this.operation) this.health(false);
    }
  }

  onHealth(callback: (ready: boolean) => void): void {
    this.health = callback;
  }
  onTranscript(callback: (text: string, final: boolean) => void): void {
    this.transcript = callback;
  }
  onResponseText(callback: (text: string, final: boolean) => void): void {
    this.responseText = callback;
  }
  onResponseDone(callback: () => void): void {
    this.done = callback;
  }
  onToolProposal(
    callback: (
      proposal: ProviderToolProposal,
    ) => Promise<ProviderToolResult | null>,
  ): void {
    this.tool = callback;
  }
}
