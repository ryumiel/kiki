import { describe, it, expect, vi, beforeEach } from "vitest";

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

    const channel = { recipient_type: "JarvisDirect" };
    let pttActive = false;

    const onAudio = (audioBuffer: Buffer, ch: typeof channel, isLast: boolean) => {
      if (!xaiClient || ch?.recipient_type !== "JarvisDirect") return;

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

    const channel = { recipient_type: "JarvisDirect" };
    let pttActive = false;

    const onAudio = (audioBuffer: Buffer, ch: typeof channel, isLast: boolean) => {
      if (!xaiClient || ch?.recipient_type !== "JarvisDirect") return;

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

    const channel = { recipient_type: "JarvisDirect" };
    let pttActive = false;

    const onAudio = (audioBuffer: Buffer, ch: typeof channel, isLast: boolean) => {
      if (!xaiClient || ch?.recipient_type !== "JarvisDirect") return;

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

    expect(logSpy).toHaveBeenCalledWith("[xAI] Channel context updated:", "JarvisDirect");
    logSpy.mockRestore();
  });
});
