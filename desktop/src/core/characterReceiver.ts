export interface CharacterState {
  enabled?: boolean;
  persistent?: boolean;
  pending?: number;
  cancelled?: boolean;
  offer?: string;
  ready?: boolean;
  playing?: boolean;
  drained?: boolean;
  output?: number;
  count?: number;
  closed?: boolean;
  renew?: boolean;
}
export type Request = {
  op: "probe" | "open" | "answer" | "poll" | "resume" | "leave";
  session?: string;
  sdp?: string;
  output?: number;
  cursor?: number;
};

// The publisher and WebView clocks are independent. Bracket onset by the
// last local poll, and only bridge a short tail after confirmed drain.
const pollMs = 40;
const pollSeconds = pollMs / 1000;
export class PlayoutClock {
  private previous?: number;
  private anchor?: number;
  private lastSource?: number;
  private lastAudio?: number;
  private recent?: number;
  private pollsSinceAudio = 0;
  private cursor = 0;
  observe(
    seconds: number,
    source: number | undefined,
    count: number,
    drained = false,
  ) {
    if (!Number.isFinite(seconds)) return this.cursor;
    const previous = this.previous;
    if (source !== undefined) this.previous = seconds;
    const fresh = source !== undefined && source !== this.lastSource;
    if (fresh) {
      this.lastSource = source;
      this.recent = seconds;
      this.pollsSinceAudio = 0;
    } else this.pollsSinceAudio++;
    if (!count) return this.cursor;
    if (
      !fresh &&
      drained &&
      this.recent !== undefined &&
      // IPC and scheduling add time to each poll. Bound the age by
      // observations as well as elapsed time so a suspended tab cannot
      // use a stale warm-up packet.
      this.pollsSinceAudio <= 2 &&
      seconds - this.recent <= 0.25 &&
      seconds >= this.recent + count / 24000
    ) {
      // An entire short response fits in the observed media interval.
      // This also handles drain arriving before the first playing poll.
      this.cursor = count;
      return this.cursor;
    }
    if (fresh) {
      this.anchor ??= Math.max(
        seconds - pollSeconds,
        Math.min(previous ?? seconds, seconds),
      );
      this.lastAudio = seconds;
    }
    if (this.anchor === undefined || this.lastAudio === undefined)
      return this.cursor;
    // A stalled element cannot advance. Do not extrapolate a lost stream.
    const end = this.anchor + count / 24000;
    if (!fresh && (!drained || end - this.lastAudio > 2 * pollSeconds))
      return this.cursor;
    const estimate =
      seconds >= end ? count : Math.floor((seconds - this.anchor) * 24000);
    this.cursor = Math.max(this.cursor, Math.min(count, estimate));
    return this.cursor;
  }
}
const delay = (ms: number) =>
  new Promise<void>((resolve) => setTimeout(resolve, ms));

// Keep a retired stream silent across a quick press and release. Only a
// poll started after release may confirm the same session is still live.
export class PressGate {
  private revision = 0;
  private held = false;
  change(held: boolean, video: HTMLVideoElement | null) {
    this.held = held;
    this.revision++;
    if (held && video) video.muted = true;
  }
  beginPoll() {
    return this.revision;
  }
  confirm(video: HTMLVideoElement, revision: number) {
    if (!this.held && revision === this.revision) video.muted = false;
  }
}

// After publisher cancellation, observe advancing Opus playout and quiet
// decoded audio together. A wall clock timeout alone never reopens the gate.
type Observation = {
  source: number;
  rtp: number;
  time: number;
  energy: number;
  duration: number;
};
const quietPower = 0.002 ** 2;

// A persistent RTP source advances even while the sender is idle. Require
// decoded signal during this output before using the media clock.
export class SpeechOnset {
  private previous?: Observation;
  started = false;
  observe(next: Observation, active: boolean) {
    const prev = this.previous;
    this.previous = next;
    if (!active) this.started = false;
    else if (prev && prev.source === next.source && next.time > prev.time) {
      const dt = next.duration - prev.duration;
      if (dt > 0 && dt <= 0.25 && next.energy - prev.energy > dt * quietPower)
        this.started = true;
    }
    return this.started;
  }
}

export class QuietBoundary {
  private previous?: Observation;
  private quiet = 0;
  observe(next: Observation) {
    const prev = this.previous;
    this.previous = next;
    if (!prev) return false;
    const ticks = (next.rtp - prev.rtp) >>> 0;
    const dt = next.duration - prev.duration;
    const energy = next.energy - prev.energy;
    if (
      next.source !== prev.source ||
      !(ticks > 0 && ticks <= 12000) ||
      !(dt > 0 && dt <= 0.25 && energy >= 0 && energy <= dt * quietPower) ||
      !(next.time > prev.time)
    ) {
      this.quiet = 0;
      return false;
    }
    this.quiet += Math.min(next.time - prev.time, dt, ticks / 48000);
    return this.quiet >= 0.16;
  }
}

async function observeAudio(pc: RTCPeerConnection, video: HTMLVideoElement) {
  const receiver = pc.getReceivers().find((r) => r.track.kind === "audio");
  if (!receiver || video.paused || video.readyState < 2) return;
  const stats = await receiver.getStats();
  const source = receiver.getSynchronizationSources()[0];
  if (!source) return;
  let observation: Observation | undefined;
  stats.forEach((r) => {
    if (r.type === "inbound-rtp" && r.ssrc === source.source)
      observation = {
        source: source.source,
        rtp: source.rtpTimestamp,
        time: video.currentTime,
        energy: r.totalAudioEnergy,
        duration: r.totalSamplesDuration,
      };
  });
  return observation;
}

export async function receiveCharacter(
  video: HTMLVideoElement,
  call: (r: Request) => Promise<CharacterState>,
  signal: AbortSignal,
  ready: (value: boolean) => void,
  press = new PressGate(),
) {
  while (!signal.aborted) {
    const session = crypto.randomUUID().replace(/-/g, "");
    const pc = new RTCPeerConnection({
      iceServers: [],
      bundlePolicy: "max-bundle",
    });
    const stream = new MediaStream();
    let clock = new PlayoutClock();
    let onset = new SpeechOnset();
    let boundary: QuietBoundary | undefined;
    let state: CharacterState = {};
    let cursor = 0;
    let progress = performance.now();
    let started = false;
    let stopped = false;
    const stop = () => {
      if (stopped) return;
      stopped = true;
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
        if (!state.ready || state.output || state.pending) {
          if (performance.now() - progress > (state.ready ? 5000 : 30000))
            throw Error("Character timed out");
        } else progress = performance.now();
        if (!video.paused && !video.muted && video.readyState >= 2) {
          if (state.persistent && !onset.started) {
            const sample = await observeAudio(pc, video);
            if (signal.aborted) return;
            if (sample && !video.muted) onset.observe(sample, !!state.output);
          }
          const audio = pc.getReceivers().find((r) => r.track.kind === "audio");
          const source = audio?.getSynchronizationSources()[0];
          const next = clock.observe(
            video.currentTime,
            source?.timestamp,
            state.playing &&
              state.output &&
              !video.muted &&
              (!state.persistent || onset.started)
              ? (state.count ?? 0)
              : 0,
            state.drained,
          );
          if (next > cursor) progress = performance.now();
          cursor = next;
        }
        const revision = press.beginPoll();
        const prior = state;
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
        if (prior.output !== state.output || prior.pending !== state.pending) {
          cursor = 0;
          clock = new PlayoutClock();
          progress = performance.now();
          boundary = undefined;
          if (prior.output || state.pending) onset = new SpeechOnset();
        }
        if (state.pending) {
          video.muted = true;
          if (state.cancelled) {
            boundary ??= new QuietBoundary();
            const sample = await observeAudio(pc, video);
            if (sample && boundary.observe(sample) && !signal.aborted) {
              await call({ op: "resume", session, output: state.pending });
            }
          }
        } else press.confirm(video, revision);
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
        await delay(pollMs);
      }
    } finally {
      signal.removeEventListener("abort", stop);
      stop();
      if (!state.closed) await call({ op: "leave", session }).catch(() => {});
    }
  }
}
