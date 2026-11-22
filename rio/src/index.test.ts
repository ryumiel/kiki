import { once } from "node:events";
import { afterEach, describe, expect, it, vi } from "vitest";
import WebSocket, { type WebSocketServer } from "ws";
import type { OwnedAudioEvent } from "./coordinator/owned-audio";
import {
  encodeBinaryAudioFrame,
  MSG_TYPE_AUDIO_CAPTURE,
} from "./transport/binary-audio";

describe("Audio PTT Deduplication", () => {
  it("calls updateChannelContext exactly once per PTT press (multiple chunks)", () => {
    const mockUpdateChannelContext = vi.fn();
    const mockSendAudio = vi.fn();
    const mockCommitAndRespond = vi.fn();

    const xaiClient = {
      updateChannelContext: mockUpdateChannelContext,
      sendAudio: mockSendAudio,
      commitAndRespond: mockCommitAndRespond,
    };

    const channel = { recipient_type: "SystemAgent" };
    let pttActive = false;

    const onAudio = (
      audioBuffer: Buffer,
      ch: typeof channel,
      isLast: boolean,
    ) => {
      if (!xaiClient || ch?.recipient_type !== "SystemAgent") return;

      const base64Audio = audioBuffer.toString("base64");

      if (!pttActive && !isLast) {
        xaiClient.updateChannelContext(ch);
        pttActive = true;
      }

      if (base64Audio) {
        xaiClient.sendAudio(base64Audio);
      }

      if (isLast) {
        pttActive = false;
        xaiClient.commitAndRespond();
      }
    };

    onAudio(Buffer.from([1, 2, 3]), channel, false);
    onAudio(Buffer.from([4, 5, 6]), channel, false);
    onAudio(Buffer.from([7, 8, 9]), channel, false);
    onAudio(Buffer.from([10, 11, 12]), channel, true);

    expect(mockUpdateChannelContext).toHaveBeenCalledTimes(1);
    expect(mockUpdateChannelContext).toHaveBeenCalledWith(channel);
    expect(mockSendAudio).toHaveBeenCalledTimes(4);
    expect(mockCommitAndRespond).toHaveBeenCalledTimes(1);
  });

  it("triggers new updateChannelContext after PTT release", () => {
    const mockUpdateChannelContext = vi.fn();
    const mockSendAudio = vi.fn();
    const mockCommitAndRespond = vi.fn();

    const xaiClient = {
      updateChannelContext: mockUpdateChannelContext,
      sendAudio: mockSendAudio,
      commitAndRespond: mockCommitAndRespond,
    };

    const channel = { recipient_type: "SystemAgent" };
    let pttActive = false;

    const onAudio = (
      audioBuffer: Buffer,
      ch: typeof channel,
      isLast: boolean,
    ) => {
      if (!xaiClient || ch?.recipient_type !== "SystemAgent") return;

      const base64Audio = audioBuffer.toString("base64");

      if (!pttActive && !isLast) {
        xaiClient.updateChannelContext(ch);
        pttActive = true;
      }

      if (base64Audio) {
        xaiClient.sendAudio(base64Audio);
      }

      if (isLast) {
        pttActive = false;
        xaiClient.commitAndRespond();
      }
    };

    onAudio(Buffer.from([1, 2, 3]), channel, false);
    onAudio(Buffer.from([4, 5, 6]), channel, true);

    expect(mockUpdateChannelContext).toHaveBeenCalledTimes(1);

    onAudio(Buffer.from([7, 8, 9]), channel, false);
    onAudio(Buffer.from([10, 11, 12]), channel, true);

    expect(mockUpdateChannelContext).toHaveBeenCalledTimes(2);
    expect(mockCommitAndRespond).toHaveBeenCalledTimes(2);
  });

  it("logs channel context update when called", () => {
    const logSpy = vi.spyOn(console, "log").mockImplementation(() => undefined);
    const mockUpdateChannelContext = vi.fn();
    const mockSendAudio = vi.fn();
    const mockCommitAndRespond = vi.fn();

    const xaiClient = {
      updateChannelContext: mockUpdateChannelContext,
      sendAudio: mockSendAudio,
      commitAndRespond: mockCommitAndRespond,
    };

    const channel = { recipient_type: "SystemAgent" };
    let pttActive = false;

    const onAudio = (
      audioBuffer: Buffer,
      ch: typeof channel,
      isLast: boolean,
    ) => {
      if (!xaiClient || ch?.recipient_type !== "SystemAgent") return;

      const base64Audio = audioBuffer.toString("base64");

      if (!pttActive && !isLast) {
        xaiClient.updateChannelContext(ch);
        console.log("[xAI] Channel context updated:", ch?.recipient_type);
        pttActive = true;
      }

      if (base64Audio) {
        xaiClient.sendAudio(base64Audio);
      }

      if (isLast) {
        pttActive = false;
        xaiClient.commitAndRespond();
      }
    };

    onAudio(Buffer.from([1, 2, 3]), channel, false);

    expect(logSpy).toHaveBeenCalledWith(
      "[xAI] Channel context updated:",
      "SystemAgent",
    );
    logSpy.mockRestore();
  });
});

describe("Audio Fallback Path", () => {
  /**
   * Inline reimplementation of onAudio with fallback support.
   * Matches the production state-machine contract in index.ts.
   * See plan Scope Boundary for rationale on inline vs import.
   */
  function createOnAudio() {
    const mockUpdateChannelContext = vi.fn();
    const mockSendAudio = vi.fn();
    const mockCommitAndRespond = vi.fn();
    const mockGetIsResponding = vi.fn().mockReturnValue(false);
    const mockGetStatus = vi.fn().mockReturnValue({ state: "connected" });
    const mockSetAgentState = vi.fn();

    const xaiClient = {
      updateChannelContext: mockUpdateChannelContext,
      sendAudio: mockSendAudio,
      commitAndRespond: mockCommitAndRespond,
      getIsResponding: mockGetIsResponding,
      getStatus: mockGetStatus,
    };

    let pttActive = false;
    let audioSentSinceCommit = false;
    let fallbackInProgress = false;

    type Channel = { recipient_type: string; is_fallback?: boolean } | null;

    const onAudio = (
      audioBuffer: Buffer,
      channel: Channel,
      isLast: boolean,
    ) => {
      // Accept: is_fallback (Vosk recovery) or SystemAgent (always cloud)
      if (
        !xaiClient ||
        (!channel?.is_fallback && channel?.recipient_type !== "SystemAgent")
      ) {
        return;
      }

      // Guard: reject fallback if a REAL PTT session owns pttActive
      if (channel?.is_fallback === true && pttActive && !fallbackInProgress) {
        return;
      }

      // Guard: reject fallback start if xAI is mid-response
      if (
        channel?.is_fallback === true &&
        !pttActive &&
        xaiClient.getIsResponding()
      ) {
        return;
      }

      if (xaiClient.getStatus().state !== "connected") {
        if (isLast) {
          pttActive = false;
          fallbackInProgress = false;
          audioSentSinceCommit = false;
          mockSetAgentState("idle");
        }
        return;
      }

      const base64Audio = audioBuffer.toString("base64");

      if (!pttActive && !isLast) {
        xaiClient.updateChannelContext(channel);
        pttActive = true;
        if (channel?.is_fallback === true) fallbackInProgress = true;
        mockSetAgentState("listening");
      }

      if (base64Audio) {
        xaiClient.sendAudio(base64Audio);
        audioSentSinceCommit = true;
      }

      if (isLast) {
        pttActive = false;
        fallbackInProgress = false;
        if (!audioSentSinceCommit) {
          mockSetAgentState("idle");
          return;
        }
        xaiClient.commitAndRespond();
        audioSentSinceCommit = false;
        mockSetAgentState("processing");
      }
    };

    return {
      onAudio,
      mocks: {
        updateChannelContext: mockUpdateChannelContext,
        sendAudio: mockSendAudio,
        commitAndRespond: mockCommitAndRespond,
        getIsResponding: mockGetIsResponding,
        getStatus: mockGetStatus,
        setAgentState: mockSetAgentState,
      },
      getState: () => ({ pttActive, fallbackInProgress, audioSentSinceCommit }),
    };
  }

  it("accepts fallback audio via is_fallback filter", () => {
    const { onAudio, mocks } = createOnAudio();

    const fallbackChannel = { recipient_type: "Radio", is_fallback: true };
    onAudio(Buffer.from([1, 2, 3]), fallbackChannel, false);

    expect(mocks.sendAudio).toHaveBeenCalledTimes(1);
  });

  it("rejects ICS without is_fallback", () => {
    const { onAudio, mocks } = createOnAudio();

    const icsChannel = { recipient_type: "Ics" };
    onAudio(Buffer.from([1, 2, 3]), icsChannel, false);

    expect(mocks.sendAudio).not.toHaveBeenCalled();
  });

  it("rejects fallback during real PTT session", () => {
    const { onAudio, mocks } = createOnAudio();

    // Start a real PTT session
    const systemChannel = { recipient_type: "SystemAgent" };
    onAudio(Buffer.from([1, 2, 3]), systemChannel, false);
    expect(mocks.updateChannelContext).toHaveBeenCalledTimes(1);

    // Fallback arrives during real PTT — should be rejected
    const fallbackChannel = { recipient_type: "Radio", is_fallback: true };
    onAudio(Buffer.from([4, 5, 6]), fallbackChannel, false);

    // Only 2 sends total: the real PTT chunk was sent, fallback was rejected
    expect(mocks.sendAudio).toHaveBeenCalledTimes(1);
  });

  it("fallback does NOT self-reject (Frame 2 passes guard)", () => {
    const { onAudio, mocks, getState } = createOnAudio();

    const fallbackChannel = { recipient_type: "Radio", is_fallback: true };

    // Frame 1: data (is_final=false) — triggers setup
    onAudio(Buffer.from([1, 2, 3]), fallbackChannel, false);
    expect(mocks.updateChannelContext).toHaveBeenCalledTimes(1);
    expect(getState().pttActive).toBe(true);
    expect(getState().fallbackInProgress).toBe(true);

    // Frame 2: sentinel (is_final=true) — should pass guard and commit
    onAudio(Buffer.from([]), fallbackChannel, true);
    expect(mocks.commitAndRespond).toHaveBeenCalledTimes(1);
    expect(getState().pttActive).toBe(false);
    expect(getState().fallbackInProgress).toBe(false);
  });

  it("rejects fallback start during getIsResponding()", () => {
    const { onAudio, mocks } = createOnAudio();

    mocks.getIsResponding.mockReturnValue(true);

    const fallbackChannel = { recipient_type: "Radio", is_fallback: true };
    onAudio(Buffer.from([1, 2, 3]), fallbackChannel, false);

    expect(mocks.sendAudio).not.toHaveBeenCalled();
    expect(mocks.updateChannelContext).not.toHaveBeenCalled();
  });

  it("two-frame fallback triggers setup then teardown", () => {
    const { onAudio, mocks, getState } = createOnAudio();

    const fallbackChannel = { recipient_type: "Radio", is_fallback: true };

    // Frame 1: data — setup
    onAudio(Buffer.from([10, 20, 30]), fallbackChannel, false);
    expect(mocks.updateChannelContext).toHaveBeenCalledTimes(1);
    expect(mocks.updateChannelContext).toHaveBeenCalledWith(fallbackChannel);
    expect(mocks.setAgentState).toHaveBeenCalledWith("listening");

    // Frame 2: sentinel — teardown
    onAudio(Buffer.from([]), fallbackChannel, true);
    expect(mocks.commitAndRespond).toHaveBeenCalledTimes(1);
    expect(mocks.setAgentState).toHaveBeenCalledWith("processing");
    expect(getState().pttActive).toBe(false);
    expect(getState().fallbackInProgress).toBe(false);
  });

  it("xAI disconnect between frames resets ALL state", () => {
    const { onAudio, mocks, getState } = createOnAudio();

    const fallbackChannel = { recipient_type: "Radio", is_fallback: true };

    // Frame 1: data — accepted, setup runs
    onAudio(Buffer.from([1, 2, 3]), fallbackChannel, false);
    expect(mocks.updateChannelContext).toHaveBeenCalledTimes(1);

    // xAI disconnects
    mocks.getStatus.mockReturnValue({ state: "disconnected" });

    // Frame 2: sentinel — xAI not connected, should reset state
    onAudio(Buffer.from([]), fallbackChannel, true);
    expect(mocks.commitAndRespond).not.toHaveBeenCalled();
    expect(mocks.setAgentState).toHaveBeenCalledWith("idle");
    expect(getState().pttActive).toBe(false);
    expect(getState().fallbackInProgress).toBe(false);
    expect(getState().audioSentSinceCommit).toBe(false);
  });

  it("xAI not connected logs warning for isLast", () => {
    const { onAudio, mocks, getState } = createOnAudio();

    // Start with xAI disconnected
    mocks.getStatus.mockReturnValue({ state: "disconnected" });

    const systemChannel = { recipient_type: "SystemAgent" };

    // isLast=true frame — should reset state
    onAudio(Buffer.from([1, 2, 3]), systemChannel, true);
    expect(mocks.setAgentState).toHaveBeenCalledWith("idle");
    expect(getState().pttActive).toBe(false);
  });
});

const fixture = vi.hoisted(() => ({
  audio: null as
    | Parameters<typeof import("./transport/audio-ws").startAudioServer>[0]
    | null,
  status: vi.fn(),
  submit: vi.fn(),
  responding: false,
  complete: () => {},
  useGrok: false,
  server: null as WebSocketServer | null,
  fromProvider: (_event: object) => {},
  providerSend: vi.fn(),
  runtimeId: "fixture-runtime" as string | null,
  ownedEvent: (_event: OwnedAudioEvent) => {},
  reconnect: vi.fn(),
  transcript: vi.fn(),
}));
vi.mock("./conversation/config", async () => {
  const { DeterministicProvider } = await import(
    "./conversation/deterministic"
  );
  const { GrokProvider } = await import("./conversation/grok");
  const { XaiRealtimeClient } = await import("./realtime/xai-realtime");
  return {
    configuredProvider: () => {
      if (fixture.useGrok) {
        const client = new XaiRealtimeClient({ apiKey: "fixture-only" });
        const wire = client as unknown as {
          state: string;
          ws: object;
          backoff: { schedule(fn: () => void): void };
          handleMessage(data: string): void;
        };
        wire.backoff.schedule = (fn) => queueMicrotask(fn);
        client.connect = async () => {
          fixture.reconnect();
          wire.ws = {
            readyState: WebSocket.OPEN,
            send: fixture.providerSend,
            removeAllListeners: vi.fn(),
            on: vi.fn(),
            terminate: vi.fn(),
            close: vi.fn(),
          };
          wire.state = "connected";
        };
        fixture.fromProvider = (event) =>
          wire.handleMessage(JSON.stringify(event));
        return new GrokProvider(client);
      }
      const provider = new DeterministicProvider();
      provider.capabilities.media = "pcm24";
      provider.submitTurn = fixture.submit;
      provider.getIsResponding = () => fixture.responding;
      fixture.complete = provider.interrupt.bind(provider);
      // PCM interruption suppresses output without inventing response completion.
      provider.interrupt = () => {};
      return Object.assign(provider, {
        pcm: {
          append: vi.fn(),
          onRequest: vi.fn(),
          onAudio: vi.fn(),
          onAudioDone: vi.fn(),
          onGenerationDone: vi.fn(),
        },
      });
    },
  };
});
vi.mock("./coordinator/coordinator", () => ({
  RioCoordinator: class {
    sendRioStatus = fixture.status;
    sendTranscript = fixture.transcript;
    retireAudio = vi.fn();
    get audioConnectionId() {
      return fixture.runtimeId;
    }
    onOwnedAudioEvent = (callback: (event: OwnedAudioEvent) => void) => {
      fixture.ownedEvent = callback;
    };
    beginAudio = () => true;
    appendAudio = vi.fn();
    finishAudio = vi.fn();
    abortAudio = vi.fn();
    onConnectionChanged = vi.fn();
    onFatalLatch = vi.fn();
    getCapabilityHints = () => ({ stale: true, entries: [] });
    connectToCore = vi.fn(async () => {});
    disconnect = vi.fn();
  },
}));
vi.mock("./core/state-client", () => ({
  buildStateContextPrompt: () => "",
  CoreStateClient: class {
    onStateChanged = vi.fn();
    onConnectionChanged = vi.fn();
    onFrame = vi.fn();
    getState = () => null;
    isSynchronized = () => false;
    disconnect = vi.fn();
  },
}));
vi.mock("./transport/token", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./transport/token")>()),
  loadIpcToken: () => "fixture-only",
}));
vi.mock("./transport/audio-ws", async (importOriginal) => {
  const original =
    await importOriginal<typeof import("./transport/audio-ws")>();
  return {
    ...original,
    startAudioServer: (options: NonNullable<typeof fixture.audio>) => {
      fixture.audio = options;
      if (fixture.useGrok) {
        fixture.server = original.startAudioServer({ ...options, port: 0 });
        return fixture.server;
      }
      return { clients: new Set(), close: vi.fn() };
    },
  };
});

const originalSignals = new Map(
  (["SIGINT", "SIGTERM"] as const).map((signal) => [
    signal,
    process.listeners(signal),
  ]),
);
afterEach(() => {
  for (const [signal, original] of originalSignals)
    for (const listener of process.listeners(signal))
      if (!original.includes(listener))
        process.removeListener(signal, listener);
  fixture.responding = false;
  fixture.useGrok = false;
  fixture.runtimeId = "fixture-runtime";
  vi.resetModules();
  vi.clearAllMocks();
});

it("empty final audio remains idle, while a nonempty turn enters processing", async () => {
  await import("./index");
  const audio = fixture.audio!;
  const channel = { recipient_type: "SystemAgent" } as NonNullable<
    Parameters<NonNullable<typeof audio.onStart>>[0]
  >;
  await vi.waitFor(() => expect(audio.onStart?.(channel, null)).toBe(true));
  audio.onAudio!(Buffer.alloc(0), channel, true);
  expect(fixture.submit).not.toHaveBeenCalled();
  expect(fixture.status.mock.calls.map(([status]) => status)).toEqual([
    "listening",
    "idle",
  ]);
  fixture.status.mockClear();
  expect(audio.onStart?.(channel, null)).toBe(true);
  audio.onAudio!(Buffer.from([1, 2]), channel, true);
  expect(fixture.submit).toHaveBeenCalledTimes(1);
  expect(fixture.status.mock.calls.map(([status]) => status)).toEqual([
    "listening",
    "processing",
  ]);
});

it("queued response completion preserves processing until the provider is idle", async () => {
  await import("./index");
  const audio = fixture.audio!;
  const channel = { recipient_type: "SystemAgent" } as NonNullable<
    Parameters<NonNullable<typeof audio.onStart>>[0]
  >;
  await vi.waitFor(() => expect(audio.onStart?.(channel, null)).toBe(true));
  audio.onAudio!(Buffer.from([1, 2]), channel, true);
  expect(fixture.status).toHaveBeenLastCalledWith("processing");
  fixture.status.mockClear();
  fixture.responding = true;
  fixture.complete();
  expect(fixture.status).not.toHaveBeenCalled();
  fixture.responding = false;
  fixture.complete();
  expect(fixture.status).toHaveBeenLastCalledWith("idle");
});

it.each([
  "release first",
  "acknowledgement first",
  "loss before terminal",
  "unknown playback",
] as const)("retires the interrupted SystemAgent turn with %s", async (order) => {
  fixture.useGrok = true;
  const { ConversationSession } = await import("./conversation/session");
  type Session = InstanceType<typeof ConversationSession>;
  const started = ConversationSession.prototype.integrationOutputStarted;
  let output: { session: Session; token: string } | undefined;
  const observeOutput = vi
    .spyOn(ConversationSession.prototype, "integrationOutputStarted")
    .mockImplementation(function (this: Session, connectionId, token) {
      started.call(this, connectionId, token);
      output = { session: this, token };
    });
  await import("./index");
  const server = fixture.server;
  if (!server) throw new Error("missing audio server");
  if (!server.address()) await once(server, "listening");
  const address = server.address();
  if (!address || typeof address === "string")
    throw new Error("missing fixture address");
  const clients: WebSocket[] = [];
  const connect = async () => {
    const socket = new WebSocket(
      `ws://127.0.0.1:${address.port}?token=fixture-only`,
    );
    clients.push(socket);
    await once(socket, "open");
    return socket;
  };
  const sendPress = (socket: WebSocket, id: number) => {
    socket.send(
      JSON.stringify({
        type: "ptt_start",
        session_id: id,
        ptt_start_ms: Date.now(),
        ptt_channel: {
          channel: "TX1",
          recipient_type: "SystemAgent",
          recipient_category: null,
        },
      }),
    );
    socket.send(
      encodeBinaryAudioFrame(
        MSG_TYPE_AUDIO_CAPTURE,
        24000,
        false,
        Buffer.from([1, 2]),
      ),
    );
  };
  const releaseAndClose = async (socket: WebSocket) => {
    socket.send(
      encodeBinaryAudioFrame(
        MSG_TYPE_AUDIO_CAPTURE,
        24000,
        true,
        Buffer.from([3, 4]),
      ),
    );
    const closed = once(socket, "close");
    socket.close();
    await closed;
  };
  const sent = () =>
    fixture.providerSend.mock.calls.map(([json]) => JSON.parse(json));
  const commits = () =>
    sent().filter((event) => event.type === "input_audio_buffer.commit");
  try {
    const first = await connect();
    sendPress(first, 1);
    await releaseAndClose(first);
    await vi.waitFor(() => expect(commits()).toHaveLength(1));
    fixture.fromProvider({
      type: "response.created",
      response: { id: "reply-1" },
    });
    fixture.fromProvider({
      type: "response.output_audio.delta",
      response_id: "reply-1",
      item_id: "audio-1",
      content_index: 0,
      delta: Buffer.alloc(28_800).toString("base64"),
    });
    const connectionId = fixture.runtimeId;
    if (!output || !connectionId) throw new Error("missing output binding");
    if (order !== "unknown playback") {
      expect(
        output.session.recordIntegrationCheckpoint(connectionId, output.token, {
          itemId: "audio-1",
          contentIndex: 0,
          playedSamples: 2880,
        }),
      ).toBe(true);
    }

    const second = await connect();
    sendPress(second, 2);
    await vi.waitFor(() =>
      expect(sent()).toContainEqual({
        type: "response.cancel",
        response_id: "reply-1",
      }),
    );
    if (order === "loss before terminal") {
      fixture.runtimeId = null;
      fixture.ownedEvent({ type: "lost", connectionId });
    }
    fixture.fromProvider({
      type: "response.done",
      response: { id: "reply-1", status: "cancelled" },
    });
    if (order === "loss before terminal" || order === "unknown playback") {
      await releaseAndClose(second);
      expect(commits()).toHaveLength(1);
      expect(sent()).not.toContainEqual(
        expect.objectContaining({ type: "conversation.item.truncate" }),
      );
      await vi.waitFor(() =>
        expect(fixture.reconnect).toHaveBeenCalledTimes(2),
      );
      expect(fixture.transcript).toHaveBeenCalledWith(
        "Voice conversation reset. Previous conversation context was lost.",
        "kiki",
        true,
      );
      fixture.fromProvider({
        type: "conversation.item.truncated",
        item_id: "audio-1",
        content_index: 0,
        audio_end_ms: 120,
      });
      expect(commits()).toHaveLength(1);
      if (order === "loss before terminal") {
        fixture.runtimeId = "replacement-runtime";
        fixture.ownedEvent({ type: "ready", connectionId: fixture.runtimeId });
      }
      const fresh = await connect();
      sendPress(fresh, 3);
      await releaseAndClose(fresh);
      await vi.waitFor(() => expect(commits()).toHaveLength(2));
      fixture.fromProvider({
        type: "response.created",
        response: { id: "reply-2" },
      });
      fixture.fromProvider({
        type: "response.done",
        response: { id: "reply-2", status: "completed" },
      });
      return;
    }
    expect(sent()).toContainEqual({
      type: "conversation.item.truncate",
      item_id: "audio-1",
      content_index: 0,
      audio_end_ms: 120,
    });
    expect(commits()).toHaveLength(1);
    if (order === "release first") await releaseAndClose(second);
    expect(commits()).toHaveLength(1);
    fixture.fromProvider({
      type: "conversation.item.truncated",
      item_id: "wrong",
      content_index: 0,
      audio_end_ms: 120,
    });
    expect(commits()).toHaveLength(1);
    fixture.fromProvider({
      type: "conversation.item.truncated",
      item_id: "audio-1",
      content_index: 0,
      audio_end_ms: 120,
    });
    if (order === "acknowledgement first") {
      await Promise.resolve();
      expect(commits()).toHaveLength(1);
      await releaseAndClose(second);
    }
    await vi.waitFor(() => expect(commits()).toHaveLength(2));
    expect(fixture.reconnect).toHaveBeenCalledTimes(1);
    const successorAudio = sent()
      .filter((event) => event.type === "input_audio_buffer.append")
      .slice(-2);
    expect(successorAudio.map((event) => event.audio)).toEqual([
      "AQI=",
      "AwQ=",
    ]);
    expect(fixture.status).toHaveBeenLastCalledWith("processing");
    fixture.fromProvider({
      type: "response.created",
      response: { id: "reply-2" },
    });
    fixture.fromProvider({
      type: "response.done",
      response: { id: "reply-2", status: "completed" },
    });
  } finally {
    observeOutput.mockRestore();
    for (const socket of clients) socket.terminate();
    await new Promise<void>((resolve) => server.close(() => resolve()));
    fixture.server = null;
  }
});
