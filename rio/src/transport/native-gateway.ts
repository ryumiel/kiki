import type { AddressInfo, Socket } from "node:net";
import type { NativeClientMessage } from "../contracts/generated-types";
import type { ConversationProvider } from "../conversation/provider";
import type { ConversationSession } from "../conversation/session";
import { encodeNativeClient, NativeClientDecoder } from "./native-client";
import {
  listenNativeEndpoint,
  type NativeEndpoint,
  nativeEndpointPath,
} from "./native-endpoint";
import { NativeWriter } from "./native-writer";
import {
  type ClientEndpoint,
  listenRemoteEndpoint,
  type RemoteEndpoint,
} from "./remote-endpoint";

const nativeProfile: { version: number; limits: { outcome_capacity: number } } =
  require("../../../contracts/native-client-v2.json");
const OUTCOME_ROUTING_RETENTION_MS = 60_000;
const MAX_PENDING_REJECTIONS = 4;

// Decoder validates the generated client union before delivery.
type ClientMessage = NativeClientMessage;
type Output = { id: number; samples: number; played: number; done: boolean };
type OwnedOperation = { expiresAt: number | null; lastOutputId: number };
type Attachment = {
  socket: Socket;
  writer: NativeWriter;
  decoder: NativeClientDecoder;
  hello: boolean;
  lastRequest: number;
  lastReceived: number;
  ready: boolean;
  startPending: boolean;
  startRequest: number | null;
  endPending: boolean;
  pending: number;
  pressPending: boolean;
  pressRequest: number | null;
  pressed: number | null;
  output: Output | null;
  ownedOperations: Map<string, OwnedOperation>;
  revoked: boolean;
  heartbeat: ReturnType<typeof setInterval>;
};

/** One selected transport attachment; ConversationSession remains the lifecycle authority. */
export class NativeGateway {
  private endpoint: NativeEndpoint | RemoteEndpoint | null = null;
  private attachment: Attachment | null = null;
  private readonly rejectedSockets = new Set<Socket>();
  private closing = false;
  private starting = false;

  constructor(
    private readonly root: string,
    private readonly session: ConversationSession,
    private provider: ConversationProvider | null,
    private readonly coreReady: () => boolean,
    private readonly mode: "dcs" | "general" | "training",
    private readonly binding: ClientEndpoint = { transport: "unix" },
  ) {}

  get path(): string {
    if (this.binding.transport !== "unix")
      throw new Error("TCP gateway has no Unix path");
    return this.endpoint && "path" in this.endpoint
      ? this.endpoint.path
      : nativeEndpointPath(this.root);
  }

  get address(): AddressInfo | null {
    return this.endpoint && "address" in this.endpoint
      ? this.endpoint.address
      : null;
  }

  setProvider(provider: ConversationProvider | null): void {
    this.provider = provider?.native ? provider : null;
    this.refreshStatus(
      this.provider ? "provider_configured" : "configure_native_provider",
    );
  }

  async listen(): Promise<void> {
    if (this.endpoint || this.starting || this.closing)
      throw new Error("native gateway already started");
    this.starting = true;
    try {
      const endpoint =
        this.binding.transport === "tcp"
          ? await listenRemoteEndpoint(this.binding, (socket) =>
              this.accept(socket),
            )
          : await listenNativeEndpoint(this.root, (socket) =>
              this.accept(socket),
            );
      if (this.closing) {
        await endpoint.close();
        throw new Error("native gateway closed during startup");
      }
      this.endpoint = endpoint;
    } finally {
      this.starting = false;
    }
  }

  async close(): Promise<void> {
    this.closing = true;
    const attachment = this.attachment;
    if (attachment) this.revoke(attachment);
    for (const socket of this.rejectedSockets) socket.destroy();
    await this.session.endNative(null);
    if (this.endpoint) {
      await this.endpoint.close();
      this.endpoint = null;
    }
  }

  /** Called by the session's identified observers. */
  nativeAudio(
    operationId: string,
    outputId: number,
    startSample: number,
    pcm: Buffer,
  ): boolean {
    const a = this.attachment;
    if (
      !a ||
      !a.hello ||
      a.revoked ||
      this.session.nativeOperationId() !== operationId
    )
      return false;
    if (!a.output || a.output.id !== outputId)
      a.output = { id: outputId, samples: 0, played: 0, done: false };
    const output = a.output;
    const samples = pcm.length / 2;
    if (
      startSample !== output.samples ||
      output.samples + samples - output.played > 120_000
    ) {
      void this.session.endNative(operationId, "OUTPUT_CAPACITY");
      this.status(a, "output_capacity");
      return false;
    }
    const sent = a.writer.send(
      {
        type: "output_audio",
        operation_id: operationId,
        output_id: outputId,
        start_sample: startSample,
        pcm_base64: pcm.toString("base64"),
      },
      "media",
    );
    if (!sent) {
      void this.session.endNative(operationId, "OUTPUT_CAPACITY");
      return false;
    }
    output.samples += samples;
    const owned = a.ownedOperations.get(operationId);
    if (owned) owned.lastOutputId = Math.max(owned.lastOutputId, outputId);
    if (startSample === 0) this.status(a, "output_active");
    return true;
  }

  nativeOutputDone(
    operationId: string,
    outputId: number,
    finalSamples: number,
  ): void {
    const a = this.attachment;
    if (
      !a ||
      a.revoked ||
      a.output?.id !== outputId ||
      this.session.nativeOperationId() !== operationId
    )
      return;
    if (
      a.writer.send(
        {
          type: "output_done",
          operation_id: operationId,
          output_id: outputId,
          final_samples: finalSamples,
        },
        "media",
      )
    ) {
      a.output.done = true;
      this.status(a, "output_done");
    } else void this.session.endNative(operationId, "OUTPUT_CAPACITY");
  }

  nativeOutputAborted(
    operationId: string,
    outputId: number,
    reason: string,
  ): void {
    const a = this.attachment;
    if (!a || a.revoked || a.output?.id !== outputId) return;
    a.writer.purgeOutput(operationId, outputId);
    a.output = null;
    a.writer.send({
      type: "output_abort",
      operation_id: operationId,
      output_id: outputId,
      reason: this.safe(reason),
    });
    this.status(a, "output_aborted");
  }

  nativeInputAborted(
    operationId: string,
    utteranceId: number,
    reason: string,
  ): void {
    const a = this.attachment;
    if (!a || a.revoked) return;
    if (a.pressed === utteranceId) a.pressed = null;
    a.writer.send({
      type: "input_aborted",
      operation_id: operationId,
      utterance_id: utteranceId,
      reason: this.safe(reason),
    });
    this.status(a, "input_aborted");
  }

  nativeOperationEnded(operationId: string, reason: string): void {
    const a = this.attachment;
    if (!a || a.revoked) return;
    const owned = a.ownedOperations.get(operationId);
    if (owned) owned.expiresAt = Date.now() + OUTCOME_ROUTING_RETENTION_MS;
    if (a.output) a.writer.purgeOutput(operationId, a.output.id);
    a.output = null;
    a.pressed = null;
    this.status(a, this.safe(reason));
  }

  nativeTranscript(
    operationId: string,
    speaker: "pilot" | "rio",
    text: string,
    final: boolean,
    role?: "tower" | "instructor",
  ): void {
    const a = this.attachment;
    if (a && !a.revoked && this.session.nativeOperationId() === operationId)
      a.writer.send({
        type: "transcript",
        operation_id: operationId,
        speaker,
        ...(role !== undefined ? { role } : {}),
        text,
        final,
      });
  }

  nativeOutcome(record: unknown): void {
    const a = this.attachment;
    const operationId = (record as { operation_id?: unknown })?.operation_id;
    if (a) this.pruneOwnedOperations(a);
    if (
      a &&
      !a.revoked &&
      typeof operationId === "string" &&
      a.ownedOperations.has(operationId)
    )
      a.writer.send({ type: "outcome", record });
  }

  refreshStatus(reason = "state_changed"): void {
    const a = this.attachment;
    if (a?.hello && !a.revoked) this.status(a, reason);
  }

  private pruneOwnedOperations(a: Attachment): void {
    const now = Date.now();
    for (const [id, owned] of a.ownedOperations)
      if (owned.expiresAt !== null && owned.expiresAt <= now)
        a.ownedOperations.delete(id);
  }

  private safe(reason: string): string {
    return /^[A-Za-z0-9_.: /-]{1,128}$/.test(reason)
      ? reason
      : "operation_failed";
  }

  // Expose only public Training failure identifiers, never provider error text.
  private providerFailureReason(reason: string): string {
    if (
      this.mode !== "training" ||
      this.session.nativeOperationId() ||
      (reason !== "provider_unavailable" &&
        reason !== "PROVIDER_LOST" &&
        reason !== "provider_changed")
    )
      return reason;
    const error = this.provider?.getStatus().error;
    switch (error) {
      case "TRAINING_ROLE_VOICE_UNAVAILABLE":
      case "TRAINING_INSTRUCTOR_UNAVAILABLE":
      case "TRAINING_DIRECTOR_UNAVAILABLE":
      case "TRAINING_TRANSCRIPTION_UNAVAILABLE":
      case "TRAINING_RESPONSE_INVALID":
        return error;
      default:
        return reason;
    }
  }

  private status(a: Attachment, reason: string): void {
    if (!a.hello || a.revoked) return;
    const operation = this.session.nativeOperationId();
    a.writer.send({
      type: "status",
      provider: operation
        ? "ready"
        : a.startPending
          ? "connecting"
          : "unavailable",
      mode: this.mode,
      core:
        this.mode !== "dcs"
          ? "not_applicable"
          : this.coreReady()
            ? "ready"
            : "unavailable",
      operation_id: operation,
      input_active: !!operation && a.pressed !== null,
      output_active: !!operation && a.output !== null,
      reason: this.safe(this.providerFailureReason(reason)),
    });
  }

  private accept(socket: Socket): void {
    if (this.closing) {
      socket.destroy();
      return;
    }
    if (this.rejectedSockets.size >= MAX_PENDING_REJECTIONS) {
      socket.destroy();
      return;
    }
    if (this.attachment) {
      this.rejectBusy(socket);
      return;
    }
    try {
      socket.setNoDelay(true);
    } catch {
      socket.destroy();
      return;
    }
    const a = {} as Attachment;
    a.socket = socket;
    a.hello = false;
    a.lastRequest = 0;
    a.lastReceived = performance.now();
    a.ready = false;
    a.startPending = false;
    a.startRequest = null;
    a.endPending = false;
    a.pending = 0;
    a.pressPending = false;
    a.pressRequest = null;
    a.pressed = null;
    a.output = null;
    a.ownedOperations = new Map();
    a.revoked = false;
    a.writer = new NativeWriter(socket, () => this.revoke(a));
    a.decoder = new NativeClientDecoder("client", (message) =>
      this.receive(a, message as ClientMessage),
    );
    a.heartbeat = setInterval(() => {
      if (a.revoked) return;
      if (performance.now() - a.lastReceived >= 5_000) {
        this.revoke(a);
        return;
      }
      if (a.hello) a.writer.send({ type: "heartbeat" });
      this.status(a, "heartbeat");
    }, 1_000);
    a.heartbeat.unref();
    this.attachment = a;
    socket.on("data", (bytes) => {
      if (a.revoked) return;
      try {
        a.decoder.push(bytes);
      } catch {
        this.revoke(a);
      }
    });
    socket.on("close", () => this.revoke(a));
    socket.on("error", () => this.revoke(a));
    socket.on("end", () => this.revoke(a));
  }

  private rejectBusy(socket: Socket): void {
    this.rejectedSockets.add(socket);
    let replied = false;
    const decoder = new NativeClientDecoder("client", (value) => {
      if (replied) return;
      const message = value as ClientMessage;
      if (message.type === "hello") {
        replied = true;
        socket.end(
          encodeNativeClient("server", {
            type: "hello_reply",
            request_id: message.request_id,
            version: nativeProfile.version,
            mode: this.mode,
            result:
              message.version === nativeProfile.version ? "busy" : "invalid",
            reason:
              message.version === nativeProfile.version
                ? "attachment_busy"
                : "unsupported_version",
          }),
          () => socket.destroy(),
        );
      } else socket.destroy();
    });
    const timer = setTimeout(() => socket.destroy(), 5_000);
    timer.unref();
    socket.on("data", (bytes) => {
      try {
        decoder.push(bytes);
      } catch {
        socket.destroy();
      }
    });
    socket.on("close", () => {
      clearTimeout(timer);
      this.rejectedSockets.delete(socket);
    });
    socket.on("error", () => socket.destroy());
  }

  private revoke(a: Attachment): void {
    if (a.revoked) return;
    a.revoked = true;
    clearInterval(a.heartbeat);
    a.writer.close();
    if (this.attachment === a) this.attachment = null;
    void this.session.endNative(null);
  }

  private reply(
    a: Attachment,
    requestId: number,
    result: string,
    operationId: string | null,
    reason: string,
  ): void {
    if (a.revoked) return;
    a.writer.send({
      type: "reply",
      request_id: requestId,
      result,
      operation_id: operationId,
      reason: this.safe(reason),
    });
  }

  private sendOutcomes(
    a: Attachment,
    message: Extract<ClientMessage, { type: "outcomes" }>,
  ): void {
    const snapshot = this.session.nativeOutcomes(message.operation_id);
    a.writer.send({
      type: "outcomes_snapshot",
      request_id: message.request_id,
      operation_id: message.operation_id,
      retention: snapshot.status,
      records: snapshot.records,
    });
  }

  private receive(a: Attachment, message: ClientMessage): void {
    if (a.revoked) return;
    if (!a.hello && message.type !== "hello") {
      this.revoke(a);
      return;
    }
    a.lastReceived = performance.now();
    if (message.type === "heartbeat") return;
    if ("request_id" in message) {
      if (message.request_id <= a.lastRequest) {
        this.revoke(a);
        return;
      }
      a.lastRequest = message.request_id;
    }
    if (message.type === "hello") {
      if (a.hello) {
        this.revoke(a);
        return;
      }
      if (message.version !== nativeProfile.version) {
        this.rejectedSockets.add(a.socket);
        const timer = setTimeout(() => a.socket.destroy(), 5_000);
        timer.unref();
        a.socket.once("close", () => {
          clearTimeout(timer);
          this.rejectedSockets.delete(a.socket);
        });
        a.socket.end(
          encodeNativeClient("server", {
            type: "hello_reply",
            request_id: message.request_id,
            version: nativeProfile.version,
            mode: this.mode,
            result: "invalid",
            reason: "unsupported_version",
          }),
          () => a.socket.destroy(),
        );
        a.revoked = true;
        clearInterval(a.heartbeat);
        if (this.attachment === a) this.attachment = null;
        return;
      }
      a.hello = true;
      a.writer.send({
        type: "hello_reply",
        request_id: message.request_id,
        version: nativeProfile.version,
        result: "ok",
        mode: this.mode,
        reason: "version_accepted",
      });
      this.status(a, "connected");
      return;
    }
    if (message.type === "end") {
      if (a.endPending) {
        this.reply(a, message.request_id, "busy", null, "end_pending");
        return;
      }
      const current = this.session.nativeOperationId();
      const hadPendingStart = a.startPending;
      if (message.operation_id && message.operation_id !== current) {
        this.reply(a, message.request_id, "stale", current, "operation_stale");
        return;
      }
      a.endPending = true;
      if (a.startRequest !== null) {
        this.reply(a, a.startRequest, "not_ready", null, "start_cancelled");
        a.startRequest = null;
        a.pending--;
      }
      a.startPending = false;
      if (a.pressRequest !== null) {
        this.reply(a, a.pressRequest, "not_ready", null, "press_cancelled");
        a.pressRequest = null;
        a.pressPending = false;
        a.pending--;
      }
      a.pressed = null;
      const idle = !current && !hadPendingStart;
      const finish = (confirmed: boolean) => {
        if (this.attachment !== a || a.revoked) return;
        a.endPending = false;
        this.reply(
          a,
          message.request_id,
          confirmed || idle ? "ok" : "not_ready",
          null,
          confirmed || idle ? "operation_ended" : "cleanup_unconfirmed",
        );
        this.status(a, "operation_ended");
      };
      void this.session
        .endNative(message.operation_id)
        .then(finish, () => finish(false));
      return;
    }
    if (message.type === "playback") {
      const output = a.output;
      const current = this.session.nativeOperationId();
      if (message.operation_id !== current) return;
      const owned = a.ownedOperations.get(message.operation_id);
      if (
        owned &&
        message.output_id <= owned.lastOutputId &&
        output?.id !== message.output_id
      )
        return;
      if (
        !output ||
        output.id !== message.output_id ||
        message.played_samples < output.played ||
        message.played_samples > output.samples ||
        (message.state === "complete" &&
          (!output.done || message.played_samples !== output.samples))
      ) {
        this.revoke(a);
        return;
      }
      if (
        !this.session.nativePlayback(
          message.operation_id,
          message.output_id,
          message.played_samples,
          message.state,
        )
      ) {
        this.revoke(a);
        return;
      }
      output.played = message.played_samples;
      if (message.state !== "playing") a.output = null;
      this.status(a, "playback_progress");
      return;
    }
    if (message.type === "input_audio") {
      if (
        a.pressed !== message.utterance_id ||
        !this.session.nativeInput(
          message.operation_id,
          message.utterance_id,
          message.start_sample,
          Buffer.from(message.pcm_base64, "base64"),
        )
      )
        this.revoke(a);
      return;
    }
    const completions = a.pending + a.writer.pendingCompletions;
    if (completions >= 15) {
      this.revoke(a);
      return;
    }
    if (completions >= 14) {
      if (message.type === "outcomes") {
        this.sendOutcomes(a, message);
        return;
      }
      this.reply(
        a,
        message.request_id,
        "capacity",
        this.session.nativeOperationId(),
        "control_capacity",
      );
      return;
    }
    switch (message.type) {
      case "media_ready":
        a.ready = message.ready;
        if (!a.ready) {
          const id = this.session.nativeOperationId();
          if (id) this.session.nativeReady(id, false);
          if (a.startRequest !== null) {
            this.reply(a, a.startRequest, "not_ready", null, "media_not_ready");
            a.startRequest = null;
            a.startPending = false;
            a.pending--;
            void this.session.endNative(null);
          }
          a.pressed = null;
        } else {
          const id = this.session.nativeOperationId();
          if (id) this.session.nativeReady(id, true);
        }
        this.reply(
          a,
          message.request_id,
          "ok",
          this.session.nativeOperationId(),
          "media_updated",
        );
        this.status(a, "media_updated");
        break;
      case "start": {
        if (!a.ready || !this.provider) {
          this.reply(
            a,
            message.request_id,
            "not_ready",
            null,
            !this.provider ? "configure_native_provider" : "media_not_ready",
          );
          break;
        }
        if (a.startPending) {
          this.reply(a, message.request_id, "busy", null, "start_pending");
          break;
        }
        this.pruneOwnedOperations(a);
        if (
          !this.session.nativeOperationId() &&
          a.ownedOperations.size >= nativeProfile.limits.outcome_capacity
        ) {
          this.reply(
            a,
            message.request_id,
            "capacity",
            null,
            "outcome_history_capacity",
          );
          break;
        }
        a.startPending = true;
        a.startRequest = message.request_id;
        a.pending++;
        this.status(a, "provider_connecting");
        void this.session.startNative(this.provider, a.ready).then((id) => {
          if (
            this.attachment !== a ||
            a.revoked ||
            a.startRequest !== message.request_id
          )
            return;
          a.pending--;
          a.startPending = false;
          a.startRequest = null;
          if (id && !a.ownedOperations.has(id))
            a.ownedOperations.set(id, {
              expiresAt:
                this.session.nativeOperationId() === id
                  ? null
                  : Date.now() + OUTCOME_ROUTING_RETENTION_MS,
              lastOutputId: 0,
            });
          this.reply(
            a,
            message.request_id,
            id ? "ok" : "not_ready",
            id,
            id
              ? "operation_started"
              : this.providerFailureReason("provider_unavailable"),
          );
          this.status(a, id ? "operation_started" : "provider_unavailable");
        });
        break;
      }
      case "ptt_press": {
        if (a.pressPending) {
          this.reply(
            a,
            message.request_id,
            "busy",
            this.session.nativeOperationId(),
            "press_pending",
          );
          break;
        }
        const id = message.operation_id;
        if (id !== this.session.nativeOperationId()) {
          this.reply(
            a,
            message.request_id,
            "stale",
            this.session.nativeOperationId(),
            "operation_stale",
          );
          break;
        }
        if (
          message.interrupted_output_id !== null &&
          a.output?.id === message.interrupted_output_id
        ) {
          a.pressPending = true;
          a.pressRequest = message.request_id;
          a.pending++;
          const retired = a.output;
          if (!retired) {
            this.revoke(a);
            break;
          }
          this.session.nativePress(
            id,
            message.utterance_id,
            retired.id,
            message.played_samples,
          );
          // The session owns cancellation and reconciliation. A retry is admitted
          // only after its existing retirement fence has cleared.
          const deadline = Date.now() + 12_000;
          const retry = () => {
            if (
              a.revoked ||
              this.attachment !== a ||
              a.pressRequest !== message.request_id
            )
              return;
            if (
              this.session.nativeOperationId() !== id ||
              Date.now() >= deadline
            ) {
              a.pressPending = false;
              a.pressRequest = null;
              a.pending--;
              this.reply(
                a,
                message.request_id,
                "not_ready",
                null,
                "retirement_unconfirmed",
              );
              this.revoke(a);
              return;
            }
            if (this.session.nativePress(id, message.utterance_id)) {
              a.pressPending = false;
              a.pressRequest = null;
              a.pending--;
              a.pressed = message.utterance_id;
              this.reply(a, message.request_id, "ok", id, "input_admitted");
              this.status(a, "input_active");
            } else setTimeout(retry, 10).unref();
          };
          setTimeout(retry, 10).unref();
          break;
        }
        const admitted = this.session.nativePress(
          id,
          message.utterance_id,
          message.interrupted_output_id,
          message.played_samples,
        );
        if (admitted) a.pressed = message.utterance_id;
        this.reply(
          a,
          message.request_id,
          admitted ? "ok" : "not_ready",
          admitted ? id : null,
          admitted ? "input_admitted" : "input_unavailable",
        );
        this.status(a, admitted ? "input_active" : "input_unavailable");
        break;
      }
      case "ptt_release": {
        const currentLease =
          a.pressed === message.utterance_id &&
          message.operation_id === this.session.nativeOperationId();
        const admitted =
          currentLease &&
          this.session.nativeRelease(
            message.operation_id,
            message.utterance_id,
            message.final_samples,
          );
        if (currentLease) a.pressed = null;
        this.reply(
          a,
          message.request_id,
          admitted ? "ok" : "invalid",
          admitted ? message.operation_id : null,
          admitted ? "input_committed" : "input_invalid",
        );
        this.status(a, "input_released");
        break;
      }
      case "input_abort": {
        const aborted = this.session.nativeAbortInput(
          message.operation_id,
          message.utterance_id,
        );
        if (aborted) a.pressed = null;
        this.reply(
          a,
          message.request_id,
          aborted ? "ok" : "stale",
          aborted ? message.operation_id : null,
          aborted ? "input_aborted" : "input_stale",
        );
        this.status(a, "input_aborted");
        break;
      }
      case "outcomes": {
        this.sendOutcomes(a, message);
        break;
      }
      default:
        this.revoke(a);
    }
  }
}
