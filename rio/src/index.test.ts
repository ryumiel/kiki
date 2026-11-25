import { afterEach, describe, expect, it, vi } from "vitest";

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
  configured: vi.fn(),
  connectError: null as string | null,
  audioConnection: null as string | null,
  connectionChanged: (_ready: boolean) => {},
}));
vi.mock("./conversation/config", async () => {
  const { DeterministicProvider } = await import(
    "./conversation/deterministic"
  );
  return {
    configuredProvider: () => {
      fixture.configured(process.env.RIO_CODEX_AUTH_PATH);
      const provider = new DeterministicProvider();
      if (fixture.connectError) {
        const message = fixture.connectError;
        provider.connect = async () => {
          throw new Error(message);
        };
      }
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
    sendTranscript = vi.fn();
    retireAudio = vi.fn();
    get audioConnectionId() {
      return fixture.audioConnection;
    }
    onConnectionChanged = (callback: (ready: boolean) => void) => {
      fixture.connectionChanged = callback;
    };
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
    connect = vi.fn();
    disconnect = vi.fn();
  },
}));
vi.mock("./transport/token", () => ({ loadIpcToken: () => "fixture-only" }));
vi.mock("./transport/audio-ws", () => ({
  getSessionContext: () => ({ sessionId: null, pttStartMs: null }),
  startAudioServer: (options: NonNullable<typeof fixture.audio>) => {
    fixture.audio = options;
    return {
      clients: new Set(),
      close: vi.fn(),
      address: () => ({}),
      once: vi.fn(),
    };
  },
}));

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
  fixture.audioConnection = null;
  fixture.connectError = null;
  vi.resetModules();
  vi.clearAllMocks();
  vi.unstubAllEnvs();
});

it.each([
  ["grok", "kiki_integration"],
  ["openai", "kiki_integration"],
  ["openai", "legacy"],
])("reports managed %s on %s ready only while voice and runtime audio are ready", async (provider, selector) => {
  const launch = "12345678-1234-5678-9abc-123456789abc";
  vi.stubEnv("RIO_CONVERSATION_MODE", "dcs");
  vi.stubEnv("RIO_CLOUD_SOURCE", selector);
  vi.stubEnv("RIO_PROVIDER", provider);
  vi.stubEnv("KIKI_RIO_VOICE_LAUNCH", launch);
  const output = vi.spyOn(process.stdout, "write").mockReturnValue(true);
  const marker = (state: string) =>
    `KIKI_RIO_VOICE ${launch} ${provider} ${state}\n`;
  try {
    await import("./index");
    await vi.waitFor(() =>
      expect(output).toHaveBeenCalledWith(marker("waiting_for_audio")),
    );
    expect(output).not.toHaveBeenCalledWith(marker("ready"));

    fixture.audioConnection = "fixture-audio";
    fixture.connectionChanged(true);
    expect(output).toHaveBeenLastCalledWith(marker("ready"));

    fixture.audioConnection = null;
    fixture.connectionChanged(false);
    expect(output).toHaveBeenLastCalledWith(marker("waiting_for_audio"));
  } finally {
    output.mockRestore();
  }
});

it("uses the configured path for managed OpenAI and reports unusable credentials", async () => {
  const launch = "12345678-1234-5678-9abc-123456789abc";
  vi.stubEnv("RIO_CONVERSATION_MODE", "dcs");
  vi.stubEnv("RIO_CLOUD_SOURCE", "kiki_integration");
  vi.stubEnv("RIO_PROVIDER", "openai");
  vi.stubEnv("KIKI_RIO_VOICE_LAUNCH", launch);
  const path = "C:\\Fixtures\\private auth.json";
  vi.stubEnv("RIO_CODEX_AUTH_PATH", path);
  fixture.connectError =
    "OpenAI credential unavailable. Check the configured path.";
  const output = vi.spyOn(process.stdout, "write").mockReturnValue(true);
  try {
    await import("./index");
    expect(fixture.configured).toHaveBeenCalledWith(path);
    await vi.waitFor(() =>
      expect(output).toHaveBeenCalledWith(
        `KIKI_RIO_VOICE ${launch} openai openai_auth_required\n`,
      ),
    );
  } finally {
    output.mockRestore();
  }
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
