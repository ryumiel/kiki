import type {
  ConversationProvider,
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
    this.capabilities = {
      media: nativeMedia ? "native" : "none",
      text: true,
      tools: true,
      reconnect: "manual",
      interruption: "cancel-response",
    };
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
