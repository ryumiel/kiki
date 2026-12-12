export interface CharacterState {
  enabled?: boolean;
  offer?: string;
  ready?: boolean;
  playing?: boolean;
  output?: number;
  count?: number;
  closed?: boolean;
  renew?: boolean;
}
export type Request = {
  op: "probe" | "open" | "answer" | "poll" | "leave";
  session?: string;
  sdp?: string;
  output?: number;
  cursor?: number;
};

// Anchor at the first local audio observation after the publisher starts.
// Use media time only while audio is being delivered. Warm-up never counts.
export class PlayoutClock {
  private anchor?: number;
  private lastSource?: number;
  private cursor = 0;
  observe(seconds: number, source: number | undefined, count: number) {
    if (
      source === undefined ||
      source === this.lastSource ||
      !Number.isFinite(seconds)
    )
      return this.cursor;
    this.lastSource = source;
    this.anchor ??= seconds;
    this.cursor = Math.max(
      this.cursor,
      Math.min(count, Math.floor((seconds - this.anchor) * 24000)),
    );
    return this.cursor;
  }
}
const delay = (ms: number) =>
  new Promise<void>((resolve) => setTimeout(resolve, ms));

export async function receiveCharacter(
  video: HTMLVideoElement,
  call: (r: Request) => Promise<CharacterState>,
  signal: AbortSignal,
  ready: (value: boolean) => void,
) {
  while (!signal.aborted) {
    const session = crypto.randomUUID().replace(/-/g, "");
    const pc = new RTCPeerConnection({
      iceServers: [],
      bundlePolicy: "max-bundle",
    });
    const stream = new MediaStream();
    const clock = new PlayoutClock();
    let state: CharacterState = {};
    let cursor = 0;
    let progress = performance.now();
    let started = false;
    const stop = () => {
      pc.ontrack = null;
      for (const track of stream.getTracks()) track.stop();
      pc.close();
      if (video.srcObject === stream) {
        video.pause();
        video.srcObject = null;
      }
    };
    signal.addEventListener("abort", stop, { once: true });
    try {
      ready(false);
      await call({ op: "open", session });
      while (!signal.aborted) {
        if (
          ["failed", "closed", "disconnected"].includes(pc.connectionState) ||
          video.error ||
          stream.getTracks().some((t) => t.readyState === "ended")
        )
          throw Error("Media lost");
        if (!state.ready || state.output) {
          if (performance.now() - progress > (state.ready ? 5000 : 30000))
            throw Error("Character timed out");
        } else progress = performance.now();
        if (
          state.playing &&
          state.output &&
          state.count &&
          !video.paused &&
          video.readyState >= 2
        ) {
          const audio = pc.getReceivers().find((r) => r.track.kind === "audio");
          const source = audio?.getSynchronizationSources()[0];
          const next = clock.observe(
            video.currentTime,
            source?.timestamp,
            state.count,
          );
          if (next > cursor) progress = performance.now();
          cursor = next;
        }
        state = await call({
          op: "poll",
          session,
          output: state.output,
          cursor,
        });
        if (signal.aborted) return;
        if (state.closed) {
          if (state.renew) break;
          throw Error("Character closed");
        }
        if (state.offer && !started) {
          started = true;
          pc.ontrack = (e) => stream.addTrack(e.track);
          await pc.setRemoteDescription({ type: "offer", sdp: state.offer });
          if (signal.aborted) return;
          if (
            stream.getAudioTracks().length !== 1 ||
            stream.getVideoTracks().length !== 1
          )
            throw Error("Expected audio and video");
          video.srcObject = stream;
          await pc.setLocalDescription(await pc.createAnswer());
          const deadline = performance.now() + 6000;
          while (
            pc.iceGatheringState !== "complete" &&
            performance.now() < deadline &&
            !signal.aborted
          )
            await delay(25);
          if (signal.aborted) return;
          const sdp = pc.localDescription?.sdp;
          if (!sdp?.includes("a=candidate:")) throw Error("No ICE candidate");
          await call({ op: "answer", session, sdp });
        }
        if (state.ready) {
          if (video.paused) void video.play().catch(stop);
          ready(!video.paused);
        }
        await delay(40);
      }
    } finally {
      signal.removeEventListener("abort", stop);
      stop();
      if (!state.closed) await call({ op: "leave", session }).catch(() => {});
    }
  }
}
