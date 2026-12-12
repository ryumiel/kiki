import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { PressGate, receiveCharacter } from "../core/characterReceiver";
import { characterRequest } from "../core/deploymentApi";

export function CharacterPlayer({
  interrupting,
  epoch,
  conversationId,
}: {
  interrupting: boolean;
  epoch: string;
  conversationId: string;
}) {
  const video = useRef<HTMLVideoElement>(null);
  const [press] = useState(() => new PressGate());
  useLayoutEffect(() => {
    press.change(interrupting, video.current);
  }, [press, interrupting]);
  const [available, setAvailable] = useState(false);
  const [enabled, setEnabled] = useState(false);
  const [ready, setReady] = useState(false);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    void characterRequest(epoch, conversationId, { op: "probe" }).then(
      (r) => {
        if (active) setAvailable(!!r.enabled);
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, [epoch, conversationId]);
  useEffect(() => {
    if (!enabled || !video.current) return;
    const controller = new AbortController();
    void receiveCharacter(
      video.current,
      (r) => characterRequest(epoch, conversationId, r),
      controller.signal,
      setReady,
      press,
    ).catch(() => {
      if (!controller.signal.aborted) {
        setFailed(true);
        setEnabled(false);
      }
    });
    return () => controller.abort();
  }, [enabled, epoch, conversationId, press]);
  if (!available) return null;
  return (
    <section aria-label="Character playback">
      <button
        type="button"
        aria-pressed={enabled}
        onClick={() => {
          setFailed(false);
          setReady(false);
          setEnabled(!enabled);
        }}
      >
        {enabled ? "Use Voice Only" : "Enable Character (system audio output)"}
      </button>
      {enabled && (
        <video
          ref={video}
          aria-label="Live character"
          muted
          playsInline
          autoPlay
          style={{
            display: "block",
            maxHeight: "25vh",
            maxWidth: "100%",
            margin: "auto",
          }}
        />
      )}
      <small role="status">
        {failed
          ? "Character unavailable. Voice Only will resume on the next response."
          : enabled && !ready
            ? "Connecting character…"
            : ""}
      </small>
    </section>
  );
}
