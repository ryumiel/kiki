import { randomUUID } from "node:crypto";
import { CONVERSATION_INSTRUCTIONS } from "./policy";
import type {
  ConversationProvider,
  ProviderContext,
  ProviderSessionConfig,
  ProviderToolResult,
} from "./provider";
import {
  CONVERSATION_TOOLS,
  dispatchProposal,
  type ToolDispatcher,
} from "./tools";

export interface ConversationObserver {
  transcript?: (
    text: string,
    speaker: "pilot" | "kiki",
    final: boolean,
  ) => void;
  health?: (ready: boolean, terminalReason?: string) => void;
  done?: () => void;
  inputEnded?: (submitted: boolean) => void;
}

/** One conversation owner. No command replay, even after timeout or reconnection. */
export class ConversationSession {
  readonly conversationId = randomUUID();
  private context: ProviderContext = { channel: null };
  private provider: ConversationProvider | null = null;
  private generation = 0;
  private interruption = 0;
  private calls = new Set<string>();
  private pending = new Set<() => void>();
  private pressed = false;
  private hasAudio = false;
  private pressTimer: ReturnType<typeof setTimeout> | null = null;
  constructor(
    private readonly core: ToolDispatcher,
    private readonly observer: ConversationObserver = {},
    private readonly timeoutMs = 10_000,
  ) {}

  async replace(
    provider: ConversationProvider,
    config: ProviderSessionConfig = {
      instructions: CONVERSATION_INSTRUCTIONS,
      tools: CONVERSATION_TOOLS,
    },
  ): Promise<void> {
    await this.close();
    const generation = ++this.generation;
    this.provider = provider;
    this.calls.clear();
    const active = () =>
      this.provider === provider && generation === this.generation;
    provider.onTranscript((text, final) => {
      if (active()) this.observer.transcript?.(text, "pilot", final);
    });
    provider.onResponseText((text, final) => {
      if (active()) this.observer.transcript?.(text, "kiki", final);
    });
    provider.onResponseDone(() => {
      if (active()) this.observer.done?.();
    });
    provider.onHealth((ready) => {
      if (!active()) return;
      if (!ready) {
        this.resetPress();
        for (const cancel of this.pending) cancel();
      }
      this.observer.health?.(ready);
    });
    provider.onToolProposal(async (proposal) => {
      if (!active() || provider.getStatus().state !== "connected") return null;
      if (
        typeof proposal.callId !== "string" ||
        !proposal.callId ||
        proposal.callId.length > 256
      )
        return null;
      if (this.calls.has(proposal.callId)) return null;
      // Never evict and then dispatch a repeated call. Capacity ends this session.
      if (this.calls.size >= 1024) {
        void this.close();
        // Teardown suppresses provider callbacks. Report the session-owned
        // failure directly, after input and pending deliveries are stopped.
        this.observer.health?.(
          false,
          "Conversation call-ID capacity exhausted; restart Rio",
        );
        return null;
      }
      this.calls.add(proposal.callId);
      if (this.pending.size >= 32)
        return {
          output: JSON.stringify({
            success: false,
            outcome: "rejected",
            reason: "BUSY",
          }),
          continueResponse: true,
        };
      const interruption = this.interruption;
      return new Promise<ProviderToolResult | null>((resolve) => {
        let settled = false;
        const finish = (output: string | null) => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          this.pending.delete(cancel);
          resolve(
            output !== null && active()
              ? { output, continueResponse: interruption === this.interruption }
              : null,
          );
        };
        const cancel = () => finish(null);
        const timer = setTimeout(
          () =>
            finish(
              JSON.stringify({
                success: false,
                outcome: "unknown",
                reason: "TIMEOUT",
              }),
            ),
          this.timeoutMs,
        );
        this.pending.add(cancel);
        void dispatchProposal(this.core, proposal).then(finish, () =>
          finish(
            JSON.stringify({
              success: false,
              outcome: "unknown",
              reason: "DISPATCH_FAILED",
            }),
          ),
        );
      });
    });
    try {
      provider.configure(config);
      await provider.connect();
      if (active()) provider.updateContext(this.context);
    } catch (error) {
      if (
        active() &&
        (provider.capabilities.reconnect === "manual" ||
          provider.getStatus().fatal)
      )
        await this.close();
      throw error;
    }
  }

  updateContext(context: ProviderContext): void {
    this.context = context;
    this.provider?.updateContext(context);
  }
  updateState(state: string): void {
    // Telemetry updates the next turn's context without mutating an active
    // provider response or sending configuration traffic while idle.
    this.context = { ...this.context, state };
  }
  submitText(text: string): void {
    if (this.pressed) this.cancelInput();
    if (
      !this.provider?.capabilities.text ||
      this.provider.getStatus().state !== "connected"
    )
      throw new Error("Provider not ready for text");
    if (!text || text.length > 16_384) throw new Error("Invalid text turn");
    this.interrupt();
    if (this.provider.getStatus().state !== "connected")
      throw new Error("Provider is recovering abandoned input");
    this.provider.updateContext(this.context);
    this.provider.submitTurn(text);
  }
  isResponding(): boolean {
    return this.provider?.getIsResponding() ?? false;
  }
  isPressed(): boolean {
    return this.pressed;
  }
  cancelInput(): void {
    const abandon =
      this.pressed &&
      (this.hasAudio || this.provider?.capabilities.media === "native");
    this.resetPress();
    this.interrupt();
    if (abandon) this.provider?.abortInput();
  }
  press(context: ProviderContext): boolean {
    if (this.pressed || this.provider?.getStatus().state !== "connected")
      return false;
    this.interrupt();
    if (this.provider?.getStatus().state !== "connected") return false;
    this.pressed = true;
    this.hasAudio = false;
    this.updateContext(context);
    this.pressTimer = setTimeout(() => {
      this.cancelInput();
    }, 20_000);
    return true;
  }
  appendAudio(audio: Buffer): void {
    if (!this.pressed || !this.provider?.pcm || audio.length === 0) return;
    this.hasAudio = true;
    this.provider.pcm.append(audio.toString("base64"));
  }
  release(): boolean {
    if (!this.pressed) return false;
    const submit =
      this.hasAudio || this.provider?.capabilities.media === "native";
    this.resetPress(submit);
    if (submit) this.provider?.submitTurn();
    return submit;
  }
  interrupt(): void {
    ++this.interruption;
    if (
      this.provider &&
      this.provider.capabilities.interruption !== "unsupported"
    )
      this.provider.interrupt();
  }
  private resetPress(submitted = false): void {
    const wasPressed = this.pressed;
    if (this.pressTimer) clearTimeout(this.pressTimer);
    this.pressTimer = null;
    this.pressed = false;
    this.hasAudio = false;
    if (wasPressed) this.observer.inputEnded?.(submitted);
  }
  async close(): Promise<void> {
    ++this.generation;
    this.resetPress();
    for (const cancel of this.pending) cancel();
    this.pending.clear();
    const old = this.provider;
    this.provider = null;
    if (old) await old.disconnect();
  }
}
