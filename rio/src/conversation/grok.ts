import {
  XaiRealtimeClient,
  type XaiRealtimeConfig,
} from "../realtime/xai-realtime";
import type { PlaybackEvidence } from "./playback-retirement";
import type {
  ConversationProvider,
  ProviderContext,
  ProviderSessionConfig,
  ProviderToolProposal,
  ProviderToolResult,
} from "./provider";

/** Existing Grok wire client, including its reconnect/error policy and PCM path. */
export class GrokProvider implements ConversationProvider {
  readonly id = "grok";
  readonly capabilities = {
    media: "pcm24",
    text: true,
    tools: true,
    reconnect: "automatic",
    interruption: "suppress-response",
  } as const;
  readonly pcm;
  readonly integrationRetirement = {
    enable: () => this.client.enableIntegrationRetirement(),
    retire: (token: string | null, playback: PlaybackEvidence) =>
      this.client.retireIntegrationResponse(token, playback),
    isCurrent: (token: string) =>
      this.client.isIntegrationRetirementCurrent(token),
  };
  private health: (ready: boolean) => void = () => {};
  constructor(private readonly client: XaiRealtimeClient) {
    this.pcm = {
      append: (audio: string) => client.sendAudio(audio),
      onRequest: (cb: (token: string) => void) => client.onAudioRequest(cb),
      onAudio: (cb: (audio: string, token: string) => void) =>
        client.onAudio(cb),
      onAudioDone: (cb: (token: string) => void) => client.onAudioDone(cb),
      onGenerationDone: (
        cb: (
          token: string,
          outcome: "completed" | "interrupted" | "incomplete",
        ) => void,
      ) => client.onAudioGenerationDone(cb),
    };
  }
  static create(config: XaiRealtimeConfig): GrokProvider {
    return new GrokProvider(new XaiRealtimeClient(config));
  }
  configure(config: ProviderSessionConfig) {
    this.client.configure(config);
  }
  connect() {
    return this.client.connect().then(() => this.health(true));
  }
  disconnect() {
    return this.client.disconnect();
  }
  getStatus() {
    return this.client.getStatus();
  }
  getIsResponding() {
    return this.client.getIsResponding();
  }
  updateContext(context: ProviderContext) {
    this.client.updateChannelContext(
      context.channel,
      context.state,
      context.readOnlyTools,
    );
  }
  submitTurn(text?: string) {
    if (text !== undefined) this.client.sendText(text);
    else this.client.commitAndRespond();
  }
  interrupt() {
    this.client.interrupt();
  }
  abortInput() {
    this.client.abortInput();
  }
  onHealth(cb: (connected: boolean) => void) {
    this.health = cb;
    this.client.onConnectionChanged(cb);
  }
  onTranscript(cb: (text: string, final: boolean) => void) {
    this.client.onTranscript(cb);
  }
  onResponseText(cb: (text: string, final: boolean) => void) {
    this.client.onResponseText(cb);
  }
  onResponseDone(cb: () => void) {
    this.client.onResponseDone(cb);
  }
  onToolProposal(
    cb: (proposal: ProviderToolProposal) => Promise<ProviderToolResult | null>,
  ) {
    this.client.onFunctionCall((name, args, callId) =>
      cb({ name, arguments: args, callId }),
    );
  }
}
