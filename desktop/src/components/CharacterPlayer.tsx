import { useEffect, useRef, useState } from "react";
import { receiveCharacter } from "../core/characterReceiver";
import { characterRequest } from "../core/deploymentApi";

export function CharacterPlayer({
  epoch,
  conversationId,
}: {
  epoch: string;
  conversationId: string;
}) {
  const video = useRef<HTMLVideoElement>(null);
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
    ).catch(() => {
      if (!controller.signal.aborted) {
        setFailed(true);
        setEnabled(false);
      }
    });
    return () => controller.abort();
  }, [enabled, epoch, conversationId]);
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
        // biome-ignore lint/a11y/useMediaCaption: Live Rio transcripts appear in the adjacent conversation view.
        <video
          ref={video}
          aria-label="Live character"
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
