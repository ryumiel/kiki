import type { PttChannelContext } from "../transport/audio-ws";
import type { TrainingCoach } from "./training-coach";

export type ProviderResponseDirective =
  | { kind: "tool"; name: string }
  | { kind: "speech" };

export interface ProviderSessionConfig {
  instructions: string;
  interpretationOnly?: boolean;
  textOnly?: boolean;
  reasoningEffort?: "minimal" | "low";
  initialResponse?: ProviderResponseDirective;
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
export interface NativeToolProposal extends ProviderToolProposal {
  operationId: string;
  responseId: string;
}
export interface NativeAudioEvent {
  operationId: string;
  responseId: string;
  itemId: string;
  contentIndex: number;
  startSample: number;
  pcm: Buffer;
}
export interface NativeTranscriptEvent {
  operationId: string;
  responseId: string | null;
  speaker: "pilot" | "rio";
  text: string;
  final: boolean;
}
export interface NativeTurnIdentity {
  operationId: string;
  utteranceId: number;
  authorityEpoch: number;
}
export interface NativeInterpretation extends NativeTurnIdentity {
  text: string;
  unclear: boolean;
}
/** Optional identified native-operation adapter; legacy adapters do not implement it. */
export interface NativeConversationProvider {
  responseHistory?: "provider" | "local";
  setupTimeoutMs?: number;
  handleTrainingTool?(
    proposal: NativeToolProposal,
  ): Promise<ProviderToolResult | null>;
  bindNativeOperation(operationId: string): void;
  notifyNativeResponseRetired(operationId: string, responseId: string): void;
  prepareNativeTurn?(turn: NativeTurnIdentity): void;
  appendNativeInput(audio: Buffer): void;
  commitNativeInput(turn?: NativeTurnIdentity): void;
  /** Shared final transcript input for a speech-only native response. */
  commitNativeText?(turn: NativeTurnIdentity, text: string): void;
  onNativeInterpretation?(
    callback: (event: NativeInterpretation) => void,
  ): void;
  coachNativeTraining?: TrainingCoach;
  renderNativeSpeech?(
    text: string,
    slow: boolean,
    signal: AbortSignal,
  ): Promise<Buffer>;
  completeNativeDelivery?(operationId: string, responseId: string): void;
  interruptNativePending?(): void;
  cancelNativePendingTurn?(): boolean | Promise<boolean>;
  cancelNativePrivateResponse?(responseId: string): Promise<void>;
  removeNativePrivateItems?(items: string[]): Promise<void>;
  discardNativeInput(): Promise<void> | void;
  /** Synchronously fence operation work before End waits for response retirement. */
  retireNativeOperation?(): void;
  cancelNativeResponse(responseId: string): Promise<void> | void;
  reconcileNativeHistory(
    itemId: string,
    contentIndex: number,
    playedSamples: number,
  ): Promise<boolean> | boolean;
  onNativeToolProposal(
    callback: (
      proposal: NativeToolProposal,
    ) => Promise<ProviderToolResult | null>,
  ): void;
  onNativeAudio(callback: (event: NativeAudioEvent) => boolean): void;
  onNativeResponse(
    callback: (operationId: string, responseId: string) => boolean,
  ): void;
  onNativeGenerationDone(
    callback: (
      operationId: string,
      responseId: string,
      output?: { itemId: string; contentIndex: number; finalSamples: number },
    ) => boolean,
  ): void;
  onNativeOutputDone(
    callback: (
      operationId: string,
      responseId: string,
      finalSamples: number,
    ) => boolean,
  ): void;
  onNativeTranscript(callback: (event: NativeTranscriptEvent) => boolean): void;
}
export interface ProviderToolResult {
  output: string;
  continueResponse: boolean;
  /** Host emits the continuation audio instead of asking the provider to speak. */
  externalResponse?: boolean;
  nextResponse?: ProviderResponseDirective;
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
  readonly native?: NativeConversationProvider;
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
