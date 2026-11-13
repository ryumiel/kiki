import { IonButton, IonContent } from "@ionic/react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ClientSnapshot } from "../core/deploymentApi";

type Entry = ClientSnapshot["transcript"][number];
const labels: Record<Entry["role"], string> = {
  pilot: "Pilot",
  rio: "Rio",
  tower: "Tower",
  instructor: "Instructor",
};

/** The transport owns retention; this view only anchors retained entry IDs. */
export function ClientTranscript({
  entries,
}: {
  entries: Entry[] | undefined;
}) {
  const content = useRef<HTMLIonContentElement>(null);
  const messages = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLElement | null>(null);
  const following = useRef(true);
  const anchor = useRef<{ id: string; offset: number } | null>(null);
  const programmedTop = useRef<number | null>(null);
  const [paused, setPaused] = useState(false);
  const [evicted, setEvicted] = useState(false);
  // State reads can create new arrays even when retained entries are unchanged.
  const signature = JSON.stringify(entries);
  const layout = useRef<() => void>(() => {});

  function rows() {
    return Array.from(
      messages.current?.querySelectorAll<HTMLElement>("[data-entry-id]") ?? [],
    );
  }
  function remember() {
    const el = scroller.current;
    if (!el) return;
    const top = el.getBoundingClientRect().top;
    const row = rows().find(
      (node) => node.getBoundingClientRect().bottom > top,
    );
    anchor.current = row
      ? {
          id: row.dataset.entryId ?? "",
          offset: row.getBoundingClientRect().top - top,
        }
      : null;
  }
  function move(top: number) {
    const el = scroller.current;
    if (!el) return;
    el.scrollTop = top;
    programmedTop.current = el.scrollTop;
  }
  layout.current = () => {
    const el = scroller.current;
    if (!el) return;
    const nodes = rows();
    if (!nodes.length) {
      following.current = true;
      anchor.current = null;
      setPaused(false);
      setEvicted(false);
      move(0);
    } else if (following.current) {
      move(el.scrollHeight);
    } else if (anchor.current) {
      const row = nodes.find(
        (node) => node.dataset.entryId === anchor.current?.id,
      );
      if (row) {
        move(
          el.scrollTop +
            row.getBoundingClientRect().top -
            el.getBoundingClientRect().top -
            anchor.current.offset,
        );
      } else {
        move(0);
        setEvicted(true);
      }
      remember();
    }
  };
  useEffect(() => {
    let cancelled = false;
    let observer: ResizeObserver | undefined;
    void content.current?.getScrollElement().then((el) => {
      if (cancelled) return;
      scroller.current = el;
      el.tabIndex = 0;
      el.setAttribute("role", "region");
      el.setAttribute("aria-label", "Conversation transcript");
      layout.current();
      observer = new ResizeObserver(() => layout.current());
      observer.observe(el);
      if (messages.current) observer.observe(messages.current);
    });
    return () => {
      cancelled = true;
      observer?.disconnect();
      scroller.current = null;
    };
  }, []);
  // Entry content determines when to restore the reading position.
  // biome-ignore lint/correctness/useExhaustiveDependencies: signature tracks rendered entry content
  useLayoutEffect(() => {
    layout.current();
  }, [signature]);
  function onScroll() {
    const el = scroller.current;
    if (!el) return;
    if (
      programmedTop.current !== null &&
      Math.abs(el.scrollTop - programmedTop.current) < 1
    ) {
      programmedTop.current = null;
      return;
    }
    programmedTop.current = null;
    following.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
    setPaused(!following.current);
    if (following.current) setEvicted(false);
    remember();
  }
  function latest() {
    following.current = true;
    setPaused(false);
    setEvicted(false);
    layout.current();
  }
  return (
    <>
      <IonContent
        className="client-transcript"
        ref={content}
        scrollEvents
        onIonScroll={onScroll}
        onKeyDown={(e) => {
          const el = scroller.current;
          // Ionic retargets events from its shadow scroll element to the host.
          const target = e.nativeEvent.composedPath()[0] ?? e.target;
          if (!el || target !== el) return;
          let top: number | undefined;
          if (e.key === "Home") top = 0;
          if (e.key === "End") top = el.scrollHeight;
          if (e.key === "PageUp") top = el.scrollTop - el.clientHeight;
          if (e.key === "PageDown") top = el.scrollTop + el.clientHeight;
          if (e.key === "ArrowUp") top = el.scrollTop - 40;
          if (e.key === "ArrowDown") top = el.scrollTop + 40;
          if (top !== undefined) {
            e.preventDefault();
            programmedTop.current = null;
            el.scrollTop = top;
            onScroll();
          }
        }}
      >
        <div className="client-messages" ref={messages}>
          <h2 className="client-sr-only">Transcript</h2>
          {entries?.length ? (
            entries.map((entry) => (
              <article
                key={entry.id}
                data-entry-id={entry.id}
                className={`client-message client-message-${entry.role}`}
              >
                <div className="client-speaker">{labels[entry.role]}</div>
                <p>{entry.text}</p>
              </article>
            ))
          ) : (
            <p className="client-empty">
              {entries
                ? "No transcript. Start a session to begin a conversation."
                : "Transcript is unavailable."}
            </p>
          )}
        </div>
      </IonContent>
      {paused && (
        <div className="client-latest">
          {evicted && (
            <span role="status">Earlier messages are no longer retained.</span>
          )}
          <IonButton size="small" fill="outline" onClick={latest}>
            Jump to latest
          </IonButton>
        </div>
      )}
    </>
  );
}
