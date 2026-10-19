import type {
  ConversationProvider,
  NativeAudioEvent,
  NativeConversationProvider,
  NativeInterpretation,
  NativeToolProposal,
  NativeTranscriptEvent,
  NativeTurnIdentity,
  ProviderCapabilities,
  ProviderContext,
  ProviderSessionConfig,
  ProviderToolProposal,
  ProviderToolResult,
} from "./provider";

/** Test double for a tool-capable native endpoint; NOT an Airbridge transport.
 * Deterministic text input is a complete JSON tool proposal, never inferred intent.
 */
export class DeterministicProvider implements ConversationProvider {
  readonly id = "deterministic";
  readonly capabilities: ProviderCapabilities;
  readonly native?: NativeConversationProvider;
  readonly nativeInput: Buffer[] = [];
  readonly nativeOperationBindings: string[] = [];
  readonly nativeResponseRetirements: Array<{
    operationId: string;
    responseId: string;
  }> = [];
  nativeCommits = 0;
  readonly nativeTexts: string[] = [];
  lastNativeTurn: NativeTurnIdentity | null = null;
  private interpretation: (event: NativeInterpretation) => void = () => {};
  onNativeInterpretation(callback: (event: NativeInterpretation) => void) {
    this.interpretation = callback;
  }
  emitNativeInterpretation(event: NativeInterpretation) {
    this.interpretation(event);
  }

  nativeReconciles = true;
  private nativeTool: (
    proposal: NativeToolProposal,
  ) => Promise<ProviderToolResult | null> = async () => null;
  private nativeAudio: (event: NativeAudioEvent) => boolean = () => false;
  private nativeTranscript: (event: NativeTranscriptEvent) => boolean = () =>
    false;
  private nativeResponse: (operationId: string, responseId: string) => boolean =
    () => false;
  private nativeGenerationDone: (
    operationId: string,
    responseId: string,
    output?: { itemId: string; contentIndex: number; finalSamples: number },
  ) => boolean = () => false;
  private nativeDone: (
    operationId: string,
    responseId: string,
    finalSamples: number,
  ) => boolean = () => false;
  configuration: ProviderSessionConfig | null = null;
  context: ProviderContext | null = null;
  readonly results: Array<{ callId: string; result: ProviderToolResult }> = [];
  private connected = false;
  private epoch = 0;
  private health: (ready: boolean) => void = () => {};
  private transcript: (text: string, final: boolean) => void = () => {};
  private response: (text: string, final: boolean) => void = () => {};
  private done: () => void = () => {};
  private tool: (
    proposal: ProviderToolProposal,
  ) => Promise<ProviderToolResult | null> = async () => null;
  constructor(nativeMedia = false) {
    if (nativeMedia) this.native = this;
    this.capabilities = {
      media: nativeMedia ? "native" : "none",
      text: true,
      tools: true,
      reconnect: "manual",
      interruption: "cancel-response",
    };
  }
  bindNativeOperation(operationId: string) {
    this.nativeOperationBindings.push(operationId);
  }
  notifyNativeResponseRetired(operationId: string, responseId: string) {
    this.nativeResponseRetirements.push({ operationId, responseId });
  }
  appendNativeInput(audio: Buffer) {
    this.nativeInput.push(Buffer.from(audio));
  }
  commitNativeInput(turn?: NativeTurnIdentity) {
    this.lastNativeTurn = turn ? { ...turn } : null;
    this.nativeCommits++;
    this.nativeInput.length = 0;
  }
  commitNativeText(turn: NativeTurnIdentity, text: string) {
    this.lastNativeTurn = { ...turn };
    this.nativeTexts.push(text);
    this.nativeCommits++;
  }
  async removeNativePrivateItems(_items: string[]): Promise<void> {}
  discardNativeInput() {
    this.nativeInput.length = 0;
  }
  cancelNativeResponse(_responseId: string) {
    this.done();
  }
  reconcileNativeHistory(
    _itemId: string,
    _contentIndex: number,
    _playedSamples: number,
  ) {
    return this.nativeReconciles;
  }
  onNativeToolProposal(
    callback: (
      proposal: NativeToolProposal,
    ) => Promise<ProviderToolResult | null>,
  ) {
    this.nativeTool = callback;
  }
  onNativeAudio(callback: (event: NativeAudioEvent) => boolean) {
    this.nativeAudio = callback;
  }
  onNativeTranscript(callback: (event: NativeTranscriptEvent) => boolean) {
    this.nativeTranscript = callback;
  }
  emitNativeTranscript(
    operationId: string,
    responseId: string | null,
    speaker: "pilot" | "rio",
    text: string,
    final: boolean,
  ) {
    return this.nativeTranscript({
      operationId,
      responseId,
      speaker,
      text,
      final,
    });
  }
  onNativeResponse(
    callback: (operationId: string, responseId: string) => boolean,
  ) {
    this.nativeResponse = callback;
  }
  onNativeOutputDone(
    callback: (
      operationId: string,
      responseId: string,
      finalSamples: number,
    ) => boolean,
  ) {
    this.nativeDone = callback;
  }
  onNativeGenerationDone(
    callback: (
      operationId: string,
      responseId: string,
      output?: { itemId: string; contentIndex: number; finalSamples: number },
    ) => boolean,
  ) {
    this.nativeGenerationDone = callback;
  }
  emitNativeGenerationDone(
    operationId: string,
    responseId: string,
    output?: { itemId: string; contentIndex: number; finalSamples: number },
  ) {
    return this.nativeGenerationDone(operationId, responseId, output);
  }
  emitNativeResponse(operationId: string, responseId: string) {
    return this.nativeResponse(operationId, responseId);
  }
  emitNativeOutputDone(
    operationId: string,
    responseId: string,
    finalSamples: number,
  ) {
    return this.nativeDone(operationId, responseId, finalSamples);
  }
  proposeNative(proposal: NativeToolProposal) {
    return this.nativeTool(proposal);
  }
  emitNativeAudio(
    operationId: string,
    responseId: string,
    itemId: string,
    contentIndex: number,
    startSample: number,
    pcm: Buffer,
  ) {
    return this.nativeAudio({
      operationId,
      responseId,
      itemId,
      contentIndex,
      startSample,
      pcm,
    });
  }
  configure(config: ProviderSessionConfig) {
    this.configuration = config;
  }
  async connect() {
    this.connected = true;
    this.health(true);
  }
  async disconnect() {
    ++this.epoch;
    this.connected = false;
    this.health(false);
  }
  getStatus() {
    return { state: this.connected ? "connected" : "idle" };
  }
  getIsResponding() {
    return false;
  }
  updateContext(context: ProviderContext) {
    this.context = context;
  }
  submitTurn(text?: string) {
    if (text) {
      this.transcript(text, true);
      void this.propose(JSON.parse(text));
    }
  }
  interrupt() {
    this.done();
  }
  abortInput() {
    // This native-media test double retains no audio.
    this.interrupt();
  }
  onHealth(cb: (ready: boolean) => void) {
    this.health = cb;
  }
  onTranscript(cb: (text: string, final: boolean) => void) {
    this.transcript = cb;
  }
  onResponseText(cb: (text: string, final: boolean) => void) {
    this.response = cb;
  }
  onResponseDone(cb: () => void) {
    this.done = cb;
  }
  onToolProposal(
    cb: (proposal: ProviderToolProposal) => Promise<ProviderToolResult | null>,
  ) {
    this.tool = cb;
  }
  async propose(
    proposal: ProviderToolProposal,
  ): Promise<ProviderToolResult | null> {
    const epoch = this.epoch;
    const result = await this.tool(proposal);
    if (result && this.connected && epoch === this.epoch) {
      if (this.results.length === 1024) this.results.shift();
      this.results.push({ callId: proposal.callId, result });
      if (result.continueResponse) {
        this.response(result.output, true);
        this.done();
      }
    }
    return result;
  }
  fail() {
    ++this.epoch;
    this.connected = false;
    this.health(false);
  }
  emitTranscript(text: string) {
    this.transcript(text, true);
  }
}
