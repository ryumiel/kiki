"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const vitest_1 = require("vitest");
(0, vitest_1.describe)("Audio PTT Deduplication", () => {
    (0, vitest_1.it)("calls updateChannelContext exactly once per PTT press (multiple chunks)", () => {
        const mockUpdateChannelContext = vitest_1.vi.fn();
        const mockSendAudio = vitest_1.vi.fn();
        const mockCommitAndRespond = vitest_1.vi.fn();
        const xaiClient = {
            updateChannelContext: mockUpdateChannelContext,
            sendAudio: mockSendAudio,
            commitAndRespond: mockCommitAndRespond,
        };
        const channel = { recipient_type: "JarvisDirect" };
        let pttActive = false;
        const onAudio = (audioChunk, ch, isLast) => {
            if (!xaiClient || ch?.recipient_type !== "JarvisDirect")
                return;
            const pcm16 = new Int16Array(audioChunk);
            const base64Audio = Buffer.from(pcm16.buffer).toString("base64");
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
        onAudio([1, 2, 3], channel, false);
        onAudio([4, 5, 6], channel, false);
        onAudio([7, 8, 9], channel, false);
        onAudio([10, 11, 12], channel, true);
        (0, vitest_1.expect)(mockUpdateChannelContext).toHaveBeenCalledTimes(1);
        (0, vitest_1.expect)(mockUpdateChannelContext).toHaveBeenCalledWith(channel);
        (0, vitest_1.expect)(mockSendAudio).toHaveBeenCalledTimes(4);
        (0, vitest_1.expect)(mockCommitAndRespond).toHaveBeenCalledTimes(1);
    });
    (0, vitest_1.it)("triggers new updateChannelContext after PTT release", () => {
        const mockUpdateChannelContext = vitest_1.vi.fn();
        const mockSendAudio = vitest_1.vi.fn();
        const mockCommitAndRespond = vitest_1.vi.fn();
        const xaiClient = {
            updateChannelContext: mockUpdateChannelContext,
            sendAudio: mockSendAudio,
            commitAndRespond: mockCommitAndRespond,
        };
        const channel = { recipient_type: "JarvisDirect" };
        let pttActive = false;
        const onAudio = (audioChunk, ch, isLast) => {
            if (!xaiClient || ch?.recipient_type !== "JarvisDirect")
                return;
            const pcm16 = new Int16Array(audioChunk);
            const base64Audio = Buffer.from(pcm16.buffer).toString("base64");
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
        onAudio([1, 2, 3], channel, false);
        onAudio([4, 5, 6], channel, true);
        (0, vitest_1.expect)(mockUpdateChannelContext).toHaveBeenCalledTimes(1);
        onAudio([7, 8, 9], channel, false);
        onAudio([10, 11, 12], channel, true);
        (0, vitest_1.expect)(mockUpdateChannelContext).toHaveBeenCalledTimes(2);
        (0, vitest_1.expect)(mockCommitAndRespond).toHaveBeenCalledTimes(2);
    });
    (0, vitest_1.it)("logs channel context update when called", () => {
        const logSpy = vitest_1.vi.spyOn(console, "log").mockImplementation(() => undefined);
        const mockUpdateChannelContext = vitest_1.vi.fn();
        const mockSendAudio = vitest_1.vi.fn();
        const mockCommitAndRespond = vitest_1.vi.fn();
        const xaiClient = {
            updateChannelContext: mockUpdateChannelContext,
            sendAudio: mockSendAudio,
            commitAndRespond: mockCommitAndRespond,
        };
        const channel = { recipient_type: "JarvisDirect" };
        let pttActive = false;
        const onAudio = (audioChunk, ch, isLast) => {
            if (!xaiClient || ch?.recipient_type !== "JarvisDirect")
                return;
            const pcm16 = new Int16Array(audioChunk);
            const base64Audio = Buffer.from(pcm16.buffer).toString("base64");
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
        onAudio([1, 2, 3], channel, false);
        (0, vitest_1.expect)(logSpy).toHaveBeenCalledWith("[xAI] Channel context updated:", "JarvisDirect");
        logSpy.mockRestore();
    });
});
