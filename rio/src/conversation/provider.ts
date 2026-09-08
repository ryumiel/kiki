import type { PttChannelContext } from "../transport/audio-ws";

export interface ProviderSessionConfig {
  instructions: string;
  tools: ReadonlyArray<{
    type: "function";
    name: string;
    description: string;
    parameters: {
      type: "object";
      properties: Record<string, unknown>;
      required?: string[];
    };
  }>;
  profile?: { model: string; voice: string; language: string; turnMode: "ptt" };
}

export interface ProviderCapabilities {
  media: "pcm24" | "native" | "none";
  text: boolean;
  tools: boolean;
  reconnect: "automatic" | "manual";
  interruption: "cancel-response" | "suppress-response" | "unsupported";
}
export interface ProviderContext {
  channel: PttChannelContext | null;
  state?: string;
}
export interface ProviderToolProposal {
  callId: string;
  name: string;
  arguments: unknown;
}
export interface ProviderToolResult {
  output: string;
  continueResponse: boolean;
}
export interface PcmTransport {
  append(audioBase64: string): void;
  onAudio(callback: (audioBase64: string) => void): void;
  onAudioDone(callback: () => void): void;
}

/** Internal Kiki boundary. Credentials, native media and wire events stay in adapters.
 * The proposal promise delivers one result; null discards a stale/duplicate event.
 * The adapter alone owns response creation/cancellation on its provider connection.
 */
export interface ConversationProvider {
  readonly id: string;
  readonly capabilities: ProviderCapabilities;
  readonly pcm?: PcmTransport;
  configure(config: ProviderSessionConfig): void;
  connect(): Promise<void>;
  disconnect(): Promise<void>;
  getStatus(): { state: string; fatal?: boolean; error?: string | null };
  getIsResponding(): boolean;
  updateContext(context: ProviderContext): void;
  submitTurn(text?: string): void;
  interrupt(): void;
  /** Discard unsubmitted input; reject new turns until this is safe. */
  abortInput(): void;
  onHealth(callback: (connected: boolean) => void): void;
  onTranscript(callback: (text: string, final: boolean) => void): void;
  onResponseText(callback: (text: string, final: boolean) => void): void;
  onResponseDone(callback: () => void): void;
  onToolProposal(
    callback: (
      proposal: ProviderToolProposal,
    ) => Promise<ProviderToolResult | null>,
  ): void;
}
